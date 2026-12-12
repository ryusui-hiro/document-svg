use std::collections::HashMap;
use std::fs;

use document_svg::{
    ConversionReport as CoreConversionReport, ConvertOptions as CoreConvertOptions,
    PageReport as CorePageReport, RasterFidelity, ReverseOptions as CoreReverseOptions,
    ReverseReport as CoreReverseReport, SourceFormat,
};
use napi::bindgen_prelude::{AsyncTask, Result, Task};
use napi::{Env, Error, Status};
use napi_derive::napi;

pub mod direct;

fn source_format_name(source_format: SourceFormat) -> String {
    match source_format {
        SourceFormat::ProjectXml => "projectxml".into(),
        SourceFormat::Properties => "properties".into(),
        SourceFormat::KicadPcb => "kicad_pcb".into(),
        SourceFormat::KicadSchLegacy => "kicad_sch_legacy".into(),
        SourceFormat::KicadSch => "kicad_sch".into(),
        SourceFormat::LtspiceAsc => "ltspice_asc".into(),
        SourceFormat::EagleSch => "eagle_sch".into(),
        SourceFormat::Ifc => "ifc".into(),
        SourceFormat::EsriAsciiGrid => "esri_ascii_grid".into(),
        SourceFormat::Iso19115 => "iso19115".into(),
        SourceFormat::DicomSr => "dicom-sr".into(),
        other => other.to_string().to_ascii_lowercase(),
    }
}

#[napi(object)]
pub struct ConvertOptions {
    pub max_input_bytes: Option<f64>,
    pub max_zip_entry_bytes: Option<f64>,
    pub max_pages: Option<f64>,
    pub max_xml_events: Option<f64>,
    pub include_metadata: Option<bool>,
    pub precision: Option<f64>,
    pub jobs: Option<f64>,
    pub outline_embedded_pdf_text: Option<bool>,
    pub embed_drawio_source: Option<bool>,
    /// Gray levels a traced raster image keeps, black included (1-16, default 8).
    pub raster_tones: Option<f64>,
    /// How closely a traced raster image follows its source: "standard"
    /// (default) or "high", which is closer in a file about two thirds larger.
    #[napi(ts_type = "'standard' | 'high'")]
    pub raster_fidelity: Option<String>,
    /// Write each page gzip-compressed as page-NNNN.svgz (default false).
    pub svgz: Option<bool>,
    pub stencil_paths: Option<Vec<String>>,
}

#[napi(object)]
pub struct ReverseOptions {
    pub max_input_bytes: Option<f64>,
    pub max_pages: Option<f64>,
    /// Rebuild PPTX, DOCX, XLSX or draw.io output as editable shapes, text,
    /// paragraphs and cells instead of one picture per page (default false).
    /// What could not be rebuilt stays a picture and is listed in the report.
    pub editable: Option<bool>,
}

#[napi(object)]
pub struct TransformOptions {
    pub minify: Option<bool>,
    pub monochrome: Option<String>,
    pub responsive: Option<bool>,
    pub precision: Option<f64>,
    pub remove_metadata: Option<bool>,
    pub clean_paths: Option<bool>,
    pub strip_empty_groups: Option<bool>,
    /// Move repeated presentation attributes into one `<style>` rule each.
    pub style_classes: Option<bool>,
}

