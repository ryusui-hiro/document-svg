use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

#[cfg(test)]
use lopdf::Stream;
use lopdf::{Dictionary, Document, Object, ObjectId};
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;

use crate::convert::{ConvertOptions, PageConsumer, read_limited_file};
use crate::error::{Error, Result};
use crate::ir::{
    IDENTITY, LineCap, LineJoin, Matrix, Node, Page, Paint, SourceMeta, TilingPatternDefinition,
    compose,
};

mod annotation;
mod blend;
mod cmap;
mod codec;
mod collection;
mod color;
mod content;
mod document;
mod filters;
mod font;
mod font_name;
mod form;
mod function;
mod glyph_name;
mod glyph_order;
mod image;
mod interpreter;
mod japan1;
#[cfg(not(target_arch = "wasm32"))]
mod jpx;
pub(crate) mod labels;
mod load;
mod mesh;
mod owner_password;
mod salvage;
mod shading;
mod syntax;
mod transfer;
mod truetype;

pub(crate) use image::screen_jpeg;

use blend::isolate_blended_page_content;
#[cfg(test)]
use codec::{InlineImageSpec, ccitt_spec_from_stream};
use content::{is_pdf_delimiter, page_content_with_limit};
use document::{
    has_catalog_embedded_file, has_geospatial_viewport, has_signature_data, has_xfa_form,
    hidden_optional_content_groups, inherited_page_array, inherited_page_number, page_matrix,
    page_resource_dicts, page_user_unit, visible_page_box,
};
use font::{FontDecoder, build_font_decoders};
#[cfg(test)]
use font::{FontFallback, Type1Cache};
use font_name::{cjk_font_stack, clean_font_name, is_browser_font_family};
#[cfg(test)]
use font_name::{pdf_font_stack, should_outline_pdf_text, stable_pdf_symbol_fallback};
use form::{gray_paint, parse_da_color_values, rgb_paint};
#[cfg(test)]
use function::{evaluate_pdf_function, evaluate_pdf_function_inputs};
use load::load_document_bytes;
#[cfg(test)]
use load::{contains_pdf_name, load_document, rebuild_cross_references};

const MAX_GRAPHICS_STACK: usize = 256;
const MAX_FORM_DEPTH: usize = 32;
/// Work one page may do, counted in content operators across every nested
/// form, pattern, soft mask and Type3 glyph. Starting a nested content
/// stream costs `NESTED_CONTENT_COST`, so a fan-out of forms that draw
/// nothing still uses the budget up instead of running for hours.
const MAX_PDF_PAGE_OPERATIONS: usize = 10_000_000;
const NESTED_CONTENT_COST: usize = 64;
/// Work a whole document may do. The per-page budgets do not stop a file
/// whose thousands of pages all share one heavy content stream from taking
/// hours and writing tens of gigabytes of SVG.
const MAX_PDF_DOCUMENT_OPERATIONS: usize = 100_000_000;
const MAX_PDF_DOCUMENT_NODES: usize = 10_000_000;
/// Text bytes one page may show. Each shown glyph adds tens of bytes of SVG,
/// so a single string of millions of characters would otherwise become a
/// page file of hundreds of megabytes; a dense page of real text shows a
/// few tens of thousands.
const MAX_PDF_PAGE_TEXT_BYTES: usize = 2_000_000;

/// Work counted across one page and every content stream nested in it.
#[derive(Default)]
struct PageBudget {
    operations: Cell<usize>,
    text_bytes: Cell<usize>,
    /// Bytes of `/ActualText` read, counted each time a sequence uses it: a
    /// small file can name one long string many times.
    actual_text_bytes: Cell<usize>,
}
const MAX_PAGE_MESH_TRIANGLES: usize = 50_000;
const MAX_PDF_ANNOTATIONS_PER_PAGE: usize = 10_000;
const MAX_PDF_PAGE_NODES: usize = 250_000;
const MAX_PDF_CHOICE_OPTIONS: usize = 10_000;
const MAX_PDF_CHOICE_TEXT_BYTES: usize = 2 * 1024 * 1024;
const MAX_PDF_FORM_VALUE_BYTES: usize = 2 * 1024 * 1024;
const MAX_PDF_DEFAULT_APPEARANCE_BYTES: usize = 64 * 1024;
const MAX_PDF_JPX_PIXELS: usize = 20_000_000;
const MAX_PDF_JPX_DECODED_SAMPLE_BYTES: usize = 128 * 1024 * 1024;
const MAX_PDF_JPX_PNG_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
struct JpxSampleLayout {
    row_bytes: usize,
    width: usize,
    height: usize,
    components: usize,
    bits: usize,
}

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let bytes = read_limited_file(path, options.max_input_bytes, "PDF input")?;
    convert_bytes(&bytes, options, sink)
}

/// Convert a bounded PDF byte buffer without routing it through a temporary
/// file. Container formats such as DICOM can safely reuse the PDF renderer
/// after validating and extracting an embedded PDF stream.
pub(crate) fn convert_bytes(
    bytes: &[u8],
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    if bytes.len() as u64 > options.max_input_bytes {
        return Err(Error::LimitExceeded(format!(
            "PDF input exceeds maximum limit of {} bytes",
            options.max_input_bytes
        )));
    }
    let password = options.password.as_deref().unwrap_or_default();
    let locked = || {
        Error::Unsupported(
            if password.is_empty() {
                "the PDF is encrypted and needs a password to open"
            } else {
                "the PDF is encrypted and the password given does not open it"
            }
            .into(),
        )
    };
    let (document, recovery_warning) = match load_document_bytes(
        bytes,
        password,
        options.max_zip_entry_bytes,
        options.max_input_bytes,
    ) {
        Err(Error::Pdf(lopdf::Error::InvalidPassword)) => return Err(locked()),
        loaded => loaded?,
    };
    // A document whose password is not the one given may load without its
    // objects and without saying why.
    if document.is_encrypted()
        || (document.get_pages().is_empty() && bytes.windows(8).any(|window| window == b"/Encrypt"))
    {
        return Err(locked());
    }
    // A document that declared /Encrypt but no longer carries it was unlocked
    // with the empty user password while loading. lopdf discards per-object
    // decryption failures, so streams can survive that pass still encrypted;
    // `render_page` uses this to explain a page that decodes to nothing.
    let decrypted_in_place = document.was_encrypted();
    let pages = document.get_pages().into_iter().collect::<Vec<_>>();
    if pages.len() > options.max_pages {
        return Err(Error::LimitExceeded(format!(
            "PDF contains {} pages; maximum is {}",
            pages.len(),
            options.max_pages
        )));
    }
    let page_content_limit = usize::try_from(options.max_zip_entry_bytes)
        .unwrap_or(usize::MAX)
        .min(usize::MAX / 2);
    let mut warnings = Vec::new();
    warnings.extend(recovery_warning);
    if has_xfa_form(&document) {
        warnings.push(
            "PDF contains an XFA form. Only static PDF content is converted; XFA layout and fields are not evaluated. The result may show only a viewer notice."
                .into(),
        );
    }
    if has_catalog_embedded_file(&document) {
        warnings.push(
            "PDF contains one or more embedded files. Their contents are not converted or included in page text.".into(),
        );
    }
    if has_signature_data(&document) {
        warnings.push(
            "PDF contains signature data. This preview neither verifies nor preserves digital signatures. Verify the original PDF.".into(),
        );
    }
    let labels = labels::read(&document, pages.len(), &mut warnings);
    let mut consume = |mut page: Page| {
        if let Some(label) = labels.get(page.number - 1) {
            page.source_report = Some(serde_json::json!({"page_label": label}));
        }
        sink.consume(page)
    };
    let mut work = PageWork::default();
    #[cfg(not(target_arch = "wasm32"))]
    if options.jobs > 1 && pages.len() > 1 {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(options.jobs)
            .build()
            .map_err(|error| {
                Error::InvalidInput(format!("cannot create PDF worker pool: {error}"))
            })?;
        for batch in pages.chunks(options.jobs.max(1)) {
            let rendered = pool.install(|| {
                batch
                    .par_iter()
                    .map(|(page_number, page_id)| {
                        render_page(
                            &document,
                            *page_number as usize,
                            *page_id,
                            page_content_limit,
                            options.outline_embedded_pdf_text,
                            decrypted_in_place,
                        )
                    })
                    .collect::<Vec<_>>()
            });
            for page in rendered {
                let (page, page_work) = page?;
                work.add(page_work)?;
                warnings.extend(page.warnings.iter().cloned());
                consume(page)?;
            }
        }
        return Ok(deduplicate(warnings));
    }
    for (page_number, page_id) in pages {
        let (page, page_work) = render_page(
            &document,
            page_number as usize,
            page_id,
            page_content_limit,
            options.outline_embedded_pdf_text,
            decrypted_in_place,
        )?;
        work.add(page_work)?;
        warnings.extend(page.warnings.iter().cloned());
        consume(page)?;
    }
    Ok(deduplicate(warnings))
}

