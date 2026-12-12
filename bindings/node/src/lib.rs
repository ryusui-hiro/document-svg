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
    /// Optional source diagnostics, with the same keys as conversion.json's
    /// source_report. For SXF, partial means drawing elements were left out.
    #[napi(ts_type = "Record<string, unknown> & { kind?: string; partial?: boolean }")]
    pub source_report: Option<serde_json::Value>,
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
    /// Optional source diagnostics, with the same keys as conversion.json's
    /// source_report. For SXF, partial means drawing elements were left out.
    #[napi(ts_type = "Record<string, unknown> & { kind?: string; partial?: boolean }")]
    pub source_report: Option<serde_json::Value>,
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
            source_report: report.source_report,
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
                source_report: page.source_report,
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

// ---------------------------------------------------------------------------
// Anchors and annotations (document_svg::sdk). Values are plain objects in
// the shapes of the JSON Schemas in schemas/1.0.

/// Options for `indexDocument`.
#[napi(object)]
pub struct IndexDocumentOptions {
    /// Document id to record. Default: `doc-` and the start of the source hash.
    pub document_id: Option<String>,
    /// Keep each page's SVG in `pages[i].svg` (default false), for
    /// `renderAnnotationOverlay` with `compose`.
    pub include_svg: Option<bool>,
    /// Most elements indexed per page (default 200000).
    pub max_elements_per_page: Option<f64>,
    pub convert: Option<ConvertOptions>,
}

pub struct IndexTask {
    input_path: String,
    convert: CoreConvertOptions,
    options: document_svg::sdk::IndexOptions,
}

impl Task for IndexTask {
    type Output = serde_json::Value;
    type JsValue = napi::Unknown<'static>;

    fn compute(&mut self) -> Result<Self::Output> {
        let document = document_svg::sdk::index_path(
            std::path::Path::new(&self.input_path),
            &self.convert,
            self.options.clone(),
        )
        .map_err(document_error)?;
        Ok(document_svg::sdk::json::document_value(&document))
    }

    fn resolve(&mut self, env: Env, value: Self::Output) -> Result<Self::JsValue> {
        env.to_js_value(&value)
    }
}

fn sdk_error(message: String) -> Error {
    Error::new(Status::InvalidArg, message)
}

/// Convert a file and describe it for anchoring annotations:
/// `{ manifest, pages: [{ elements, svg? }] }`. The manifest has the source
/// hash, converter version and options digest, page sizes and the matrices
/// between coordinate spaces; each element index lists stable element ids,
/// parents, paint order, roles, source ids, boxes in page points and text.
#[napi(
    ts_return_type = "Promise<{ manifest: Record<string, unknown>; pages: Array<{ elements: Record<string, unknown>; svg?: string }> }>"
)]
pub fn index_document(
    input_path: String,
    options: Option<IndexDocumentOptions>,
) -> Result<AsyncTask<IndexTask>> {
    let mut index = document_svg::sdk::IndexOptions::default();
    let mut convert = CoreConvertOptions::default();
    if let Some(options) = options {
        index.document_id = options.document_id;
        index.include_svg = options.include_svg.unwrap_or(false);
        if let Some(number) = options.max_elements_per_page {
            index.max_elements_per_page = number_to_usize("maxElementsPerPage", number)?.max(1);
        }
        if let Some(options) = options.convert {
            convert = CoreConvertOptions::try_from(options)?;
        }
    }
    Ok(AsyncTask::new(IndexTask {
        input_path,
        convert,
        options: index,
    }))
}

/// Check an annotation sidecar against schema 1.0 and, with a document from
/// `indexDocument`, that its pages, element ids, text ranges and regions
/// exist. Every bad annotation is reported.
#[napi(
    ts_return_type = "{ valid: boolean; annotations: number; errors: number; warnings: number; issues: Array<Record<string, unknown>> }"
)]
pub fn validate_annotations(
    annotations: serde_json::Value,
    document: Option<serde_json::Value>,
) -> Result<serde_json::Value> {
    document_svg::sdk::json::validate(&annotations, document.as_ref()).map_err(sdk_error)
}

/// Resolve each annotation on the document: its box in page points and its
/// elements, or why it is orphaned, ambiguous, stale or invalid.
#[napi(ts_return_type = "Array<Record<string, unknown>>")]
pub fn resolve_annotations(
    annotations: serde_json::Value,
    document: serde_json::Value,
) -> Result<serde_json::Value> {
    document_svg::sdk::json::resolve(&annotations, &document).map_err(sdk_error)
}