/// Options for an in-memory SVG preview.
///
/// Conversion limits match `ConvertOptions`. The two preview limits bound how
/// much generated SVG is retained in the Node.js process at once.
#[napi(object)]
pub struct PreviewOptions {
    pub max_input_bytes: Option<f64>,
    pub max_zip_entry_bytes: Option<f64>,
    pub max_pages: Option<f64>,
    pub max_xml_events: Option<f64>,
    pub include_metadata: Option<bool>,
    pub precision: Option<f64>,
    pub jobs: Option<f64>,
    pub outline_embedded_pdf_text: Option<bool>,
    pub embed_drawio_source: Option<bool>,
    /// Gray levels a traced raster image keeps, black included (1-16, default 8).
    pub raster_tones: Option<f64>,
    /// How closely a traced raster image follows its source: "standard"
    /// (default) or "high", which is closer in a file about two thirds larger.
    #[napi(ts_type = "'standard' | 'high'")]
    pub raster_fidelity: Option<String>,
    pub stencil_paths: Option<Vec<String>>,
    /// Maximum UTF-8 byte length of one returned SVG. Default: 64 MiB.
    pub max_svg_bytes: Option<f64>,
    /// Maximum UTF-8 byte length of all returned SVG pages. Default: 256 MiB.
    pub max_total_svg_bytes: Option<f64>,
    /// Return each page's text geometry as `textSpans`, read back from the
    /// SVG text with estimated widths (default false).
    pub text_spans: Option<bool>,
    /// Maximum text spans kept per page. Default: 5,000.
    pub max_page_text_spans: Option<f64>,
    /// Maximum text spans kept for the document. Default: 50,000.
    pub max_total_text_spans: Option<f64>,
    /// Maximum UTF-8 bytes of span text kept for the document. Default: 8 MiB.
    pub max_total_text_bytes: Option<f64>,
}

#[napi(object, object_from_js = false)]
pub struct PageReport {
    pub number: f64,
    pub svg: String,
    pub width_points: f64,
    pub height_points: f64,
    pub node_count: f64,
    pub warning_count: f64,
    pub warnings: Vec<String>,
    pub estimated_ir_bytes: f64,
}

#[napi(object, object_from_js = false)]
pub struct ConversionReport {
    pub converter: String,
    pub version: String,
    pub source: String,
    pub source_format: String,
    pub output_directory: String,
    pub elapsed_ms: f64,
    pub input_bytes: f64,
    pub page_count: f64,
    pub largest_page_ir_bytes: f64,
    pub pages: Vec<PageReport>,
    pub warnings: Vec<String>,
}

#[napi(object, object_from_js = false)]
pub struct ReverseReport {
    pub converter: String,
    pub version: String,
    pub source: String,
    pub output: String,
    pub output_format: String,
    pub page_count: f64,
    pub input_bytes: f64,
    pub warnings: Vec<String>,
    /// Present when `editable` was set: what was rebuilt and what stayed a picture.
    pub editable: Option<EditableSummary>,
}

/// What editable reconstruction rebuilt, and what stayed a picture.
#[napi(object, object_from_js = false)]
pub struct EditableSummary {
    pub pages_rebuilt: f64,
    pub pages_kept_as_pictures: f64,
    pub shapes: f64,
    pub connectors: f64,
    pub text_boxes: f64,
    pub paragraphs: f64,
    pub cells: f64,
    /// Native tables rebuilt from rectangles that tile a grid.
    pub tables: f64,
    pub images: f64,
    pub groups: f64,
    pub element_pictures: f64,
    /// Pages whose vector art stayed one picture behind their editable text.
    pub background_pictures: f64,
    /// Pages, numbered from 1, on which something stayed a picture.
    pub pages_with_pictures: Vec<f64>,
    pub picture_reasons: HashMap<String, f64>,
    pub approximations: HashMap<String, f64>,
}