fn render_page(
    document: &Document,
    page_number: usize,
    page_id: ObjectId,
    content_limit: usize,
    outline_embedded_pdf_text: bool,
    decrypted_in_place: bool,
) -> Result<(Page, PageWork)> {
    let box_values = visible_page_box(
        inherited_page_array(document, page_id, b"MediaBox"),
        inherited_page_array(document, page_id, b"CropBox"),
    );
    let rotation = inherited_page_number(document, page_id, b"Rotate")
        .unwrap_or(0.0)
        .round() as i32;
    let rotation = rotation.rem_euclid(360);
    let (user_unit, user_unit_warning) = page_user_unit(document, page_id)?;
    // An enlarged user-space unit can span many points. Apply the minimum
    // in points, not in those units, while keeping the existing fallback
    // for degenerate boxes and the behaviour of non-enlarged pages.
    let extent = |span: f64| {
        if user_unit > 1.0 && span > 0.0 {
            (span * user_unit).max(1.0)
        } else {
            span.max(1.0) * user_unit
        }
    };
    let source_width = extent((box_values[2] - box_values[0]).abs());
    let source_height = extent((box_values[3] - box_values[1]).abs());
    let (width, height) = if matches!(rotation, 90 | 270) {
        (source_height, source_width)
    } else {
        (source_width, source_height)
    };
    let page_matrix = compose(
        [user_unit, 0.0, 0.0, user_unit, 0.0, 0.0],
        page_matrix(box_values, rotation),
    );
    let mut page = Page::new(page_number, width, height, "pdf");
    page.description = format!("PDF page {page_number} converted from content operators");
    page.source_space = Some(crate::ir::SourceSpace {
        name: "pdf-user-space".into(),
        unit: "pt".into(),
        to_page: page_matrix,
        visible_box: Some(box_values),
        rotation,
    });
    if let Some(warning) = user_unit_warning {
        page.warn(warning);
    }
    if has_geospatial_viewport(document, page_id) {
        page.warn(
            "PDF viewport georeferencing was not applied; this preview uses page coordinates, not geographic coordinates",
        );
    }
    let content_bytes = page_content_with_limit(document, page_id, content_limit)?;
    let fonts = build_font_decoders(document, page_id, content_limit, &mut page)?;
    let mut interpreter = Interpreter {
        document,
        page: &mut page,
        page_matrix,
        page_id,
        fonts,
        resources: Vec::new(),
        state: GraphicsState::default(),
        content_base_ctm: IDENTITY,
        stack: Vec::new(),
        path: PathBuilder::default(),
        pending_clip_rule: None,
        text: TextState::default(),
        node_counter: 0,
        text_array_nodes: None,
        clip_counter: 0,
        mask_counter: 0,
        compatibility_depth: 0,
        visited_forms: HashSet::new(),
        visited_patterns: HashSet::new(),
        mesh_output_count: Rc::new(Cell::new(0)),
        hidden_ocgs: hidden_optional_content_groups(document),
        marked_content_hidden: false,
        marked_content_stack: Vec::new(),
        actual_text: None,
        content_limit,
        outline_embedded_pdf_text,
        nesting: 0,
        current_depth: 0,
        budget: Rc::new(PageBudget::default()),
        unsaved_states: 0,
        uncoloured_glyph: false,
    };
    interpreter.interpret_content(&content_bytes, 0)?;
    if !interpreter.stack.is_empty() {
        interpreter
            .page
            .warn("PDF graphics-state stack was not balanced at end of page");
    }
    interpreter.render_annotations()?;
    let work = PageWork {
        operations: interpreter.budget.operations.get(),
        nodes: interpreter.node_counter,
    };
    isolate_blended_page_content(&mut page);
    // A page that consumed a content stream yet drew nothing is indistinguishable
    // from a genuinely empty page in the SVG, so say which one it was. The most
    // common cause is a stream that survived loading still encrypted: lopdf
    // ignores per-object decryption failures, and the resulting bytes decode as
    // a few meaningless operators rather than as an error.
    let content_is_blank = content_bytes
        .iter()
        .all(|byte| byte.is_ascii_whitespace() || *byte == 0);
    if page.nodes.is_empty() && !content_is_blank {
        if decrypted_in_place {
            page.warn(format!(
                "PDF page {page_number} drew nothing from {} byte(s) of content; the document was encrypted and this stream was probably not decrypted",
                content_bytes.len()
            ));
        } else {
            page.warn(format!(
                "PDF page {page_number} drew nothing from {} byte(s) of content",
                content_bytes.len()
            ));
        }
    }
    Ok((page, work))
}

/// How much one rendered page cost, added up across the document.
#[derive(Clone, Copy, Default)]
struct PageWork {
    operations: usize,
    nodes: usize,
}