/// Options for `hitTest` and `mapPoint`.
#[napi(object)]
pub struct PointOptions {
    /// Space of the point: page-pt (default), normalized, svg-user, pixel or source.
    #[napi(ts_type = "'page-pt' | 'normalized' | 'svg-user' | 'pixel' | 'source'")]
    pub space: Option<String>,
    /// For pixel coordinates: the CSS size of the drawn page and the device pixel ratio.
    #[napi(ts_type = "{ width: number; height: number; devicePixelRatio?: number }")]
    pub viewport: Option<serde_json::Value>,
    /// Also report groups (hitTest).
    pub include_groups: Option<bool>,
}

/// The elements under a point of a page, topmost first.
#[napi(
    ts_return_type = "{ page: string; point: [number, number]; hits: Array<Record<string, unknown>> }"
)]
pub fn hit_test(
    document: serde_json::Value,
    page_id: String,
    x: f64,
    y: f64,
    options: Option<PointOptions>,
) -> Result<serde_json::Value> {
    let (space, viewport, groups): (Option<String>, Option<serde_json::Value>, bool) = match options
    {
        Some(options) => (
            options.space,
            options.viewport,
            options.include_groups.unwrap_or(false),
        ),
        None => (None, None, false),
    };
    document_svg::sdk::json::hit_test(
        &document,
        &page_id,
        [x, y],
        space.as_deref(),
        viewport.as_ref(),
        groups,
    )
    .map_err(sdk_error)
}

/// A point of a page taken from one coordinate space to another.
#[napi(ts_return_type = "[number, number]")]
pub fn map_point(
    document: serde_json::Value,
    page_id: String,
    x: f64,
    y: f64,
    #[napi(ts_arg_type = "'page-pt' | 'normalized' | 'svg-user' | 'pixel' | 'source'")]
    from: String,
    #[napi(ts_arg_type = "'page-pt' | 'normalized' | 'svg-user' | 'pixel' | 'source'")] to: String,
    options: Option<PointOptions>,
) -> Result<Vec<f64>> {
    let viewport = options.and_then(|options| options.viewport);
    document_svg::sdk::json::map_point(&document, &page_id, [x, y], &from, &to, viewport.as_ref())
        .map(|point| point.to_vec())
        .map_err(sdk_error)
}

/// Options for `renderAnnotationOverlay`.
#[napi(object)]
pub struct OverlayRenderOptions {
    /// Put the page itself, embedded unchanged, under the overlay (needs `includeSvg`).
    pub compose: Option<bool>,
    /// Write labels beside annotations (default true).
    pub labels: Option<bool>,
}

/// An SVG of one page's resolved annotations, separate from the page.
/// Labels are escaped; nothing from an annotation is copied in as markup.
#[napi]
pub fn render_annotation_overlay(
    document: serde_json::Value,
    page_id: String,
    annotations: serde_json::Value,
    options: Option<OverlayRenderOptions>,
) -> Result<String> {
    let (compose, labels) = options.map_or((false, true), |options| {
        (
            options.compose.unwrap_or(false),
            options.labels.unwrap_or(true),
        )
    });
    document_svg::sdk::json::render_overlay(&document, &page_id, &annotations, compose, labels)
        .map_err(sdk_error)
}

/// Carry annotations made on the document `before` to `after`: each is
/// resolved (and retargeted), orphaned, or ambiguous with candidates.
#[napi(ts_return_type = "Array<Record<string, unknown>>")]
pub fn reanchor_annotations(
    annotations: serde_json::Value,
    before: serde_json::Value,
    after: serde_json::Value,
) -> Result<serde_json::Value> {
    document_svg::sdk::json::reanchor(&annotations, &before, &after).map_err(sdk_error)
}

/// Export annotations as JSON Lines, W3C Web Annotation, COCO or YOLO, with
/// warnings saying what the format cannot hold.
#[napi(
    ts_return_type = "{ format: string; content: string; files?: Record<string, string>; warnings: string[] }"
)]
pub fn export_annotations(
    annotations: serde_json::Value,
    document: serde_json::Value,
    #[napi(ts_arg_type = "'jsonl' | 'w3c' | 'coco' | 'yolo'")] format: String,
) -> Result<serde_json::Value> {
    document_svg::sdk::json::export(&annotations, &document, &format).map_err(sdk_error)
}