impl From<document_svg::EditableSummary> for EditableSummary {
    fn from(summary: document_svg::EditableSummary) -> Self {
        let counts = |map: std::collections::BTreeMap<String, usize>| {
            map.into_iter()
                .map(|(key, count)| (key, count as f64))
                .collect()
        };
        Self {
            pages_rebuilt: summary.pages_rebuilt as f64,
            pages_kept_as_pictures: summary.pages_kept_as_pictures as f64,
            shapes: summary.shapes as f64,
            connectors: summary.connectors as f64,
            text_boxes: summary.text_boxes as f64,
            paragraphs: summary.paragraphs as f64,
            cells: summary.cells as f64,
            tables: summary.tables as f64,
            images: summary.images as f64,
            groups: summary.groups as f64,
            element_pictures: summary.element_pictures as f64,
            background_pictures: summary.background_pictures as f64,
            pages_with_pictures: summary
                .pages_with_pictures
                .iter()
                .map(|page| *page as f64)
                .collect(),
            picture_reasons: counts(summary.picture_reasons),
            approximations: counts(summary.approximations),
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct PreviewPage {
    pub number: f64,
    /// Complete UTF-8 SVG markup, ready to put in a Blob for display.
    pub svg: String,
    pub width_points: f64,
    pub height_points: f64,
    pub node_count: f64,
    pub warning_count: f64,
    pub warnings: Vec<String>,
    pub estimated_ir_bytes: f64,
    /// Present when `textSpans` was set: text boxes read back from the SVG,
    /// with estimated widths.
    pub text_spans: Option<Vec<direct::TextSpan>>,
    /// Present when `textSpans` was set: a limit cut this page's spans short.
    pub text_spans_truncated: Option<bool>,
}

#[napi(object, object_from_js = false)]
pub struct PreviewReport {
    pub converter: String,
    pub version: String,
    pub source: String,
    pub source_format: String,
    pub elapsed_ms: f64,
    pub input_bytes: f64,
    pub page_count: f64,
    pub largest_page_ir_bytes: f64,
    pub pages: Vec<PreviewPage>,
    pub warnings: Vec<String>,
    /// True when the document or any page has a conversion warning.
    pub needs_review: bool,
    /// Present when `textSpans` was set: a text-span limit left some text out.
    pub partial: Option<bool>,
    /// Present when `textSpans` was set: how the spans were made.
    pub provenance: Option<direct::Provenance>,
}

pub struct CorePreviewReport {
    report: CoreConversionReport,
    svg_pages: Vec<String>,
    /// Per page, when text spans were asked for: the spans and whether a
    /// limit cut them short.
    text_spans: Option<Vec<(Vec<document_svg::TextSpan>, bool)>>,
}

struct PreviewConfig {
    convert: CoreConvertOptions,
    max_svg_bytes: u64,
    max_total_svg_bytes: u64,
    text_spans: Option<document_svg::ByteConvertLimits>,
}

const DEFAULT_MAX_SVG_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_MAX_TOTAL_SVG_BYTES: u64 = 256 * 1024 * 1024;

pub struct ConvertTask {
    input_path: String,
    output_directory: String,
    options: CoreConvertOptions,
}

pub struct PreviewTask {
    input_path: String,
    config: PreviewConfig,
}

pub struct ReverseTask {
    input_path: String,
    output_path: String,
    options: CoreReverseOptions,
}

#[napi]
impl Task for ConvertTask {
    type Output = CoreConversionReport;
    type JsValue = ConversionReport;

    fn compute(&mut self) -> Result<Self::Output> {
        document_svg::convert_path(&self.input_path, &self.output_directory, &self.options)
            .map_err(|error| Error::new(Status::GenericFailure, error.to_string()))
    }

    fn resolve(&mut self, _env: Env, report: Self::Output) -> Result<Self::JsValue> {
        Ok(report.into())
    }
}

#[napi]
impl Task for PreviewTask {
    type Output = CorePreviewReport;
    type JsValue = PreviewReport;

    fn compute(&mut self) -> Result<Self::Output> {
        let temporary = tempfile::Builder::new()
            .prefix("document-svg-preview-")
            .tempdir()
            .map_err(io_error)?;
        let report =
            document_svg::convert_path(&self.input_path, temporary.path(), &self.config.convert)
                .map_err(document_error)?;

        let mut total_svg_bytes = 0_u64;
        let mut svg_pages = Vec::with_capacity(report.pages.len());
        for page in &report.pages {
            let path = temporary.path().join(&page.svg);
            let byte_length = fs::metadata(&path).map_err(io_error)?.len();
            if byte_length > self.config.max_svg_bytes {
                return Err(Error::new(
                    Status::GenericFailure,
                    format!(
                        "preview page {} is {byte_length} bytes; maximum is {} bytes",
                        page.number, self.config.max_svg_bytes
                    ),
                ));
            }
            total_svg_bytes = total_svg_bytes.checked_add(byte_length).ok_or_else(|| {
                Error::new(Status::GenericFailure, "preview SVG byte count overflow")
            })?;
            if total_svg_bytes > self.config.max_total_svg_bytes {
                return Err(Error::new(
                    Status::GenericFailure,
                    format!(
                        "preview SVG output is {total_svg_bytes} bytes; maximum is {} bytes",
                        self.config.max_total_svg_bytes
                    ),
                ));
            }
            svg_pages.push(fs::read_to_string(path).map_err(io_error)?);
        }

        let text_spans = self.config.text_spans.map(|limits| {
            let mut spans_left = limits.max_total_text_spans;
            let mut bytes_left = limits.max_total_text_bytes;
            svg_pages
                .iter()
                .map(|svg| {
                    let (spans, truncated) = document_svg::review::svg_text_spans(
                        svg,
                        spans_left.min(limits.max_page_text_spans),
                        bytes_left,
                    );
                    spans_left = spans_left.saturating_sub(spans.len());
                    bytes_left = bytes_left
                        .saturating_sub(spans.iter().map(|span| span.text.len()).sum::<usize>());
                    (spans, truncated)
                })
                .collect()
        });

        Ok(CorePreviewReport {
            report,
            svg_pages,
            text_spans,
        })
    }

    fn resolve(&mut self, _env: Env, preview: Self::Output) -> Result<Self::JsValue> {
        Ok(preview.into())
    }
}

#[napi]
impl Task for ReverseTask {
    type Output = CoreReverseReport;
    type JsValue = ReverseReport;

    fn compute(&mut self) -> Result<Self::Output> {
        document_svg::svg_to_document(&self.input_path, &self.output_path, &self.options)
            .map_err(document_error)
    }

    fn resolve(&mut self, _env: Env, report: Self::Output) -> Result<Self::JsValue> {
        Ok(report.into())
    }
}

#[napi]
pub fn convert(
    input_path: String,
    output_directory: String,
    options: Option<ConvertOptions>,
) -> Result<AsyncTask<ConvertTask>> {
    let options = options.map_or_else(
        || Ok(CoreConvertOptions::default()),
        CoreConvertOptions::try_from,
    )?;
    Ok(AsyncTask::new(ConvertTask {
        input_path,
        output_directory,
        options,
    }))
}

/// Package one SVG or a directory of SVG pages as PPTX, DOCX, XLSX, draw.io, or CAD (DXF, G-code, Gerber, HP-GL).
///
/// SVG pages remain vector images/geometry; Office semantic structure is not reconstructed.
#[napi]
pub fn reverse(
    input_path: String,
    output_path: String,
    options: Option<ReverseOptions>,
) -> Result<AsyncTask<ReverseTask>> {
    let options = options.map_or_else(
        || Ok(CoreReverseOptions::default()),
        CoreReverseOptions::try_from,
    )?;
    Ok(AsyncTask::new(ReverseTask {
        input_path,
        output_path,
        options,
    }))
}

/// Convert a PDF/PPTX/XLSX/DOCX/drawio file and return complete SVG markup for UI
/// preview without leaving output files behind.
///
/// This runs on a libuv worker. It is intended for Node.js, Electron main
/// processes, and server-side TypeScript; it is not a browser-WASM API.
#[napi]
pub fn preview(
    input_path: String,
    options: Option<PreviewOptions>,
) -> Result<AsyncTask<PreviewTask>> {
    let config = options.map_or_else(
        || {
            Ok(PreviewConfig {
                convert: CoreConvertOptions::default(),
                max_svg_bytes: DEFAULT_MAX_SVG_BYTES,
                max_total_svg_bytes: DEFAULT_MAX_TOTAL_SVG_BYTES,
                text_spans: None,
            })
        },
        PreviewConfig::try_from,
    )?;
    Ok(AsyncTask::new(PreviewTask { input_path, config }))
}

/// Transform and optimize an SVG string (minify, monochrome, responsive scaling, precision rounding, and metadata stripping).
#[napi]
pub fn transform(svg: String, options: Option<TransformOptions>) -> Result<String> {
    let opts = options.unwrap_or(TransformOptions {
        minify: None,
        monochrome: None,
        responsive: None,
        precision: None,
        remove_metadata: None,
        clean_paths: None,
        strip_empty_groups: None,
        style_classes: None,
    });
    let core_options = document_svg::TransformOptions {
        minify: opts.minify.unwrap_or(false),
        monochrome: opts.monochrome,
        responsive: opts.responsive.unwrap_or(false),
        precision: opts.precision.map(|p| p as usize),
        remove_metadata: opts.remove_metadata.unwrap_or(false),
        clean_paths: opts.clean_paths.unwrap_or(false),
        strip_empty_groups: opts.strip_empty_groups.unwrap_or(false),
        style_classes: opts.style_classes.unwrap_or(false),
    };
    let res = document_svg::transform_svg(svg.as_bytes(), &core_options).map_err(document_error)?;
    String::from_utf8(res).map_err(|e| {
        Error::new(
            Status::GenericFailure,
            format!("transformed SVG is not valid UTF-8: {e}"),
        )
    })
}

impl TryFrom<ConvertOptions> for CoreConvertOptions {
    type Error = Error;

    fn try_from(value: ConvertOptions) -> Result<Self> {
        let mut options = Self::default();
        if let Some(number) = value.max_input_bytes {
            options.max_input_bytes = number_to_u64("maxInputBytes", number)?;
        }
        if let Some(number) = value.max_zip_entry_bytes {
            options.max_zip_entry_bytes = number_to_u64("maxZipEntryBytes", number)?;
        }
        if let Some(number) = value.max_pages {
            options.max_pages = number_to_usize("maxPages", number)?;
        }
        if let Some(number) = value.max_xml_events {
            options.max_xml_events = number_to_usize("maxXmlEvents", number)?;
        }
        if let Some(include_metadata) = value.include_metadata {
            options.include_metadata = include_metadata;
        }
        if let Some(number) = value.precision {
            options.precision = number_to_usize("precision", number)?;
        }
        if let Some(number) = value.jobs {
            options.jobs = number_to_usize("jobs", number)?;
        }
        if let Some(outline) = value.outline_embedded_pdf_text {
            options.outline_embedded_pdf_text = outline;
        }
        if let Some(embed) = value.embed_drawio_source {
            options.embed_drawio_source = embed;
        }
        if let Some(number) = value.raster_tones {
            options.raster_tones = number_to_usize("rasterTones", number)?.clamp(1, 16) as u8;
        }
        if let Some(name) = value.raster_fidelity {
            options.raster_fidelity = raster_fidelity(&name)?;
        }
        if let Some(svgz) = value.svgz {
            options.svgz = svgz;
        }
        if let Some(paths) = value.stencil_paths {
            options.stencil_paths = paths.into_iter().map(std::path::PathBuf::from).collect();
        }
        Ok(options)
    }
}

impl TryFrom<ReverseOptions> for CoreReverseOptions {
    type Error = Error;

    fn try_from(value: ReverseOptions) -> Result<Self> {
        let mut options = Self::default();
        if let Some(number) = value.max_input_bytes {
            options.max_input_bytes = number_to_u64("maxInputBytes", number)?;
        }
        if let Some(number) = value.max_pages {
            options.max_pages = number_to_usize("maxPages", number)?;
        }
        if let Some(editable) = value.editable {
            options.editable = editable;
        }
        Ok(options)
    }
}

impl TryFrom<PreviewOptions> for PreviewConfig {
    type Error = Error;

    fn try_from(value: PreviewOptions) -> Result<Self> {
        let mut convert = CoreConvertOptions::default();
        if let Some(number) = value.max_input_bytes {
            convert.max_input_bytes = number_to_u64("maxInputBytes", number)?;
        }
        if let Some(number) = value.max_zip_entry_bytes {
            convert.max_zip_entry_bytes = number_to_u64("maxZipEntryBytes", number)?;
        }
        if let Some(number) = value.max_pages {
            convert.max_pages = number_to_usize("maxPages", number)?;
        }
        if let Some(number) = value.max_xml_events {
            convert.max_xml_events = number_to_usize("maxXmlEvents", number)?;
        }
        if let Some(include_metadata) = value.include_metadata {
            convert.include_metadata = include_metadata;
        }
        if let Some(number) = value.precision {
            convert.precision = number_to_usize("precision", number)?;
        }
        if let Some(number) = value.jobs {
            convert.jobs = number_to_usize("jobs", number)?;
        }
        if let Some(outline) = value.outline_embedded_pdf_text {
            convert.outline_embedded_pdf_text = outline;
        }
        if let Some(embed) = value.embed_drawio_source {
            convert.embed_drawio_source = embed;
        }
        if let Some(number) = value.raster_tones {
            convert.raster_tones = number_to_usize("rasterTones", number)?.clamp(1, 16) as u8;
        }
        if let Some(name) = value.raster_fidelity {
            convert.raster_fidelity = raster_fidelity(&name)?;
        }
        if let Some(paths) = value.stencil_paths {
            convert.stencil_paths = paths.into_iter().map(std::path::PathBuf::from).collect();
        }
        let max_svg_bytes = value
            .max_svg_bytes
            .map_or(Ok(DEFAULT_MAX_SVG_BYTES), |number| {
                number_to_u64("maxSvgBytes", number)
            })?;
        let max_total_svg_bytes = value
            .max_total_svg_bytes
            .map_or(Ok(DEFAULT_MAX_TOTAL_SVG_BYTES), |number| {
                number_to_u64("maxTotalSvgBytes", number)
            })?;
        let text_spans = if value.text_spans.unwrap_or(false) {
            let mut limits = document_svg::ByteConvertLimits::default();
            if let Some(number) = value.max_page_text_spans {
                limits.max_page_text_spans = number_to_usize("maxPageTextSpans", number)?;
            }
            if let Some(number) = value.max_total_text_spans {
                limits.max_total_text_spans = number_to_usize("maxTotalTextSpans", number)?;
            }
            if let Some(number) = value.max_total_text_bytes {
                limits.max_total_text_bytes = number_to_usize("maxTotalTextBytes", number)?;
            }
            Some(limits)
        } else {
            None
        };
        Ok(Self {
            convert,
            max_svg_bytes,
            max_total_svg_bytes,
            text_spans,
        })
    }
}

fn number_to_u64(name: &str, number: f64) -> Result<u64> {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    if !number.is_finite() || number < 0.0 || number.fract() != 0.0 || number > MAX_SAFE_INTEGER {
        return Err(Error::new(
            Status::InvalidArg,
            format!("{name} must be a non-negative safe integer"),
        ));
    }
    Ok(number as u64)
}

fn raster_fidelity(name: &str) -> Result<RasterFidelity> {
    RasterFidelity::from_name(name).ok_or_else(|| {
        Error::new(
            Status::InvalidArg,
            format!(
                "rasterFidelity must be one of {}",
                RasterFidelity::NAMES.join(", ")
            ),
        )
    })
}

fn number_to_usize(name: &str, number: f64) -> Result<usize> {
    if number > usize::MAX as f64 {
        return Err(Error::new(
            Status::InvalidArg,
            format!("{name} is too large on this platform"),
        ));
    }
    number_to_u64(name, number).map(|value| value as usize)
}

fn io_error(error: std::io::Error) -> Error {
    Error::new(Status::GenericFailure, format!("I/O error: {error}"))
}

fn document_error(error: document_svg::Error) -> Error {
    Error::new(Status::GenericFailure, error.to_string())
}

impl From<CorePageReport> for PageReport {
    fn from(report: CorePageReport) -> Self {
        Self {
            number: report.number as f64,
            svg: report.svg,
            width_points: report.width_points,
            height_points: report.height_points,
            node_count: report.node_count as f64,
            warning_count: report.warning_count as f64,
            warnings: report.warnings,
            estimated_ir_bytes: report.estimated_ir_bytes as f64,
        }
    }
}

impl From<CoreConversionReport> for ConversionReport {
    fn from(report: CoreConversionReport) -> Self {
        Self {
            converter: report.converter.to_owned(),
            version: report.version.to_owned(),
            source: report.source,
            source_format: source_format_name(report.source_format),
            output_directory: report.output_directory,
            elapsed_ms: report.elapsed_ms as f64,
            input_bytes: report.input_bytes as f64,
            page_count: report.page_count as f64,
            largest_page_ir_bytes: report.largest_page_ir_bytes as f64,
            pages: report.pages.into_iter().map(Into::into).collect(),
            warnings: report.warnings,
        }
    }
}

impl From<CoreReverseReport> for ReverseReport {
    fn from(report: CoreReverseReport) -> Self {
        Self {
            converter: report.converter.to_owned(),
            version: report.version.to_owned(),
            source: report.source,
            output: report.output,
            output_format: report.output_format.to_string().to_ascii_lowercase(),
            page_count: report.page_count as f64,
            input_bytes: report.input_bytes as f64,
            warnings: report.warnings,
            editable: report.editable.map(Into::into),
        }
    }
}

impl From<CorePreviewReport> for PreviewReport {
    fn from(preview: CorePreviewReport) -> Self {
        let report = preview.report;
        let needs_review = !report.warnings.is_empty()
            || report.pages.iter().any(|page| !page.warnings.is_empty());
        let asked_for_spans = preview.text_spans.is_some();
        let mut spans = preview.text_spans.unwrap_or_default().into_iter();
        let mut partial = false;
        let pages = report
            .pages
            .into_iter()
            .zip(preview.svg_pages)
            .map(|(page, svg)| {
                let page_spans = spans.next();
                partial |= page_spans.as_ref().is_some_and(|(_, truncated)| *truncated);
                (page, svg, page_spans)
            })
            .map(|(page, svg, page_spans)| PreviewPage {
                number: page.number as f64,
                svg,
                width_points: page.width_points,
                height_points: page.height_points,
                node_count: page.node_count as f64,
                warning_count: page.warning_count as f64,
                warnings: page.warnings,
                estimated_ir_bytes: page.estimated_ir_bytes as f64,
                text_spans_truncated: page_spans.as_ref().map(|(_, truncated)| *truncated),
                text_spans: page_spans
                    .map(|(spans, _)| spans.into_iter().map(Into::into).collect()),
            })
            .collect();
        Self {
            converter: report.converter.to_owned(),
            version: report.version.to_owned(),
            source: report.source,
            source_format: source_format_name(report.source_format),
            elapsed_ms: report.elapsed_ms as f64,
            input_bytes: report.input_bytes as f64,
            page_count: report.page_count as f64,
            largest_page_ir_bytes: report.largest_page_ir_bytes as f64,
            pages,
            warnings: report.warnings,
            needs_review,
            partial: asked_for_spans.then_some(partial),
            provenance: asked_for_spans.then(|| direct::provenance(None, Some("svg-estimate"))),
        }
    }
}