impl PageWork {
    fn add(&mut self, other: PageWork) -> Result<()> {
        self.operations = self.operations.saturating_add(other.operations);
        self.nodes = self.nodes.saturating_add(other.nodes);
        if self.operations > MAX_PDF_DOCUMENT_OPERATIONS {
            return Err(Error::LimitExceeded(format!(
                "PDF needs more than {MAX_PDF_DOCUMENT_OPERATIONS} content operations across its pages"
            )));
        }
        if self.nodes > MAX_PDF_DOCUMENT_NODES {
            return Err(Error::LimitExceeded(format!(
                "PDF draws more than {MAX_PDF_DOCUMENT_NODES} elements across its pages"
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct GraphicsState {
    ctm: Matrix,
    fill: Paint,
    stroke: Paint,
    fill_color_space: Object,
    stroke_color_space: Object,
    fill_pattern_clip: Option<PatternClip>,
    stroke_pattern_clip: Option<PatternClip>,
    line_width: f64,
    line_cap: LineCap,
    line_join: LineJoin,
    miter_limit: f64,
    dash_array: Vec<f64>,
    dash_offset: f64,
    fill_alpha: f64,
    stroke_alpha: f64,
    clip_id: Option<String>,
    blend_mode: String,
    mask_id: Option<String>,
    alpha_is_shape: bool,
    /// The transfer functions of `gs`, or `None` for colours as they are.
    transfer: Option<Rc<transfer::Transfer>>,
}

impl Default for GraphicsState {
    fn default() -> Self {
        Self {
            ctm: IDENTITY,
            fill: Paint::solid("#000000"),
            stroke: Paint::solid("#000000"),
            fill_color_space: Object::Name(b"DeviceGray".to_vec()),
            stroke_color_space: Object::Name(b"DeviceGray".to_vec()),
            fill_pattern_clip: None,
            stroke_pattern_clip: None,
            line_width: 1.0,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Miter,
            miter_limit: 10.0,
            dash_array: Vec::new(),
            dash_offset: 0.0,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
            clip_id: None,
            blend_mode: "normal".into(),
            mask_id: None,
            alpha_is_shape: false,
            transfer: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct PatternClip {
    bbox: [f64; 4],
    matrix: Matrix,
}

#[derive(Clone, Debug)]
struct TextState {
    font_name: Vec<u8>,
    font_size: f64,
    /// `Tf` was given a negative size, which turns text space by 180°.
    font_size_negative: bool,
    text_matrix: Matrix,
    line_matrix: Matrix,
    character_spacing: f64,
    word_spacing: f64,
    horizontal_scale: f64,
    leading: f64,
    rise: f64,
    rendering_mode: i64,
    pending_clips: Vec<PendingTextClip>,
}

#[derive(Clone, Debug)]
struct SavedTextParameters {
    font_name: Vec<u8>,
    font_size: f64,
    font_size_negative: bool,
    character_spacing: f64,
    word_spacing: f64,
    horizontal_scale: f64,
    leading: f64,
    rise: f64,
    rendering_mode: i64,
}

#[derive(Clone, Debug)]
struct SavedGraphicsState {
    graphics: GraphicsState,
    text: SavedTextParameters,
}

impl TextState {
    fn saved_parameters(&self) -> SavedTextParameters {
        SavedTextParameters {
            font_name: self.font_name.clone(),
            font_size: self.font_size,
            font_size_negative: self.font_size_negative,
            character_spacing: self.character_spacing,
            word_spacing: self.word_spacing,
            horizontal_scale: self.horizontal_scale,
            leading: self.leading,
            rise: self.rise,
            rendering_mode: self.rendering_mode,
        }
    }

    fn restore_parameters(&mut self, saved: SavedTextParameters) {
        self.font_name = saved.font_name;
        self.font_size = saved.font_size;
        self.font_size_negative = saved.font_size_negative;
        self.character_spacing = saved.character_spacing;
        self.word_spacing = saved.word_spacing;
        self.horizontal_scale = saved.horizontal_scale;
        self.leading = saved.leading;
        self.rise = saved.rise;
        self.rendering_mode = saved.rendering_mode;
    }
}

#[derive(Clone, Debug)]
struct PendingTextClip {
    d: String,
    transform: Matrix,
}

impl Default for TextState {
    fn default() -> Self {
        Self {
            font_name: Vec::new(),
            font_size: 12.0,
            font_size_negative: false,
            text_matrix: IDENTITY,
            line_matrix: IDENTITY,
            character_spacing: 0.0,
            word_spacing: 0.0,
            horizontal_scale: 1.0,
            leading: 0.0,
            rise: 0.0,
            rendering_mode: 0,
            pending_clips: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct PathBuilder {
    data: String,
    has_content: bool,
    current_point: Option<(f64, f64)>,
    subpath_start: Option<(f64, f64)>,
    /// `Some([x, y, width, height])` exactly when the path so far consists
    /// of nothing but a single `re` rectangle -- reset to `None` by any
    /// other path-construction call. Lets a fill notice a degenerate
    /// (zero-width or zero-height) rectangle specifically, without
    /// misfiring on a complex path that coincidentally has a zero-area
    /// bounding box for unrelated reasons (an even-odd "hole" fill, say).
    bare_rect: Option<[f64; 4]>,
}

impl PathBuilder {
    fn command(&mut self, operator: &str, values: &[f64]) {
        self.bare_rect = None;
        if self.has_content {
            self.data.push(' ');
        }
        self.data.push_str(operator);
        for value in values {
            self.data.push(' ');
            self.data.push_str(&fmt(*value));
        }
        self.has_content = true;
        match operator {
            "M" if values.len() >= 2 => {
                let point = (values[0], values[1]);
                self.current_point = Some(point);
                self.subpath_start = Some(point);
            }
            "L" if values.len() >= 2 => {
                self.current_point = Some((values[0], values[1]));
            }
            "C" if values.len() >= 6 => {
                self.current_point = Some((values[4], values[5]));
            }
            "Z" => self.current_point = self.subpath_start,
            _ => {}
        }
    }

    /// Adds a `re` rectangle, tracking it as a `bare_rect` when it is the
    /// path's only content so far.
    fn add_rect(&mut self, x: f64, y: f64, width: f64, height: f64) {
        let is_first = !self.has_content;
        self.command("M", &[x, y]);
        self.command("L", &[x + width, y]);
        self.command("L", &[x + width, y + height]);
        self.command("L", &[x, y + height]);
        self.command("Z", &[]);
        if is_first {
            self.bare_rect = Some([x, y, width, height]);
        }
    }

    fn take(&mut self) -> String {
        self.has_content = false;
        self.current_point = None;
        self.subpath_start = None;
        self.bare_rect = None;
        std::mem::take(&mut self.data)
    }

    fn clear(&mut self) {
        self.data.clear();
        self.has_content = false;
        self.current_point = None;
        self.subpath_start = None;
        self.bare_rect = None;
    }
}

/// SVG path data written by [`PathBuilder`] without the subpaths whose
/// points all coincide.
fn without_degenerate_subpaths(d: &str) -> String {
    let mut kept = Vec::new();
    let mut subpath: Vec<&str> = Vec::new();
    let flush = |subpath: &mut Vec<&str>, kept: &mut Vec<String>| {
        let numbers = subpath
            .iter()
            .filter_map(|token| token.parse::<f64>().ok())
            .collect::<Vec<_>>();
        let mut points = numbers.chunks_exact(2);
        let degenerate = points
            .next()
            .is_none_or(|first| points.all(|point| point == first));
        if !degenerate {
            kept.push(subpath.join(" "));
        }
        subpath.clear();
    };
    for token in d.split_whitespace() {
        if token == "M" && !subpath.is_empty() {
            flush(&mut subpath, &mut kept);
        }
        subpath.push(token);
    }
    if !subpath.is_empty() {
        flush(&mut subpath, &mut kept);
    }
    kept.join(" ")
}

/// Re-expresses a pattern or gradient paint defined in `previous` space for
/// content drawn in `next` space, adding a variant pattern to `patterns`.
fn rebase_pattern_paint(
    patterns: &mut Vec<TilingPatternDefinition>,
    paint: &Paint,
    previous: Matrix,
    next: Matrix,
) -> Paint {
    let Some(inverse) = inverse_matrix(next) else {
        return paint.clone();
    };
    let (id, opacity) = match paint {
        Paint::PatternRef { id, opacity } => (id, opacity),
        Paint::LinearGradient(gradient) => {
            let mut gradient = gradient.clone();
            if let Some((x1, y1, x2, y2)) = shading::transformed_axial_axis(
                compose(inverse, previous),
                gradient.x1,
                gradient.y1,
                gradient.x2,
                gradient.y2,
            ) {
                (gradient.x1, gradient.y1) = (x1, y1);
                (gradient.x2, gradient.y2) = (x2, y2);
            }
            return Paint::LinearGradient(gradient);
        }
        Paint::RadialGradient(gradient) => {
            let mut gradient = gradient.clone();
            gradient.transform = compose(inverse, compose(previous, gradient.transform));
            return Paint::RadialGradient(gradient);
        }
        Paint::None | Paint::Solid { .. } => return paint.clone(),
    };
    let Some(mut definition) = patterns.iter().find(|pattern| pattern.id == *id).cloned() else {
        return paint.clone();
    };
    definition.transform = compose(inverse, compose(previous, definition.transform));
    definition.id = pattern_variant_id(id, definition.transform);
    let variant_id = definition.id.clone();
    if !patterns.iter().any(|pattern| pattern.id == variant_id) {
        patterns.push(definition);
    }
    Paint::PatternRef {
        id: variant_id,
        opacity: *opacity,
    }
}

/// The kind of operand a content operator expects.
#[derive(Clone, Copy, Debug)]
enum OperandKind {
    Number,
    Name,
    String,
    Array,
    /// A property list: a dictionary or the name of one.
    Properties,
}

impl OperandKind {
    fn accepts(self, operand: &Object) -> bool {
        match self {
            Self::Number => matches!(operand, Object::Integer(_) | Object::Real(_)),
            Self::Name => matches!(operand, Object::Name(_)),
            Self::String => matches!(operand, Object::String(..)),
            Self::Array => matches!(operand, Object::Array(_)),
            Self::Properties => matches!(operand, Object::Name(_) | Object::Dictionary(_)),
        }
    }
}

/// The operands of content operators that take a fixed number of them
/// (ISO 32000-1, Annex A). Colour operators that take a variable number
/// (`sc`, `scn` and their stroking forms) and operators without operands
/// are not listed.
fn operand_signature(operator: &str) -> Option<&'static [OperandKind]> {
    use OperandKind::{Array, Name, Number, Properties, String};
    Some(match operator {
        "w" | "M" | "i" | "g" | "G" | "Tc" | "Tw" | "Tz" | "TL" | "Ts" | "J" | "j" | "Tr" => {
            &[Number]
        }
        "m" | "l" | "Td" | "TD" | "d0" => &[Number; 2],
        "rg" | "RG" => &[Number; 3],
        "v" | "y" | "re" | "k" | "K" => &[Number; 4],
        "c" | "cm" | "Tm" | "d1" => &[Number; 6],
        "gs" | "cs" | "CS" | "Do" | "sh" | "ri" | "BMC" | "MP" => &[Name],
        "Tj" | "'" => &[String],
        "\"" => &[Number, Number, String],
        "TJ" => &[Array],
        "d" => &[Array, Number],
        "Tf" => &[Name, Number],
        "BDC" | "DP" => &[Name, Properties],
        _ => return None,
    })
}

struct Interpreter<'a, 'page> {
    document: &'a Document,
    page: &'page mut Page,
    page_matrix: Matrix,
    page_id: ObjectId,
    fonts: HashMap<Vec<u8>, FontDecoder>,
    resources: Vec<Dictionary>,
    state: GraphicsState,
    content_base_ctm: Matrix,
    stack: Vec<SavedGraphicsState>,
    path: PathBuilder,
    pending_clip_rule: Option<String>,
    text: TextState,
    node_counter: usize,
    /// The ids of the text nodes the `TJ` array being shown has drawn so
    /// far; `None` outside a `TJ` operator.
    text_array_nodes: Option<Vec<String>>,
    clip_counter: usize,
    mask_counter: usize,
    compatibility_depth: usize,
    visited_forms: HashSet<ObjectId>,
    visited_patterns: HashSet<ObjectId>,
    mesh_output_count: Rc<Cell<usize>>,
    hidden_ocgs: HashSet<ObjectId>,
    marked_content_hidden: bool,
    marked_content_stack: Vec<bool>,
    /// The outermost marked-content sequence with an `/ActualText`.
    actual_text: Option<ActualTextSequence>,
    content_limit: usize,
    outline_embedded_pdf_text: bool,
    /// Depth of the content stream that started this interpreter, so a
    /// soft mask, pattern or Type3 glyph nested in a form keeps counting
    /// towards `MAX_FORM_DEPTH` instead of starting again from zero.
    nesting: usize,
    current_depth: usize,
    budget: Rc<PageBudget>,
    /// `q` operators past `MAX_GRAPHICS_STACK` that saved nothing.
    unsaved_states: usize,
    /// Set by `d1` in a Type3 glyph: the glyph is a shape painted in the
    /// colour of the text, and its own colour operators are ignored
    /// (ISO 32000-1 9.6.5), as poppler ignores them.
    uncoloured_glyph: bool,
}

/// An open marked-content sequence whose `/ActualText` replaces its text.
struct ActualTextSequence {
    text: String,
    /// The length of the marked-content stack outside the sequence.
    depth: usize,
    /// The number of page nodes when the sequence began.
    first_node: usize,
}

fn inverse_matrix(matrix: Matrix) -> Option<Matrix> {
    let [a, b, c, d, e, f] = matrix;
    let determinant = a * d - b * c;
    if determinant.abs() <= 1e-15 {
        return None;
    }
    Some([
        d / determinant,
        -b / determinant,
        -c / determinant,
        a / determinant,
        (c * f - d * e) / determinant,
        (b * e - a * f) / determinant,
    ])
}

fn matrix_maximum_scale(matrix: Matrix) -> f64 {
    let [a, b, c, d, _, _] = matrix;
    let first_squared = a * a + b * b;
    let second_squared = c * c + d * d;
    let cross = a * c + b * d;
    let discriminant = (first_squared - second_squared).hypot(2.0 * cross);
    ((first_squared + second_squared + discriminant) / 2.0)
        .max(0.0)
        .sqrt()
}

fn rectangle_path(x: f64, y: f64, width: f64, height: f64) -> String {
    format!(
        "M {} {} H {} V {} H {} Z",
        fmt(x),
        fmt(y),
        fmt(x + width),
        fmt(y + height),
        fmt(x)
    )
}

fn quadrilateral_path(points: [(f64, f64); 4]) -> String {
    format!(
        "M {} {} L {} {} L {} {} L {} {} Z",
        fmt(points[0].0),
        fmt(points[0].1),
        fmt(points[1].0),
        fmt(points[1].1),
        fmt(points[2].0),
        fmt(points[2].1),
        fmt(points[3].0),
        fmt(points[3].1),
    )
}

/// Builds a pattern whose tile starts at `corner` in pattern space, written
/// as a tile at the origin with the offset moved into its transform.
///
/// SVG puts a pattern's content origin at the tile's own `x`/`y` (SVG 1.1
/// 13.3), and browsers do so, but librsvg draws the content at its own
/// coordinates instead. A tile at the origin reads the same either way: the
/// content is shifted back by the corner and the transform shifts it forward
/// again, so a mesh, function or tiling pattern whose bounds do not start
/// at zero is neither displaced nor cut off by its own tile.
fn origin_tile_pattern(
    id: String,
    corner: [f64; 2],
    width: f64,
    height: f64,
    transform: Matrix,
    nodes: Vec<Node>,
) -> TilingPatternDefinition {
    let [x, y] = corner;
    let nodes = if (x == 0.0 && y == 0.0) || nodes.is_empty() {
        nodes
    } else {
        vec![Node::Group {
            id: format!("{id}-content"),
            nodes,
            transform: [1.0, 0.0, 0.0, 1.0, -x, -y],
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta {
                kind: "pattern-content".into(),
                ..SourceMeta::default()
            },
        }]
    };
    TilingPatternDefinition {
        id,
        x: 0.0,
        y: 0.0,
        width,
        height,
        transform: compose(transform, [1.0, 0.0, 0.0, 1.0, x, y]),
        nodes,
    }
}

/// A small margin added to a tessellated shading pattern's tile size (but
/// not to its clip, which stays exact), so the tile's own repeat boundary
/// falls just outside the visibly clipped area. Without it, anti-aliasing
/// at the clip edge can let a sliver of the adjacent repeated tile bleed
/// through, since patterns unlike a real PDF shading pattern are shown by
/// tiling rather than painted once.
fn pattern_tile_margin(span: f64) -> f64 {
    span.abs().max(1.0) * 0.002
}

fn matrix_operands(operands: &[Object]) -> Option<Matrix> {
    let values = numbers(operands, 6);
    (values.len() == 6).then(|| {
        [
            values[0], values[1], values[2], values[3], values[4], values[5],
        ]
    })
}

fn numbers(operands: &[Object], maximum: usize) -> Vec<f64> {
    operands
        .iter()
        .take(maximum)
        .filter_map(|object| number(Some(object)))
        .collect()
}

fn number(object: Option<&Object>) -> Option<f64> {
    match object? {
        Object::Integer(value) => Some(*value as f64),
        Object::Real(value) => Some(f64::from(*value)),
        _ => None,
    }
}

fn integer(object: Option<&Object>) -> Option<i64> {
    match object? {
        Object::Integer(value) => Some(*value),
        Object::Real(value) => Some(value.round() as i64),
        _ => None,
    }
}

fn name(object: Option<&Object>) -> Option<&[u8]> {
    object?.as_name().ok()
}

fn string_bytes(object: Option<&Object>) -> Option<&[u8]> {
    object?.as_str().ok()
}

/// Largest `/Indexed` colour lookup table read: 256 entries of up to 32
/// components. A longer stream is a decompression bomb, not a palette.
const MAX_INDEXED_LOOKUP_BYTES: usize = 256 * 32;

fn object_bytes(object: &Object) -> Option<Vec<u8>> {
    match object {
        Object::String(bytes, _) => Some(bytes.clone()),
        Object::Stream(stream) => {
            match filters::decoded_content(stream, MAX_INDEXED_LOOKUP_BYTES) {
                Ok(bytes) => Some(bytes),
                Err(Error::LimitExceeded(_)) => None,
                Err(_) => Some(stream.content.clone()),
            }
        }
        _ => None,
    }
}

fn parse_pdf_hex_color(color: &str) -> Option<[u8; 3]> {
    crate::svg::color::parse_rrggbb(color)
}

/// A coordinate or length of the PDF writer: five decimals, spelled by the
/// shared SVG number writer.
fn fmt(value: f64) -> String {
    crate::svg::number(value, 5)
}

fn pattern_variant_id(source_id: &str, transform: Matrix) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in source_id.bytes().chain(
        transform
            .iter()
            .flat_map(|value| value.to_bits().to_be_bytes()),
    ) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("pdf-pattern-variant-{hash:016x}")
}

fn deduplicate(values: Vec<String>) -> Vec<String> {
    let mut result = Vec::new();
    for value in values {
        if !result.contains(&value) {
            result.push(value);
        }
    }
    result
}

#[cfg(test)]
mod font_test_data;

#[cfg(test)]
mod tests {
    use super::*;

    /// PDF coordinates come from the shared SVG number writer (#558).
    /// Ordinary values are spelled as before. What changed: `-0` and values
    /// that round to it are `0`, NaN and infinity are `0` instead of `NaN`
    /// and `inf`, and a value halfway between two steps rounds away from zero.
    #[test]
    fn coordinates_are_written_by_the_shared_svg_number_writer() {
        assert_eq!(fmt(0.0), "0");
        assert_eq!(fmt(12.0), "12");
        assert_eq!(fmt(-3.5), "-3.5");
        assert_eq!(fmt(595.276), "595.276");
        assert_eq!(fmt(0.1 + 0.2), "0.3");
        assert_eq!(fmt(1.0 / 3.0), "0.33333");
        assert_eq!(fmt(-2.0 / 3.0), "-0.66667");
        assert_eq!(fmt(0.000_004), "0");
        assert_eq!(fmt(1e9 + 0.25), "1000000000.25");

        assert_eq!(fmt(-0.0), "0");
        assert_eq!(fmt(-0.000_001), "0");
        assert_eq!(fmt(f64::NAN), "0");
        assert_eq!(fmt(f64::INFINITY), "0");
        assert_eq!(fmt(f64::NEG_INFINITY), "0");
        // 0.328125 is exactly 21/64: halfway between 0.32812 and 0.32813.
        assert_eq!(fmt(0.328_125), "0.32813");
        assert_eq!(fmt(-0.328_125), "-0.32813");
        // The nearest binary value is a little under the half; the decimal
        // the file wrote is what rounds.
        assert_eq!(fmt(105.197_975), "105.19798");
    }

    #[test]
    fn signature_data_requires_reachable_populated_signature_fields() {
        use lopdf::dictionary;
        let mut doc = Document::new();
        let value = doc.add_object(dictionary! {
            "ByteRange" => vec![0.into(), 1.into(), 2.into(), 3.into()],
            "Contents" => Object::string_literal(vec![1u8, 2, 3]),
        });
        let child = doc.add_object(dictionary! {
            "Rect" => vec![0.into(), 0.into(), 0.into(), 0.into()],
        });
        let parent = doc.add_object(dictionary! {"FT" => "Sig"});
        doc.get_dictionary_mut(parent)
            .unwrap()
            .set("Kids", vec![parent.into(), child.into()]);
        let root = doc.add_object(dictionary! {
            "Type" => "Catalog", "AcroForm" => dictionary! {"Fields" => vec![parent.into()]},
        });
        doc.trailer.set("Root", root);
        assert!(!has_signature_data(&doc));
        doc.get_dictionary_mut(child).unwrap().set("V", value);
        assert!(has_signature_data(&doc));
        doc.get_dictionary_mut(child).unwrap().set("FT", "Tx");
        assert!(!has_signature_data(&doc));
        doc.get_dictionary_mut(child).unwrap().set("FT", "Sig");
        assert!(has_signature_data(&doc));
        doc.get_dictionary_mut(value)
            .unwrap()
            .set("Contents", Object::string_literal(vec![0u8; 256]));
        assert!(!has_signature_data(&doc));
        doc.get_dictionary_mut(value)
            .unwrap()
            .set("Contents", Object::string_literal(vec![1u8]));
        doc.get_dictionary_mut(value).unwrap().remove(b"ByteRange");
        assert!(!has_signature_data(&doc));
    }

    /// Thousands of pages sharing one heavy content stream each stay inside
    /// the per-page budgets; the document totals are what stop them.
    #[test]
    fn rejects_documents_whose_pages_add_up_past_the_document_budget() {
        let heavy_page = PageWork {
            operations: MAX_PDF_PAGE_OPERATIONS,
            nodes: MAX_PDF_PAGE_NODES,
        };
        let mut total = PageWork::default();
        let mut pages = 0;
        let error = loop {
            match total.add(heavy_page) {
                Ok(()) => pages += 1,
                Err(error) => break error,
            }
            assert!(pages < 1_000, "the document budget never ran out");
        };
        assert!(matches!(error, Error::LimitExceeded(_)), "{error}");
        assert_eq!(
            pages,
            (MAX_PDF_DOCUMENT_OPERATIONS / MAX_PDF_PAGE_OPERATIONS)
                .min(MAX_PDF_DOCUMENT_NODES / MAX_PDF_PAGE_NODES)
        );

        let mut light = PageWork::default();
        for _ in 0..10_000 {
            light
                .add(PageWork {
                    operations: 5_000,
                    nodes: 500,
                })
                .unwrap();
        }
    }

    #[test]
    fn recovery_rejects_huge_object_numbers_before_expanding_xref() {
        let input = b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\n4294967294 0 obj <<>> endobj";
        assert!(rebuild_cross_references(input).is_none());
    }

    #[test]
    fn recovery_preserves_object_generations() {
        let input = b"%PDF-1.4\n1 7 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [] /Count 0 >> endobj\n";
        let recovered = rebuild_cross_references(input).unwrap();
        let document = Document::load_mem(&recovered).unwrap();
        assert_eq!(
            document
                .trailer
                .get(b"Root")
                .unwrap()
                .as_reference()
                .unwrap(),
            (1, 7)
        );
        assert!(document.get_object((1, 7)).is_ok());
    }

    #[test]
    fn recovery_detects_escaped_encryption_names() {
        for input in [
            b"/Encrypt 9 0 R".as_slice(),
            b"/E#6ecrypt 9 0 R",
            b"/#45ncrypt 9 0 R",
        ] {
            assert!(contains_pdf_name(input, b"Encrypt"));
        }
        assert!(!contains_pdf_name(b"/EncryptionInfo", b"Encrypt"));
    }

    #[test]
    fn invalid_pdf_recovery_honors_the_bounded_source_read() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("oversized.pdf");
        std::fs::write(&path, b"not a pdf and larger than the configured budget").unwrap();

        assert!(matches!(
            load_document(&path, 1024, 8),
            Err(Error::LimitExceeded(_))
        ));
    }

    fn test_font_decoder(data: Vec<u8>) -> FontDecoder {
        FontDecoder {
            family: "Synthetic Font".into(),
            bold: false,
            italic: false,
            requires_outline: true,
            font_data: Some(data.into()),
            glyph_names: HashMap::new(),
            unicode_map: HashMap::new(),
            code_lengths: vec![1],
            fallback_kind: FontFallback::OneByte,
            widths: HashMap::from([(65, 500.0), (32, 250.0)]),
            default_width: 500.0,
            type3: None,
            vertical: None,
            type1: Type1Cache::default(),
            identity_cid: false,
            cid_to_gid_map: None,
            cid_cmap: None,
            japan1_labels: None,
            predefined_cmap: None,
            collection: None,
            embedded_text: Default::default(),
            word_space_cid: None,
            generic_family: None,
            unknown_glyph_numbers: false,
        }
    }

    #[test]
    fn outlines_true_type_in_font_units_with_pdf_advances_and_spaces() {
        let decoder = test_font_decoder(font_test_data::font(None, false, false));
        let path = decoder.outline_path(b"A A", 0.1, 0.2).unwrap();
        assert!(path.contains("M 0 0"), "{path}");
        assert!(path.contains("L 0.5 0"), "{path}");
        assert!(path.contains("M 1.15 0"), "{path}");
        assert_eq!(path.matches('M').count(), 2);
        assert_eq!(decoder.outline_path(b" ", 0.0, 0.0).unwrap(), "");
    }

    #[test]
    fn outlines_true_type_curves_and_composites() {
        let decoder = test_font_decoder(font_test_data::font(None, false, true));
        assert!(decoder.outline_path(b"A", 0.0, 0.0).unwrap().contains('Q'));
        let path = decoder.outline_path(b"B", 0.0, 0.0).unwrap();
        assert!(path.contains("M 0.1 0.2"), "{path}");
    }

    #[test]
    fn outlines_a_glyph_by_post_table_name_when_the_font_has_no_cmap() {
        // Real-world regression (pdf.js's own TrueType_without_cmap.pdf): a
        // simple, non-symbolic TrueType font with an embedded FontFile2 that
        // has no `cmap` table at all -- legal, and unremarkable for a
        // subsetted font meant to be looked up only through the PDF's own
        // /Differences (or base) encoding -- but does carry a `post` table
        // with real glyph names. Every cmap-based lookup has nothing to
        // search in that case, and previously that meant every glyph in
        // the font failed outright and fell back to placeholder text.
        let mut decoder = test_font_decoder(font_test_data::font_without_cmap());
        decoder.glyph_names.insert(65, "TestGlyph".into());
        let path = decoder.outline_path(b"A", 0.0, 0.0).unwrap();
        assert!(path.contains("M 0 0"), "{path}");
        assert!(path.matches('L').count() >= 2, "{path}");
    }

    #[test]
    fn outlines_the_code_as_a_glyph_index_when_the_font_has_no_cmap_or_name() {
        // A symbolic TrueType font with no cmap table and no /Encoding:
        // pdf.js reads each code as the glyph index. docsvg had nothing to
        // look the code up in and fell back to text.
        let decoder = test_font_decoder(font_test_data::font_without_cmap());
        let path = decoder.outline_path(b"\x01", 0.0, 0.0).unwrap();
        assert!(path.contains("M 0 0"), "{path}");
        assert!(decoder.outline_path(b"\x07", 0.0, 0.0).is_err());
    }

    #[test]
    fn retains_pdf_character_code_cmap_fallback() {
        let mut decoder = test_font_decoder(font_test_data::font(None, false, false));
        decoder.unicode_map.insert(vec![65], "Z".into());
        assert!(
            decoder
                .outline_path(b"A", 0.0, 0.0)
                .unwrap()
                .contains("L 0.5 0")
        );
        // The synthetic cmap's sentinel explicitly maps U+FFFF to .notdef.
        decoder.unicode_map.insert(vec![65], "\u{ffff}".into());
        assert!(
            decoder
                .outline_path(b"A", 0.0, 0.0)
                .unwrap()
                .contains("L 0.5 0")
        );
    }

    #[test]
    fn prefers_raw_pdf_code_over_to_unicode_value_for_symbolic_font_glyph_selection() {
        // No /Encoding: glyph_names stays empty, matching a symbolic simple
        // font per the PDF spec's own default. ToUnicode (used for text
        // extraction, not glyph selection) claims code 66 is really "A" --
        // exactly what a subsetter that keys its embedded cmap by
        // sequential code rather than true Unicode can produce, since the
        // synthetic cmap here also happens to carry a real entry at
        // Unicode 'A' (65). Glyph selection must still follow the raw code
        // and draw the composite glyph the cmap keys at 66, not the
        // triangle it keys at 65.
        let mut decoder = test_font_decoder(font_test_data::font(None, false, false));
        decoder.unicode_map.insert(vec![66], "A".into());
        let path = decoder.outline_path(b"B", 0.0, 0.0).unwrap();
        assert!(path.contains("M 0.1 0.2"), "{path}");
        assert!(!path.contains("L 0.5 0"), "{path}");
    }

    #[test]
    fn outlines_a_symbolic_true_type_glyph_whose_code_has_no_tounicode_entry() {
        // Real-world regression (pdf.js's own issue2017r.pdf): a symbolic
        // simple TrueType font (no /Encoding) whose /ToUnicode CMap has no
        // entry for a given code used to abort outlining that glyph
        // entirely and fall back to incorrect placeholder text, even
        // though a symbolic font resolves glyphs through its own cmap by
        // raw code and never needed a Unicode value in the first place.
        let mut decoder = test_font_decoder(font_test_data::font(None, false, false));
        // unicode_map is non-empty (so decode() actually consults it) but
        // has no entry for code 65 ('A') -- the gap this test exercises.
        decoder.unicode_map.insert(vec![66], "B".into());
        let path = decoder.outline_path(b"A", 0.0, 0.0).unwrap();
        assert!(path.contains("L 0.5 0"), "{path}");
    }

    #[test]
    fn malformed_font_and_missing_glyph_return_errors() {
        let decoder = test_font_decoder(font_test_data::font(None, true, false));
        assert!(decoder.outline_path(b"A", 0.0, 0.0).is_err());
        let decoder = test_font_decoder(font_test_data::font(None, false, false));
        assert!(decoder.outline_path(b"Z", 0.0, 0.0).is_err());
        let decoder = test_font_decoder(vec![0, 1, 2]);
        assert!(decoder.outline_path(b"A", 0.0, 0.0).is_err());
    }

    #[test]
    fn outlines_opentype_cff_and_retains_raw_cff_fallback() {
        let decoder =
            test_font_decoder(font_test_data::font(Some(minimal_test_cff()), false, false));
        let path = decoder.outline_path(b"A", 0.0, 0.0).unwrap();
        assert!(path.contains("M 0 0"), "{path}");
        assert!(
            path.contains("L 0.1 0") && path.contains("L 0.05 0.1") && path.ends_with('Z'),
            "{path}"
        );
        let mut decoder = test_font_decoder(minimal_test_cff());
        decoder.glyph_names.insert(65, "A".into());
        assert!(
            decoder
                .outline_path(b"A", 0.0, 0.0)
                .unwrap()
                .contains("M 0 0")
        );
    }

    #[test]
    fn normalizes_known_wingdings_bullet_without_emoji_metrics() {
        assert_eq!(
            stable_pdf_symbol_fallback("Wingdings Regular", "\u{26ab}"),
            Some("\u{25cf}")
        );
        assert_eq!(stable_pdf_symbol_fallback("Arial", "\u{26ab}"), None);
        assert_eq!(stable_pdf_symbol_fallback("Wingdings", "A"), None);
        assert_eq!(
            stable_pdf_symbol_fallback("Wingdings", "\u{27a2}"),
            Some("\u{27a2}")
        );
    }

    #[test]
    fn embedded_font_outlining_requires_explicit_fidelity_mode() {
        assert!(should_outline_pdf_text(true, false, false));
        assert!(!should_outline_pdf_text(false, true, false));
        assert!(should_outline_pdf_text(false, true, true));
        assert!(!should_outline_pdf_text(false, false, true));
    }

    #[test]
    fn supplies_script_appropriate_pdf_font_fallbacks() {
        assert_eq!(
            pdf_font_stack("Meiryo Bold"),
            "'Meiryo Bold', 'Hiragino Sans W6', 'Hiragino Sans', 'Yu Gothic', YuGothic, sans-serif"
        );
        assert_eq!(
            pdf_font_stack("MeiryoUI"),
            "'MeiryoUI', 'Hiragino Sans W3', 'Hiragino Sans', 'Yu Gothic', YuGothic, sans-serif"
        );
        assert_eq!(
            pdf_font_stack("MS Mincho"),
            "'MS Mincho', 'Hiragino Mincho ProN', 'Yu Mincho', serif"
        );
        assert_eq!(pdf_font_stack("Custom Font"), "Custom Font");
        assert_eq!(
            pdf_font_stack("Wingdings Regular"),
            "'Wingdings Regular', 'Wingdings'"
        );
        assert_eq!(
            pdf_font_stack("Garamond Bold Italic"),
            "'Garamond Bold Italic', 'Garamond'"
        );
        assert_eq!(pdf_font_stack("Bold"), "Bold");
    }

    #[test]
    fn gives_the_standard_fonts_a_generic_family() {
        assert_eq!(
            pdf_font_stack("Helvetica Bold"),
            "'Helvetica Bold', Helvetica, Arial, 'Liberation Sans', sans-serif"
        );
        assert_eq!(
            pdf_font_stack("Times Roman"),
            "'Times Roman', 'Times New Roman', Times, 'Liberation Serif', serif"
        );
        assert_eq!(
            pdf_font_stack("Courier"),
            "'Courier', 'Courier New', 'Liberation Mono', monospace"
        );
    }

    #[test]
    fn detects_only_page_local_geo_measurements_on_viewports() {
        let mut doc = Document::with_version("1.7");
        let rect = dictionary! { "Measure" => dictionary! { "Subtype" => "RL" } };
        let direct = dictionary! { "Measure" => dictionary! { "Subtype" => "GEO" } };
        let parent = doc.add_object(dictionary! { "VP" => vec![direct.clone().into()] });
        let plain = doc.add_object(dictionary! {
            "Parent" => parent, "Measure" => dictionary! { "Subtype" => "GEO" }
        });
        let ordinary = doc.add_object(dictionary! {
            "VP" => vec![rect.clone().into(), dictionary! { "Subtype" => "GEO" }.into()]
        });
        assert!(!has_geospatial_viewport(&doc, plain));
        assert!(!has_geospatial_viewport(&doc, ordinary));
        assert!(has_geospatial_viewport(&doc, parent));

        let subtype = doc.add_object(Object::Name(b"GEO".to_vec()));
        let measurement = doc.add_object(dictionary! { "Subtype" => subtype });
        let viewport = doc.add_object(dictionary! { "Measure" => measurement });
        let array = doc.add_object(Object::Array(vec![rect.into(), viewport.into()]));
        let page = doc.add_object(dictionary! { "VP" => array });
        assert!(has_geospatial_viewport(&doc, page));
    }

    #[test]
    fn user_unit_is_page_local_and_replaces_invalid_values() {
        let mut document = Document::with_version("1.7");
        let parent_id = document.add_object(dictionary! { "UserUnit" => 2 });
        let page_id = document.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => Object::Reference(parent_id),
        });
        assert_eq!(page_user_unit(&document, page_id).unwrap(), (1.0, None));
        document
            .get_object_mut(page_id)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("UserUnit", 0);
        let (unit, warning) = page_user_unit(&document, page_id).unwrap();
        assert_eq!(unit, 1.0);
        assert!(warning.is_some_and(|warning| warning.contains("UserUnit 0")));
    }

    use lopdf::dictionary;

    #[test]
    fn expands_pdf_short_curve_operators_to_svg_cubics() {
        let mut path = PathBuilder::default();
        path.command("M", &[1.0, 2.0]);
        let [x2, y2, x3, y3] = [3.0, 4.0, 5.0, 6.0];
        let (current_x, current_y) = path.current_point.unwrap();
        path.command("C", &[current_x, current_y, x2, y2, x3, y3]);
        path.command("C", &[7.0, 8.0, 9.0, 10.0, 9.0, 10.0]);
        assert_eq!(path.data, "M 1 2 C 1 2 3 4 5 6 C 7 8 9 10 9 10");
    }

    #[test]
    fn interpolates_multi_output_sampled_pdf_function() {
        let mut document = Document::with_version("1.7");
        let function_id = document.add_object(Stream::new(
            lopdf::dictionary! {
                "FunctionType" => 0,
                "Domain" => vec![0.into(), 1.into()],
                "Range" => vec![0.into(), 1.into(), 0.into(), 1.into()],
                "Size" => vec![2.into()],
                "BitsPerSample" => 8,
            },
            vec![0, 255, 255, 0],
        ));
        let result =
            evaluate_pdf_function(&document, &Object::Reference(function_id), 0.25, 0).unwrap();
        assert!((result[0] - 0.25).abs() < 1e-12);
        assert!((result[1] - 0.75).abs() < 1e-12);
    }

    #[test]
    fn interpolates_multi_input_sampled_pdf_function() {
        let mut document = Document::with_version("1.7");
        let function_id = document.add_object(Stream::new(
            lopdf::dictionary! {
                "FunctionType" => 0,
                "Domain" => vec![0.into(), 1.into(), 0.into(), 1.into()],
                "Range" => vec![0.into(), 1.into()],
                "Size" => vec![2.into(), 2.into()],
                "BitsPerSample" => 8,
            },
            vec![0, 64, 128, 255],
        ));
        let result = evaluate_pdf_function_inputs(
            &document,
            &Object::Reference(function_id),
            &[0.5, 0.5],
            0,
        )
        .unwrap();
        assert!((result[0] - 111.75 / 255.0).abs() < 1e-12);
    }

    #[test]
    fn outlines_raw_cff_type2_glyph() {
        let decoder = FontDecoder {
            family: "Test CFF".into(),
            bold: false,
            italic: false,
            requires_outline: true,
            font_data: None,
            glyph_names: HashMap::from([(65, "A".into())]),
            unicode_map: HashMap::from([(vec![65], "A".into())]),
            code_lengths: vec![1],
            fallback_kind: FontFallback::OneByte,
            widths: HashMap::from([(65, 500.0)]),
            default_width: 500.0,
            type3: None,
            vertical: None,
            type1: Type1Cache::default(),
            identity_cid: false,
            cid_to_gid_map: None,
            cid_cmap: None,
            japan1_labels: None,
            predefined_cmap: None,
            collection: None,
            embedded_text: Default::default(),
            word_space_cid: None,
            generic_family: None,
            unknown_glyph_numbers: false,
        };
        let path = decoder
            .outline_cff(&minimal_test_cff(), b"A", 0.0, 0.0)
            .unwrap();
        assert!(path.contains("M 0 0"));
        assert!(path.matches('L').count() >= 3);
    }

    #[test]
    fn outlines_a_cff_glyph_whose_code_has_no_tounicode_entry() {
        // Real-world regression: math/symbol CFF fonts (pdf.js's
        // font_ascent_descent.pdf, cid_cff.pdf) commonly carry codes with a
        // real, drawable glyph but no sensible Unicode equivalent, so their
        // ToUnicode CMap simply omits them. A code missing from ToUnicode
        // only means text extraction can't recover its Unicode value -- it
        // says nothing about whether the glyph exists, and the font's own
        // /Differences encoding (`glyph_names`) still resolves it directly.
        let decoder = FontDecoder {
            family: "Test CFF Gap".into(),
            bold: false,
            italic: false,
            requires_outline: true,
            font_data: None,
            glyph_names: HashMap::from([(65, "A".into())]),
            // Unicode_map is non-empty (so decode() actually consults it)
            // but has no entry for code 65 -- the gap this test exercises.
            unicode_map: HashMap::from([(vec![66], "B".into())]),
            code_lengths: vec![1],
            fallback_kind: FontFallback::OneByte,
            widths: HashMap::from([(65, 500.0)]),
            default_width: 500.0,
            type3: None,
            vertical: None,
            type1: Type1Cache::default(),
            identity_cid: false,
            cid_to_gid_map: None,
            cid_cmap: None,
            japan1_labels: None,
            predefined_cmap: None,
            collection: None,
            embedded_text: Default::default(),
            word_space_cid: None,
            generic_family: None,
            unknown_glyph_numbers: false,
        };
        let path = decoder
            .outline_cff(&minimal_test_cff(), b"A", 0.0, 0.0)
            .unwrap();
        assert!(path.contains("M 0 0"));
        assert!(path.matches('L').count() >= 3);
    }

    #[test]
    fn outlines_a_cid_keyed_cff_glyph_under_identity_h() {
        // Real-world regression (pdf.js's own bug1937438_mml_from_latex.pdf,
        // cid_cff.pdf, and four other corpus files): a Type0 font backed by
        // a bare CIDFontType0C (CID-keyed CFF) program under /Encoding
        // /Identity-H, where each character code is two bytes. outline_cff
        // iterated `bytes` one byte at a time regardless, so every high
        // byte of a two-byte CID (0x00 for any CID under 256) showed up as
        // its own spurious one-byte "code 0" lookup that always failed --
        // and a CID-keyed CFF's charset maps GID to CID, not to a name, so
        // even the real low byte could never resolve through the
        // name-/Unicode-based lookup meant for simple fonts.
        let decoder = FontDecoder {
            family: "Test CID CFF".into(),
            bold: false,
            italic: false,
            requires_outline: true,
            font_data: None,
            glyph_names: HashMap::new(),
            unicode_map: HashMap::new(),
            code_lengths: vec![2],
            fallback_kind: FontFallback::Utf16Be,
            widths: HashMap::from([(1, 500.0)]),
            default_width: 500.0,
            type3: None,
            vertical: None,
            type1: Type1Cache::default(),
            identity_cid: true,
            cid_to_gid_map: None,
            cid_cmap: None,
            japan1_labels: None,
            predefined_cmap: None,
            collection: None,
            embedded_text: Default::default(),
            word_space_cid: None,
            generic_family: None,
            unknown_glyph_numbers: false,
        };
        let path = decoder
            .outline_cff(&minimal_test_cid_cff(), &[0x00, 0x01], 0.0, 0.0)
            .unwrap();
        assert!(path.contains("M 0 0"), "{path}");
        assert!(path.matches('L').count() >= 2, "{path}");
    }

    #[test]
    fn outlines_a_cff_glyph_composed_via_the_deprecated_seac_mechanism() {
        // Real-world regression (pdf.js's own endchar.pdf): a Type 1/2
        // charstring can compose an accented glyph from two other glyphs of
        // the same font -- named by StandardEncoding code, not by this
        // font's own charset SID or the PDF's /Differences encoding --
        // instead of drawing its own outline: `adx ady bchar achar
        // endchar`, the deprecated "seac" form (Adobe TN#5177 Appendix C).
        // `execute_type2_charstring` already parses this into its own
        // `seac` field, but outline_cff ignored it and just used the
        // (necessarily empty, since a pure-seac glyph has no moveto/lineto
        // operators of its own) outline that charstring alone produced --
        // an accented Latin letter built this way had no outline at all.
        // `endchar.pdf` -- named for this exact charstring operator -- is a
        // single É in a font built this way; the whole page rendered blank.
        let decoder = FontDecoder {
            family: "Test Seac CFF".into(),
            bold: false,
            italic: false,
            requires_outline: true,
            font_data: None,
            glyph_names: HashMap::from([(69, "Eacute".into())]),
            unicode_map: HashMap::from([(vec![69], "Eacute".into())]),
            code_lengths: vec![1],
            fallback_kind: FontFallback::OneByte,
            widths: HashMap::from([(69, 500.0)]),
            default_width: 500.0,
            type3: None,
            vertical: None,
            type1: Type1Cache::default(),
            identity_cid: false,
            cid_to_gid_map: None,
            cid_cmap: None,
            japan1_labels: None,
            predefined_cmap: None,
            collection: None,
            embedded_text: Default::default(),
            word_space_cid: None,
            generic_family: None,
            unknown_glyph_numbers: false,
        };
        let path = decoder
            .outline_cff(&minimal_test_seac_cff(), b"E", 0.0, 0.0)
            .unwrap();
        // The base "E" (GID1's own rmoveto 0,0, unaffected by composition).
        assert!(path.contains("M 0 0"), "{path}");
        // The accent "acute" (GID2's own rmoveto 50,50), placed at the
        // charstring's own (adx, ady) = (100, 100) and then scaled by the
        // font's default 0.001 FontMatrix: (50+100, 50+100) * 0.001.
        assert!(path.contains("M 0.15 0.15"), "{path}");
    }

    #[test]
    fn repairs_allowed_damaged_group3_2d_row() {
        let spec = InlineImageSpec {
            width: 8,
            height: 4,
            bits: 1,
            color_space: "/G".into(),
            filter: Some("/CCF".into()),
            k: 2,
            columns: 8,
            rows: 4,
            end_of_block: true,
            end_of_line: true,
            byte_aligned: false,
            black_is_one: false,
            damaged_rows_before_error: 1,
            interpolate: false,
            image_mask: false,
            filters: vec!["CCITTFaxDecode".into()],
            dictionary: Dictionary::new(),
        };
        let encoded = [
            0x00, 0x1d, 0xb0, 0x01, 0x60, 0x02, 0x00, 0x00, 0x00, 0xe6, 0x00, 0x20, 0x02, 0x00,
            0x20, 0x02, 0x00, 0x20, 0x02,
        ];
        let decoded = spec.decode_ccitt(&encoded).unwrap();
        assert_eq!(&decoded[0..8], &[255, 255, 255, 255, 0, 0, 0, 0]);
        assert_eq!(&decoded[8..16], &[255, 255, 255, 255, 0, 0, 0, 0]);
        assert!(decoded[16..32].iter().all(|pixel| *pixel == 255));
    }

    #[test]
    fn decodes_external_ccitt_stream_parameters() {
        let encoded = vec![
            0x00, 0x1d, 0xb0, 0x01, 0x60, 0x02, 0x00, 0x00, 0x00, 0xe6, 0x00, 0x20, 0x02, 0x00,
            0x20, 0x02, 0x00, 0x20, 0x02,
        ];
        let stream = Stream::new(
            lopdf::dictionary! {
                "Width" => 8,
                "Height" => 4,
                "Filter" => "CCITTFaxDecode",
                "DecodeParms" => lopdf::dictionary! {
                    "K" => 2,
                    "Columns" => 8,
                    "Rows" => 4,
                    "EndOfBlock" => true,
                    "EndOfLine" => true,
                    "DamagedRowsBeforeError" => 1,
                },
            },
            encoded,
        );
        let spec = ccitt_spec_from_stream(&stream, 8, 4);
        let decoded = spec.decode_ccitt(&stream.content).unwrap();
        assert_eq!(&decoded[0..8], &[255, 255, 255, 255, 0, 0, 0, 0]);
        assert_eq!(decoded.len(), 32);
    }

    fn minimal_test_cff() -> Vec<u8> {
        vec![
            1, 0, 4, 4, // Header
            0, 1, 1, 1, 5, b'T', b'e', b's', b't', // Name INDEX
            0, 1, 1, 1, 7, 188, 16, 185, 15, 167, 17, // Top DICT INDEX
            0, 0, // String INDEX
            0, 0, // Global Subr INDEX
            0, 2, 1, 1, 2, 13, // CharStrings INDEX
            14, // .notdef
            139, 139, 21, // 0 0 rmoveto
            239, 139, 89, 239, 89, 39, 5,  // triangle rlineto
            14, // endchar
            0, 0, 34, // custom charset: GID 1 = SID 34 (A)
            0, 1, 65, // custom encoding: code 65 = GID 1
        ]
    }

    /// A minimal CID-keyed CFF font (ROS present, one FDArray entry with an
    /// empty Private DICT, FDSelect format 0), the same triangular glyph as
    /// `minimal_test_cff` but reached through the CID -> GID map a
    /// CIDFontType0C program carries instead of a name-keyed charset. GID 1
    /// is CID 1.
    fn minimal_test_cid_cff() -> Vec<u8> {
        vec![
            1, 0, 4, 4, // Header
            0, 1, 1, 1, 5, b'T', b'e', b's', b't', // Name INDEX
            // Top DICT INDEX: count=1, offSize=1, offsets=[1,24], data (23 bytes)
            0, 1, 1, 1, 24, 139, 139, 139, 12, 30, // ROS 0 0 0
            28, 0, 63, 15, // charset @63
            28, 0, 45, 17, // CharStrings @45
            28, 0, 66, 12, 36, // FDArray @66
            28, 0, 71, 12, 37, // FDSelect @71
            0, 0, // String INDEX (empty)
            0, 0, // Global Subr INDEX (empty)
            // CharStrings INDEX @45: count=2, offSize=1, offsets=[1,2,13], data (12 bytes)
            0, 2, 1, 1, 2, 13, 14, // GID0 .notdef: endchar
            139, 139, 21, 239, 139, 89, 239, 89, 39, 5, 14, // GID1: triangle
            // charset @63: format 0, CID for GID1 = 1
            0, 0, 1,
            // FDArray @66: count=1, offSize=1, offsets=[1,1] (empty FD Private dict)
            0, 1, 1, 1, 1, // FDSelect @71: format 0, FD index 0 for both GIDs
            0, 0, 0,
        ]
    }

    /// A minimal name-keyed CFF font with three named glyphs -- "E" (a
    /// triangle, GID1), "acute" (a single moveto at (50, 50), GID2), and
    /// "Eacute" (GID3), whose own charstring is nothing but `adx ady bchar
    /// achar endchar` (the deprecated Type 1/2 "seac" composition: PDF32000
    /// via Adobe TN#5177 Appendix C), placing "acute" at (100, 100) onto
    /// "E". `bchar`/`achar` are StandardEncoding codes 69 ('E') and 194
    /// ('acute'), not GIDs or this font's own charset SIDs.
    fn minimal_test_seac_cff() -> Vec<u8> {
        vec![
            1, 0, 4, 4, // Header
            0, 1, 1, 1, 5, b'T', b'e', b's', b't', // Name INDEX
            // Top DICT INDEX: count=1, offSize=1, offsets=[1,5], data (4 bytes)
            0, 1, 1, 1, 5, 212, 15, 182, 17, // charset @73, CharStrings @43
            // String INDEX @22: count=3, offSize=1, offsets=[1,2,7,13]
            0, 3, 1, 1, 2, 7, 13, b'E', b'a', b'c', b'u', b't', b'e', b'E', b'a', b'c', b'u', b't',
            b'e', // "E", "acute", "Eacute"
            0, 0, // Global Subr INDEX (empty)
            // CharStrings INDEX @43: count=4, offSize=1, offsets=[1,2,13,17,23]
            0, 4, 1, 1, 2, 13, 17, 23, 14, // GID0 .notdef: endchar
            139, 139, 21, 239, 139, 89, 239, 89, 39, 5, 14, // GID1 "E": triangle
            189, 189, 21, 14, // GID2 "acute": 50 50 rmoveto, endchar
            239, 239, 208, 247, 86, 14, // GID3 "Eacute": 100 100 69 194 endchar (seac)
            // charset @73: format 0, SID 391 ("E"), 392 ("acute"), 393 ("Eacute")
            0, 1, 135, 1, 136, 1, 137,
        ]
    }
}