/// Add proposals from a model or rule to a sidecar without overwriting what
/// a person made or decided. Fails when the sidecar is no longer at
/// `expectedRevision`.
#[napi(
    ts_return_type = "{ annotations: Record<string, unknown>; report: Record<string, unknown> }"
)]
pub fn merge_annotation_candidates(
    annotations: serde_json::Value,
    candidates: serde_json::Value,
    expected_revision: Option<f64>,
) -> Result<serde_json::Value> {
    let expected = expected_revision
        .map(|number| number_to_u64("expectedRevision", number))
        .transpose()?;
    document_svg::sdk::json::merge(&annotations, &candidates, expected).map_err(sdk_error)
}

/// Check an inspection recipe: its shape, step types, references, value
/// types, units and limits, and with `variables` the values given.
#[napi(
    ts_return_type = "{ valid: boolean; errors: number; warnings: number; unsupportedSteps?: string[]; issues: Array<Record<string, unknown>> }"
)]
pub fn validate_recipe(
    recipe: serde_json::Value,
    variables: Option<serde_json::Value>,
) -> serde_json::Value {
    document_svg::sdk::recipe::json::validate(&recipe, variables.as_ref())
}

/// Plan a recipe on documents of its family (one `indexDocument` result,
/// or an object of role to result): every target resolved, missing,
/// ambiguous or unsupported, the values read, the comparisons and the
/// annotations proposed. Changes nothing. `options`: `variables`,
/// `external` (answers of external steps), `annotations` (the sidecar),
/// `runId`, `parentRunId`.
#[napi(ts_return_type = "Record<string, unknown>")]
pub fn plan_recipe(
    recipe: serde_json::Value,
    documents: serde_json::Value,
    options: Option<serde_json::Value>,
) -> Result<serde_json::Value> {
    document_svg::sdk::recipe::json::plan(&recipe, &documents, options.as_ref()).map_err(sdk_error)
}

/// `planRecipe`, and what applying the run to `options.annotations` (or an
/// empty sidecar) would add, update or put beside a person's annotation.
#[napi(ts_return_type = "{ run: Record<string, unknown>; dryRun: Record<string, unknown> | null }")]
pub fn dry_run_recipe(
    recipe: serde_json::Value,
    documents: serde_json::Value,
    options: Option<serde_json::Value>,
) -> Result<serde_json::Value> {
    document_svg::sdk::recipe::json::dry_run(&recipe, &documents, options.as_ref())
        .map_err(sdk_error)
}

/// Apply a planned run to the sidecar, each operation once, after checking
/// the documents and the sidecar are still at the revisions the plan read.
/// `policy`: `allow` (`add`, `update`, `conflict`), `maxOperations`,
/// `allowDraft`. Fails with `stale_document: ...`, `stale_annotations: ...`
/// and the like, changing nothing.
#[napi(
    ts_return_type = "{ annotations: Record<string, unknown>; report: Record<string, unknown> }"
)]
pub fn apply_recipe(
    run: serde_json::Value,
    annotations: serde_json::Value,
    documents: serde_json::Value,
    policy: Option<serde_json::Value>,
) -> Result<serde_json::Value> {
    document_svg::sdk::recipe::json::apply(&run, &annotations, &documents, policy.as_ref())
        .map_err(sdk_error)
}

/// Plan a stored run again from what it recorded and say whether it
/// reproduces.
#[napi(
    ts_return_type = "{ runId: string; reproduced: boolean; differences: string[]; run: Record<string, unknown> }"
)]
pub fn replay_recipe(
    run: serde_json::Value,
    recipe: serde_json::Value,
    documents: serde_json::Value,
) -> Result<serde_json::Value> {
    document_svg::sdk::recipe::json::replay(&run, &recipe, &documents).map_err(sdk_error)
}

/// A recipe package for sharing, without its demonstration logs unless
/// `includeDemonstrations`.
#[napi(ts_return_type = "Record<string, unknown>")]
pub fn export_recipe(
    recipe_package: serde_json::Value,
    include_demonstrations: Option<bool>,
) -> Result<serde_json::Value> {
    document_svg::sdk::recipe::json::export(
        &recipe_package,
        include_demonstrations.unwrap_or(false),
    )
    .map_err(sdk_error)
}

/// Completion rate, unresolved targets, wrong targets and correction steps
/// over runs. `options`: `expectations`, `annotations` (sidecars).
#[napi(ts_return_type = "Record<string, unknown>")]
pub fn recipe_metrics(
    runs: serde_json::Value,
    options: Option<serde_json::Value>,
) -> Result<serde_json::Value> {
    document_svg::sdk::recipe::json::metrics(&runs, options.as_ref()).map_err(sdk_error)
}

/// A document's identities: `{ documentId, sourceSha256, renditionId,
/// displayRevision, converter, pages }`. The display revision is the hash of
/// the layout selectors were taken on; zoom, device pixel ratio and turning
/// the page do not change it, a moved table row does.
#[napi(ts_return_type = "Record<string, unknown>")]
pub fn session_identity(document: serde_json::Value) -> Result<serde_json::Value> {
    document_svg::sdk::json::session_identity(&document).map_err(sdk_error)
}

/// Open a document from `indexDocument` for a host: `options` is
/// `{ sessionId, permissions: { level, pages?, outputs? }, createdAt?,
/// expiresAt?, runtime?, annotations? }`. Returns the session JSON
/// (schemas/1.0/session.schema.json), which the host keeps.
#[napi(ts_return_type = "Record<string, unknown>")]
pub fn open_session(
    document: serde_json::Value,
    options: serde_json::Value,
) -> Result<serde_json::Value> {
    document_svg::sdk::json::open_session(
        &document,
        &options,
        document_svg::capabilities::Runtime::Node,
    )
    .map_err(sdk_error)
}

/// Apply one command to a session: `{ session, outcome }`. The input is not
/// changed. A refused command is an outcome with `status: 'rejected'` and a
/// code, not an exception; the same request sent again is a `duplicate`
/// with the first events. Commands that check a target need the document.
#[napi(
    ts_return_type = "{ session: Record<string, unknown>; outcome: { requestId: string; status: 'applied' | 'duplicate' | 'rejected'; events: Array<Record<string, unknown>>; rejection?: { code: string; message: string } } }"
)]
pub fn apply_session_command(
    session: serde_json::Value,
    command: serde_json::Value,
    document: Option<serde_json::Value>,
) -> Result<serde_json::Value> {
    document_svg::sdk::json::apply_session(&session, &command, document.as_ref()).map_err(sdk_error)
}

/// Apply commands in order: `{ session, outcomes }`.
#[napi(
    ts_return_type = "{ session: Record<string, unknown>; outcomes: Array<{ requestId: string; status: 'applied' | 'duplicate' | 'rejected'; events: Array<Record<string, unknown>>; rejection?: { code: string; message: string } }> }"
)]
pub fn replay_session(
    session: serde_json::Value,
    commands: serde_json::Value,
    document: Option<serde_json::Value>,
) -> Result<serde_json::Value> {
    document_svg::sdk::json::replay_session(&session, &commands, document.as_ref())
        .map_err(sdk_error)
}

/// Re-create a session on a document, as after a reload or a new layout:
/// `{ session, report }`. Every decision is kept; on another display none is
/// in force and the report lists what to specify again.
#[napi(
    ts_return_type = "{ session: Record<string, unknown>; report: { sameSource: boolean; sameDisplay: boolean; decisions: number; currentDecisions: string[]; needsRespecify: string[]; restored: string[]; recovered: number } }"
)]
pub fn reopen_session(
    previous: serde_json::Value,
    document: serde_json::Value,
    options: serde_json::Value,
) -> Result<serde_json::Value> {
    document_svg::sdk::json::reopen_session(
        &previous,
        &document,
        &options,
        document_svg::capabilities::Runtime::Node,
    )
    .map_err(sdk_error)
}

/// Check a session, command, list of commands or event; with the document,
/// also that a session is on its display.
#[napi(ts_return_type = "{ kind: string; valid: boolean; issues: string[] }")]
pub fn validate_session(
    value: serde_json::Value,
    #[napi(ts_arg_type = "'session' | 'command' | 'commands' | 'event'")] kind: Option<String>,
    document: Option<serde_json::Value>,
) -> Result<serde_json::Value> {
    document_svg::sdk::json::validate_session(&value, kind.as_deref(), document.as_ref())
        .map_err(sdk_error)
}
