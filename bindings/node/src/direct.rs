//! Capabilities, in-memory conversion, SVG checks and prompt pages.
//!
//! Every function that does real work runs on a libuv worker thread
//! (`AsyncTask`), like `convert`, `preview` and `reverse`, and returns a
//! structured result rather than command output.

use document_svg::capabilities::{self as core_capabilities, Runtime};
use document_svg::review;
use document_svg::{ByteConvertLimits, ConvertOptions as CoreConvertOptions, SvgPage};
use napi::bindgen_prelude::{AsyncTask, Buffer, Either, Result, Task, Uint8Array};
use napi::{Env, Error, Status};
use napi_derive::napi;
use serde_json::Value;

use crate::{document_error, number_to_u64, number_to_usize, raster_fidelity};

// ---------------------------------------------------------------------------
// Capabilities.

/// A package or library and its version.
#[napi(object, object_from_js = false)]
pub struct CapabilityComponent {
    pub name: String,
    pub version: String,
}

/// The Rust core the package was built from.
#[napi(object, object_from_js = false)]
pub struct CapabilityCore {
    pub name: String,
    pub version: String,
    /// Source revision of the build, or `"unknown"`.
    pub build_revision: String,
    /// `env:DOCSVG_BUILD_REVISION` or `unknown`.
    pub revision_source: String,
}

/// One operation and how this runtime reaches it.
#[napi(object, object_from_js = false)]
pub struct CapabilityOperation {
    pub id: String,
    #[napi(ts_type = "'supported' | 'approximate' | 'optional' | 'unsupported' | 'unverified'")]
    pub status: String,
    #[napi(ts_type = "'direct' | 'command' | 'tool' | 'none'")]
    pub access: String,
    /// The function, command or tool to call; absent when unsupported.
    pub entry_point: Option<String>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    /// Whether it writes temporary files although its result is in memory.
    pub temporary_files: bool,
    /// Why it is unsupported or approximate.
    pub reason: Option<String>,
    /// Runtimes that offer it.
    #[napi(ts_type = "Array<'native' | 'node' | 'python' | 'wasm' | 'cli' | 'mcp'>")]
    pub alternatives: Vec<String>,
}

/// Whether an input format is read from a path and from memory.
#[napi(object, object_from_js = false)]
pub struct CapabilityRoutes {
    #[napi(ts_type = "'supported' | 'approximate' | 'optional' | 'unsupported' | 'unverified'")]
    pub path: String,
    #[napi(ts_type = "'supported' | 'approximate' | 'optional' | 'unsupported' | 'unverified'")]
    pub bytes: String,
}

/// One input format and what a conversion of it yields.
#[napi(object, object_from_js = false)]
pub struct CapabilityInputFormat {
    pub id: String,
    pub label: String,
    pub extensions: Vec<String>,
    pub category: String,
    pub tier: Option<String>,
    pub routes: CapabilityRoutes,
    #[napi(ts_type = "'supported' | 'approximate' | 'optional' | 'unsupported' | 'unverified'")]
    pub convertible: String,
    #[napi(ts_type = "'supported' | 'approximate' | 'optional' | 'unsupported' | 'unverified'")]
    pub text_positions: String,
    #[napi(ts_type = "'supported' | 'approximate' | 'optional' | 'unsupported' | 'unverified'")]
    pub semantic_info: String,
    pub reasons: Vec<String>,
}

/// One output format and how it carries the drawing.
#[napi(object, object_from_js = false)]
pub struct CapabilityOutputFormat {
    pub id: String,
    pub extensions: Vec<String>,
    pub operation: String,
    pub kind: String,
    #[napi(ts_type = "'supported' | 'approximate' | 'optional' | 'unsupported' | 'unverified'")]
    pub status: String,
    #[napi(ts_type = "'supported' | 'approximate' | 'optional' | 'unsupported' | 'unverified'")]
    pub output_as_image: String,
    #[napi(ts_type = "'supported' | 'approximate' | 'optional' | 'unsupported' | 'unverified'")]
    pub output_as_editable_shapes: String,
    pub reasons: Vec<String>,
}

/// A bound applied before memory or time runs out. `name` is the
/// `snake_case` option name; the Node.js option is its camelCase form.
#[napi(object, object_from_js = false)]
pub struct CapabilityLimit {
    pub name: String,
    pub default: f64,
    pub hard_maximum: Option<f64>,
    pub unit: String,
    pub applies_to: Vec<String>,
}

/// One error code every runtime reports the same way.
#[napi(object, object_from_js = false)]
pub struct CapabilityErrorCode {
    pub code: String,
    pub message_prefix: Option<String>,
    pub description: String,
}

/// What this package can do: see `docs/guide/en/capabilities.md`.
#[napi(object, object_from_js = false)]
pub struct Capabilities {
    pub schema: String,
    pub schema_version: String,
    #[napi(ts_type = "'native' | 'node' | 'python' | 'wasm' | 'cli' | 'mcp'")]
    pub runtime: String,
    pub package: CapabilityComponent,
    pub core: CapabilityCore,
    pub operations: Vec<CapabilityOperation>,
    pub input_formats: Vec<CapabilityInputFormat>,
    #[napi(ts_type = "'supported' | 'approximate' | 'optional' | 'unsupported' | 'unverified'")]
    pub unlisted_input_formats: String,
    pub output_formats: Vec<CapabilityOutputFormat>,
    pub limits: Vec<CapabilityLimit>,
    pub error_codes: Vec<CapabilityErrorCode>,
    pub notes: Vec<String>,
}

/// The name serde gives an enum value.
fn name<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// What this package can do in Node.js: operations and the function that
/// runs each, input formats read by path and from memory, output formats,
/// limits and error codes, with a reason for everything unsupported.
#[napi(ts_return_type = "Capabilities")]
pub fn capabilities() -> Capabilities {
    let table = core_capabilities::capabilities_for_package(
        Runtime::Node,
        "document-svg",
        env!("CARGO_PKG_VERSION"),
    );
    Capabilities {
        schema: table.schema.into(),
        schema_version: table.schema_version.into(),
        runtime: name(&table.runtime),
        package: CapabilityComponent {
            name: table.package.name,
            version: table.package.version,
        },
        core: CapabilityCore {
            name: table.core.name.into(),
            version: table.core.version.into(),
            build_revision: table.core.build_revision.into(),
            revision_source: table.core.revision_source.into(),
        },
        operations: table
            .operations
            .into_iter()
            .map(|operation| CapabilityOperation {
                id: operation.id.into(),
                status: name(&operation.status),
                access: name(&operation.access),
                entry_point: operation.entry_point,
                inputs: operation.inputs.into_iter().map(Into::into).collect(),
                outputs: operation.outputs.into_iter().map(Into::into).collect(),
                temporary_files: operation.temporary_files,
                reason: operation.reason.map(Into::into),
                alternatives: operation.alternatives.iter().map(name).collect(),
            })
            .collect(),
        input_formats: table
            .input_formats
            .into_iter()
            .map(|format| CapabilityInputFormat {
                id: format.id,
                label: format.label,
                extensions: format.extensions,
                category: format.category,
                tier: format.tier,
                routes: CapabilityRoutes {
                    path: name(&format.routes.path),
                    bytes: name(&format.routes.bytes),
                },
                convertible: name(&format.convertible),
                text_positions: name(&format.text_positions),
                semantic_info: name(&format.semantic_info),
                reasons: format.reasons,
            })
            .collect(),
        unlisted_input_formats: name(&table.unlisted_input_formats),
        output_formats: table
            .output_formats
            .into_iter()
            .map(|format| CapabilityOutputFormat {
                id: format.id.into(),
                extensions: format.extensions.into_iter().map(Into::into).collect(),
                operation: format.operation.into(),
                kind: format.kind.into(),
                status: name(&format.status),
                output_as_image: name(&format.output_as_image),
                output_as_editable_shapes: name(&format.output_as_editable_shapes),
                reasons: format.reasons.into_iter().map(Into::into).collect(),
            })
            .collect(),
        limits: table
            .limits
            .into_iter()
            .map(|limit| CapabilityLimit {
                name: limit.name.into(),
                default: limit.default as f64,
                hard_maximum: limit.hard_maximum.map(|value| value as f64),
                unit: limit.unit.into(),
                applies_to: limit.applies_to.into_iter().map(Into::into).collect(),
            })
            .collect(),
        error_codes: table
            .error_codes
            .into_iter()
            .map(|code| CapabilityErrorCode {
                code: code.code.into(),
                message_prefix: code.message_prefix.map(Into::into),
                description: code.description.into(),
            })
            .collect(),
        notes: table.notes.into_iter().map(Into::into).collect(),
    }
}

/// The stable error code of an error thrown by this package, read from its
/// message: `limit_exceeded`, `unsupported_input`, ..., or `internal`.
#[napi]
pub fn error_code(message: String) -> String {
    core_capabilities::error_code_of_message(&message).into()
}

/// Rewrite the keys of a JSON-like value in `camel` case (this package's
/// convention) or `snake` case (the canonical form `docsvg ... --json`, the
/// MCP server and Python use). Values, such as ids and error codes, are left
/// alone.
#[napi(
    ts_args_type = "value: unknown, style: 'camel' | 'snake'",
    ts_return_type = "unknown"
)]
pub fn normalize_keys(value: Value, style: String) -> Result<Value> {
    match style.as_str() {
        "camel" => Ok(camel_case_keys(value)),
        "snake" => Ok(snake_case_keys(value)),
        _ => Err(Error::new(
            Status::InvalidArg,
            "style must be 'camel' or 'snake'",
        )),
    }
}

fn snake_case_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| {
                    let mut out = String::with_capacity(key.len() + 4);
                    for character in key.chars() {
                        if character.is_ascii_uppercase() {
                            out.push('_');
                            out.push(character.to_ascii_lowercase());
                        } else {
                            out.push(character);
                        }
                    }
                    (out, snake_case_keys(value))
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(snake_case_keys).collect()),
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Results shared by several functions.

/// Approximate text geometry of one run of text on a page. `x`, `y`,
/// `width` and `height` are in the text's own space and `transform` (SVG
/// matrix `[a, b, c, d, e, f]`) maps them onto the page, in SVG user units,
/// which are PDF points. A span's index is not a stable identifier.
#[napi(object, object_from_js = false)]
pub struct TextSpan {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub font_size: f64,
    #[napi(ts_type = "[number, number, number, number, number, number]")]
    pub transform: Vec<f64>,
}

impl From<document_svg::TextSpan> for TextSpan {
    fn from(span: document_svg::TextSpan) -> Self {
        Self {
            text: span.text,
            x: span.x,
            y: span.y,
            width: span.width,
            height: span.height,
            font_size: span.font_size,
            transform: span.transform.to_vec(),
        }
    }
}

/// Where a result came from.
#[napi(object, object_from_js = false)]
pub struct Provenance {
    pub converter: String,
    pub version: String,
    /// Source revision of the build, or `"unknown"`.
    pub build_revision: String,
    #[napi(ts_type = "'native' | 'node' | 'python' | 'wasm' | 'cli' | 'mcp'")]
    pub runtime: String,
    pub schema_version: String,
    /// SHA-256 of the source bytes, to identify the original apart from how
    /// it was laid out or shown.
    pub source_sha256: Option<String>,
    /// How `textSpans` were made: `converter` (from the converter's text
    /// runs) or `svg-estimate` (read back from the SVG text), when asked for.
    #[napi(ts_type = "'converter' | 'svg-estimate'")]
    pub text_span_origin: Option<String>,
}

pub(crate) fn provenance(
    source_sha256: Option<String>,
    text_span_origin: Option<&str>,
) -> Provenance {
    Provenance {
        converter: "document-svg".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        build_revision: core_capabilities::build_revision().into(),
        runtime: "node".into(),
        schema_version: core_capabilities::SCHEMA_VERSION.into(),
        source_sha256,
        text_span_origin: text_span_origin.map(Into::into),
    }
}

/// `snake_case` keys of a serialized core value in camelCase, as every
/// other Node.js result has them. Values are left alone.
fn camel_case_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| (camel_case(&key), camel_case_keys(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(camel_case_keys).collect()),
        other => other,
    }
}

fn camel_case(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut upper = false;
    for character in key.chars() {
        if character == '_' {
            upper = true;
        } else if upper {
            out.extend(character.to_uppercase());
            upper = false;
        } else {
            out.push(character);
        }
    }
    out
}

fn to_camel_value<T: serde::Serialize>(value: &T) -> Result<Value> {
    serde_json::to_value(value)
        .map(camel_case_keys)
        .map_err(|error| Error::new(Status::GenericFailure, error.to_string()))
}

fn svg_bytes(svg: Either<String, Uint8Array>) -> Vec<u8> {
    match svg {
        Either::A(text) => text.into_bytes(),
        Either::B(bytes) => bytes.to_vec(),
    }
}

// ---------------------------------------------------------------------------
// convertBytes.

/// Options for `convertBytes`. Conversion limits match `ConvertOptions`; the
/// output limits bound the SVG and text geometry kept in memory.
#[napi(object)]
pub struct BytesConvertOptions {
    pub max_input_bytes: Option<f64>,
    pub max_zip_entry_bytes: Option<f64>,
    pub max_pages: Option<f64>,
    pub max_xml_events: Option<f64>,
    pub include_metadata: Option<bool>,
    pub precision: Option<f64>,
    pub jobs: Option<f64>,
    pub outline_embedded_pdf_text: Option<bool>,
    /// Gray levels a traced raster image keeps, black included (1-16, default 8).
    pub raster_tones: Option<f64>,
    #[napi(ts_type = "'standard' | 'high'")]
    pub raster_fidelity: Option<String>,
    /// Maximum UTF-8 byte length of one page's SVG. Default: 64 MiB.
    pub max_page_svg_bytes: Option<f64>,
    /// Maximum UTF-8 byte length of all pages' SVG. Default: 256 MiB.
    pub max_total_svg_bytes: Option<f64>,
    /// Maximum text spans kept per page. Default: 5,000.
    pub max_page_text_spans: Option<f64>,
    /// Maximum text spans kept for the document. Default: 50,000.
    pub max_total_text_spans: Option<f64>,
    /// Maximum UTF-8 bytes of span text kept for the document. Default: 8 MiB.
    pub max_total_text_bytes: Option<f64>,
    /// Return each page's text geometry as `textSpans` (default false).
    pub text_spans: Option<bool>,
}

/// One page converted in memory.
#[napi(object, object_from_js = false)]
pub struct BytesPage {
    pub number: f64,
    /// Complete UTF-8 SVG markup.
    pub svg: String,
    pub width_points: f64,
    pub height_points: f64,
    /// The SVG viewBox `[minX, minY, width, height]`, in points.
    #[napi(ts_type = "[number, number, number, number]")]
    pub view_box: Vec<f64>,
    pub node_count: f64,
    pub warning_count: f64,
    pub warnings: Vec<String>,
    pub estimated_ir_bytes: f64,
    /// Present when `textSpans` was set.
    pub text_spans: Option<Vec<TextSpan>>,
    /// A text-span limit cut this page's `textSpans` short.
    pub text_spans_truncated: bool,
}

/// What `convertBytes` produced.
#[napi(object, object_from_js = false)]
pub struct BytesConversionReport {
    pub converter: String,
    pub version: String,
    pub source: String,
    #[napi(ts_type = "'pdf' | 'docx' | 'xlsx' | 'pptx' | 'flat-opc'")]
    pub source_format: String,
    pub elapsed_ms: f64,
    pub input_bytes: f64,
    pub page_count: f64,
    pub largest_page_ir_bytes: f64,
    pub pages: Vec<BytesPage>,
    pub warnings: Vec<String>,
    /// True when the document or any page has a conversion warning.
    pub needs_review: bool,
    /// True when a text-span limit left some text out of `textSpans`; the
    /// pages themselves are complete.
    pub partial: bool,
    pub provenance: Provenance,
}

pub struct BytesTask {
    file_name: String,
    bytes: Vec<u8>,
    options: CoreConvertOptions,
    limits: ByteConvertLimits,
    text_spans: bool,
}

pub struct BytesOutput {
    report: document_svg::ByteConversionReport,
    pages: Vec<SvgPage>,
    sha256: String,
}

#[napi]
impl Task for BytesTask {
    type Output = BytesOutput;
    type JsValue = BytesConversionReport;

    fn compute(&mut self) -> Result<Self::Output> {
        let mut pages = Vec::new();
        let report = document_svg::convert_bytes(
            &self.file_name,
            &self.bytes,
            &self.options,
            self.limits,
            |page| {
                pages.push(page);
                Ok(())
            },
        )
        .map_err(document_error)?;
        Ok(BytesOutput {
            report,
            pages,
            sha256: review::source_sha256(&self.bytes),
        })
    }

    fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
        let report = output.report;
        let mut partial = false;
        let pages: Vec<BytesPage> = output
            .pages
            .into_iter()
            .map(|page| {
                let truncated = page
                    .warnings
                    .iter()
                    .any(|warning| warning == core_capabilities::TEXT_LAYER_LIMIT_WARNING);
                partial |= truncated;
                BytesPage {
                    number: page.number as f64,
                    view_box: vec![0.0, 0.0, page.width_points, page.height_points],
                    svg: page.svg,
                    width_points: page.width_points,
                    height_points: page.height_points,
                    node_count: page.node_count as f64,
                    warning_count: page.warning_count as f64,
                    warnings: page.warnings,
                    estimated_ir_bytes: page.estimated_ir_bytes as f64,
                    text_spans: self
                        .text_spans
                        .then(|| page.text_spans.into_iter().map(Into::into).collect()),
                    text_spans_truncated: truncated,
                }
            })
            .collect();
        let needs_review =
            !report.warnings.is_empty() || pages.iter().any(|page| !page.warnings.is_empty());
        Ok(BytesConversionReport {
            converter: report.converter.into(),
            version: report.version.into(),
            source: report.source,
            source_format: crate::source_format_name(report.source_format),
            elapsed_ms: report.elapsed_ms as f64,
            input_bytes: report.input_bytes as f64,
            page_count: report.page_count as f64,
            largest_page_ir_bytes: report.largest_page_ir_bytes as f64,
            pages,
            warnings: report.warnings,
            needs_review,
            partial: self.text_spans && partial,
            provenance: provenance(Some(output.sha256), self.text_spans.then_some("converter")),
        })
    }
}

/// Convert a PDF, DOCX, XLSX, PPTX (and their macro and template variants)
/// or Flat OPC document from memory, without writing any file. Other formats
/// are refused with an `unsupported input` error rather than written to a
/// temporary file; use `preview` or `convert` with a path for them.
///
/// Runs on a libuv worker. The pages are returned together once conversion
/// ends; `maxTotalSvgBytes` bounds the memory they take.
#[napi(
    ts_args_type = "fileName: string, bytes: Uint8Array, options?: BytesConvertOptions | undefined | null"
)]
pub fn convert_bytes(
    file_name: String,
    bytes: Uint8Array,
    options: Option<BytesConvertOptions>,
) -> Result<AsyncTask<BytesTask>> {
    let mut convert = CoreConvertOptions::default();
    let mut limits = ByteConvertLimits::default();
    let mut text_spans = false;
    if let Some(value) = options {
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
        if let Some(number) = value.raster_tones {
            convert.raster_tones = number_to_usize("rasterTones", number)?.clamp(1, 16) as u8;
        }
        if let Some(name) = value.raster_fidelity {
            convert.raster_fidelity = raster_fidelity(&name)?;
        }
        if let Some(number) = value.max_page_svg_bytes {
            limits.max_page_svg_bytes = number_to_usize("maxPageSvgBytes", number)?;
        }
        if let Some(number) = value.max_total_svg_bytes {
            limits.max_total_svg_bytes = number_to_usize("maxTotalSvgBytes", number)?;
        }
        if let Some(number) = value.max_page_text_spans {
            limits.max_page_text_spans = number_to_usize("maxPageTextSpans", number)?;
        }
        if let Some(number) = value.max_total_text_spans {
            limits.max_total_text_spans = number_to_usize("maxTotalTextSpans", number)?;
        }
        if let Some(number) = value.max_total_text_bytes {
            limits.max_total_text_bytes = number_to_usize("maxTotalTextBytes", number)?;
        }
        text_spans = value.text_spans.unwrap_or(false);
    }
    Ok(AsyncTask::new(BytesTask {
        file_name,
        bytes: bytes.to_vec(),
        options: convert,
        limits,
        text_spans,
    }))
}

// ---------------------------------------------------------------------------
// checkSvg.

/// A rectangle on the page, in the SVG's user units.
#[napi(object)]
pub struct PageRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Options for `checkSvg`.
#[napi(object)]
pub struct CheckSvgOptions {
    /// The SVG before an edit, to list what the edit changed, element by id.
    pub before: Option<String>,
    /// With `before`: the ids the edit was meant to change. Any other change
    /// is reported as an `unexpected-edit` issue.
    pub allow: Option<Vec<String>>,
    /// With `before`: draw both versions and count the pixels that changed
    /// outside `approve`, as `docsvg check --protect` does (default false).
    pub protect: Option<bool>,
    /// With `protect`: the regions the edit may change. None protects the
    /// whole page.
    pub approve: Option<Vec<PageRect>>,
    /// With `protect`: how far (0-255) a pixel may move before it counts as
    /// changed (default 0).
    pub protect_tolerance: Option<f64>,
}

/// What `checkSvg` found. `ok` means no issue was found, not that the
/// drawing is right: see `limitations`.
#[napi(object, object_from_js = false)]
pub struct SvgCheck {
    pub ok: bool,
    #[napi(
        ts_type = "{ width: number; height: number; elements: number; textLines: number; layers: Record<string, unknown>; issues: Array<{ kind: string; message: string; subject?: string }> }"
    )]
    pub report: Value,
    /// What changed since `before`, when it was given. `changed` pairs an id
    /// with the attributes that changed.
    #[napi(
        ts_type = "{ added: string[]; removed: string[]; changed: Array<[string, string[]]>; unchanged: number; duplicates?: string[]; comparisonIssue?: string }"
    )]
    pub edits: Option<Value>,
    /// Ids changed, added or removed that `allow` did not name.
    pub unexpected_edits: Vec<String>,
    /// The protected render check, when `protect` was set with `before`.
    /// `status` 'unverified' is never a pass.
    #[napi(
        ts_type = "{ status: 'preserved' | 'changed' | 'unverified'; unverified?: string; approved: PageRect[]; tolerance: number; page?: PageRect; width: number; height: number; preservation?: { pixels: number; changedPixels: number; damage?: PageRect; damagePixels?: [number, number, number, number] }; requestedChange?: { pixels: number; changedPixels: number; damage?: PageRect; damagePixels?: [number, number, number, number] }; notes: string[] }"
    )]
    pub protected: Option<Value>,
    pub limitations: Vec<String>,
    pub provenance: Provenance,
}

pub struct CheckTask {
    svg: Vec<u8>,
    options: review::CheckOptions,
}

#[napi]
impl Task for CheckTask {
    type Output = review::SvgCheck;
    type JsValue = SvgCheck;

    fn compute(&mut self) -> Result<Self::Output> {
        review::check(&self.svg, &self.options).map_err(document_error)
    }

    fn resolve(&mut self, _env: Env, result: Self::Output) -> Result<Self::JsValue> {
        Ok(SvgCheck {
            ok: result.ok,
            report: to_camel_value(&result.report)?,
            edits: result.edits.as_ref().map(to_camel_value).transpose()?,
            unexpected_edits: result.unexpected_edits,
            protected: result.protected.as_ref().map(to_camel_value).transpose()?,
            limitations: result.limitations.into_iter().map(Into::into).collect(),
            provenance: provenance(None, None),
        })
    }
}

/// Check SVG markup (a string, or SVG/SVGZ bytes) for what generated SVG
/// gets wrong, as `docsvg check` does: markup that does not parse, no page
/// size, active content, external references, shapes and text off the page,
/// text that overflows or overlaps. With `before`, also list what an edit
/// changed. Text widths are estimated: findings are places to look.
#[napi(ts_args_type = "svg: string | Uint8Array, options?: CheckSvgOptions | undefined | null")]
pub fn check_svg(
    svg: Either<String, Uint8Array>,
    options: Option<CheckSvgOptions>,
) -> Result<AsyncTask<CheckTask>> {
    let mut check = review::CheckOptions::default();
    if let Some(options) = options {
        check.before = options.before;
        check.allow = options.allow.unwrap_or_default();
        if options.protect.unwrap_or(false) {
            let mut protect = document_svg::check::ProtectOptions::default();
            for rect in options.approve.unwrap_or_default() {
                protect.approved.push(
                    document_svg::check::PageRect::new(rect.x, rect.y, rect.width, rect.height)
                        .map_err(|problem| {
                            Error::new(Status::InvalidArg, format!("approve: {problem}"))
                        })?,
                );
            }
            if let Some(number) = options.protect_tolerance {
                let tolerance = number_to_u64("protectTolerance", number)?;
                protect.tolerance = u8::try_from(tolerance).map_err(|_| {
                    Error::new(Status::InvalidArg, "protectTolerance is from 0 to 255")
                })?;
            }
            check.protect = Some(protect);
        }
    }
    Ok(AsyncTask::new(CheckTask {
        svg: svg_bytes(svg),
        options: check,
    }))
}

// ---------------------------------------------------------------------------
// renderSvg and svgSimilarity.

/// Options for `renderSvg`.
#[napi(object)]
pub struct RenderSvgOptions {
    /// For an SVG that moves: draw the frame a browser shows this many
    /// seconds in. Default: the start.
    pub at: Option<f64>,
}

/// The moment an SVG that moves was drawn at.
#[napi(object, object_from_js = false)]
pub struct RenderedFrame {
    pub at_seconds: f64,
    pub notes: Vec<String>,
}

/// An SVG drawn as a PNG.
#[napi(object, object_from_js = false)]
pub struct RenderedSvg {
    pub png: Buffer,
    pub width: f64,
    pub height: f64,
    /// Present when the SVG was drawn as one still frame, without scripts
    /// or audio.
    pub frame: Option<RenderedFrame>,
}

fn frame(frame: Option<review::Frame>) -> Option<RenderedFrame> {
    frame.map(|frame| RenderedFrame {
        at_seconds: frame.at_seconds,
        notes: frame.notes,
    })
}

fn render_options(at: Option<f64>) -> review::RenderOptions {
    review::RenderOptions { at }
}

pub struct RenderTask {
    svg: Vec<u8>,
    options: review::RenderOptions,
}

#[napi]
impl Task for RenderTask {
    type Output = review::RenderedSvg;
    type JsValue = RenderedSvg;

    fn compute(&mut self) -> Result<Self::Output> {
        review::render_png(&self.svg, &self.options).map_err(document_error)
    }

    fn resolve(&mut self, _env: Env, rendered: Self::Output) -> Result<Self::JsValue> {
        Ok(RenderedSvg {
            png: rendered.png.into(),
            width: rendered.width as f64,
            height: rendered.height as f64,
            frame: frame(rendered.frame),
        })
    }
}

/// Draw SVG markup (a string, or SVG/SVGZ bytes) as a PNG with the bundled
/// renderer, as the MCP tool `render_svg` does. Uses a private temporary
/// folder that is removed before the promise settles.
#[napi(ts_args_type = "svg: string | Uint8Array, options?: RenderSvgOptions | undefined | null")]
pub fn render_svg(
    svg: Either<String, Uint8Array>,
    options: Option<RenderSvgOptions>,
) -> AsyncTask<RenderTask> {
    AsyncTask::new(RenderTask {
        svg: svg_bytes(svg),
        options: render_options(options.and_then(|options| options.at)),
    })
}

/// Options for `svgSimilarity`.
#[napi(object)]
pub struct SvgSimilarityOptions {
    /// For an SVG that moves: compare the frame at this many seconds.
    pub at: Option<f64>,
    /// Also return `differencePng`, the differences in red (default false).
    pub difference_image: Option<bool>,
}

/// How close the drawing of an SVG is to a reference picture. Scores run
/// from 0 (unrelated) to 1 (identical); read `notes` before trusting them.
#[napi(object, object_from_js = false)]
pub struct SvgSimilarity {
    pub pixels: f64,
    pub alpha: f64,
    pub structure: f64,
    pub edges: f64,
    pub notes: Vec<String>,
    pub width: f64,
    pub height: f64,
    /// Estimated tokens of the SVG markup (characters / 3).
    pub svg_tokens: f64,
    pub frame: Option<RenderedFrame>,
    pub drawing_png: Buffer,
    pub difference_png: Option<Buffer>,
    pub limitations: Vec<String>,
}

enum ReferenceInput {
    Path(String),
    Bytes(Vec<u8>),
}

pub struct SimilarityTask {
    svg: Vec<u8>,
    reference: ReferenceInput,
    options: review::SimilarityOptions,
}

#[napi]
impl Task for SimilarityTask {
    type Output = review::SvgSimilarity;
    type JsValue = SvgSimilarity;

    fn compute(&mut self) -> Result<Self::Output> {
        let reference = match &self.reference {
            ReferenceInput::Path(path) => review::Reference::Path(std::path::Path::new(path)),
            ReferenceInput::Bytes(bytes) => review::Reference::Bytes(bytes),
        };
        review::similarity(&self.svg, reference, &self.options).map_err(document_error)
    }

    fn resolve(&mut self, _env: Env, score: Self::Output) -> Result<Self::JsValue> {
        Ok(SvgSimilarity {
            pixels: score.pixels,
            alpha: score.alpha,
            structure: score.structure,
            edges: score.edges,
            notes: score.notes,
            width: score.width as f64,
            height: score.height as f64,
            svg_tokens: score.svg_tokens as f64,
            frame: frame(score.frame),
            drawing_png: score.drawing_png.into(),
            difference_png: score.difference_png.map(Into::into),
            limitations: score.limitations.into_iter().map(Into::into).collect(),
        })
    }
}

/// Draw SVG markup and compare the drawing with a PNG or JPEG it should look
/// like (a path, or the picture's bytes): pixel, structure (SSIM) and edge
/// similarity over white and opacity before compositing, as
/// `docsvg check --reference` does.
#[napi(
    ts_args_type = "svg: string | Uint8Array, reference: string | Uint8Array, options?: SvgSimilarityOptions | undefined | null"
)]
pub fn svg_similarity(
    svg: Either<String, Uint8Array>,
    reference: Either<String, Uint8Array>,
    options: Option<SvgSimilarityOptions>,
) -> AsyncTask<SimilarityTask> {
    let (at, difference_image) = options.map_or((None, false), |options| {
        (options.at, options.difference_image.unwrap_or(false))
    });
    AsyncTask::new(SimilarityTask {
        svg: svg_bytes(svg),
        reference: match reference {
            Either::A(path) => ReferenceInput::Path(path),
            Either::B(bytes) => ReferenceInput::Bytes(bytes.to_vec()),
        },
        options: review::SimilarityOptions {
            render: render_options(at),
            difference_image,
        },
    })
}

// ---------------------------------------------------------------------------
// prompt.

/// Options for `prompt`.
#[napi(object)]
pub struct PromptOptions {
    /// What each page contributes (default 'both').
    #[napi(ts_type = "'both' | 'svg' | 'text' | 'outline'")]
    pub mode: Option<String>,
    /// Also return the bundle written as text in this layout.
    #[napi(ts_type = "'xml' | 'markdown' | 'json'")]
    pub format: Option<String>,
    /// Decimal places kept in the SVG and text positions, 0-6 (default 1).
    pub precision: Option<f64>,
    /// Pages to include, such as "1,3-5", or page numbers. Default: all.
    #[napi(ts_type = "string | number[]")]
    pub pages: Option<Either<String, Vec<f64>>>,
    /// Stop adding pages once the estimated tokens would pass this.
    pub max_tokens: Option<f64>,
    /// Keep audio coefficients of an SVG that plays sound as code.
    pub keep_audio: Option<bool>,
    pub max_input_bytes: Option<f64>,
    pub max_pages: Option<f64>,
}

/// The pages of a file for a model's prompt.
#[napi(object, object_from_js = false)]
pub struct PromptResult {
    pub source: String,
    pub source_format: Option<String>,
    pub page_count: f64,
    pub mode: String,
    #[napi(
        ts_type = "Array<{ number: number; width: number; height: number; svg?: string; text?: Array<{ text: string; x: number; y: number; size: number }>; media?: string; timeline?: Array<{ text: string; start: number; end: number }>; outline?: Array<{ depth: number; element: string; id: string; bounds?: [number, number, number, number]; shapes: number; texts: number }>; outlineTruncated?: boolean; approxTokens: number }>"
    )]
    pub pages: Value,
    /// Pages asked for but left out to fit `maxTokens`.
    pub omitted: Vec<f64>,
    pub warnings: Vec<String>,
    pub approx_tokens: f64,
    /// True when `omitted` is not empty.
    pub partial: bool,
    /// The bundle written as `format`, when one was asked for.
    pub text: Option<String>,
    pub provenance: Provenance,
}

pub struct PromptTask {
    input_path: String,
    convert: CoreConvertOptions,
    options: document_svg::prompt::PromptOptions,
    format: Option<document_svg::prompt::PromptFormat>,
}

#[napi]
impl Task for PromptTask {
    type Output = review::PromptResult;
    type JsValue = PromptResult;

    fn compute(&mut self) -> Result<Self::Output> {
        review::prompt(
            std::path::Path::new(&self.input_path),
            &self.convert,
            &self.options,
            self.format,
        )
        .map_err(document_error)
    }

    fn resolve(&mut self, _env: Env, result: Self::Output) -> Result<Self::JsValue> {
        let bundle = result.bundle;
        Ok(PromptResult {
            pages: to_camel_value(&bundle.pages)?,
            mode: name(&bundle.mode),
            source: bundle.source,
            source_format: bundle.source_format,
            page_count: bundle.page_count as f64,
            omitted: bundle.omitted.iter().map(|page| *page as f64).collect(),
            warnings: bundle.warnings,
            approx_tokens: bundle.approx_tokens as f64,
            partial: result.partial,
            text: result.text,
            provenance: provenance(None, None),
        })
    }
}

/// Read the pages of a file (one SVG or SVGZ, a folder of pages, or any
/// document docsvg converts) for a language model's prompt, as
/// `docsvg prompt` does: text with positions, shrunk SVG, or both, within a
/// token budget. A document is converted into a temporary folder first.
#[napi]
pub fn prompt(input_path: String, options: Option<PromptOptions>) -> Result<AsyncTask<PromptTask>> {
    use document_svg::prompt::{PromptFormat, PromptMode, parse_pages};
    let mut convert = CoreConvertOptions::default();
    let mut prompt_options = document_svg::prompt::PromptOptions::default();
    let mut format = None;
    if let Some(value) = options {
        if let Some(mode) = value.mode {
            prompt_options.mode = PromptMode::from_name(&mode).ok_or_else(|| {
                Error::new(
                    Status::InvalidArg,
                    format!("mode must be one of {}", PromptMode::NAMES.join(", ")),
                )
            })?;
        }
        if let Some(name) = value.format {
            format = Some(PromptFormat::from_name(&name).ok_or_else(|| {
                Error::new(
                    Status::InvalidArg,
                    format!("format must be one of {}", PromptFormat::NAMES.join(", ")),
                )
            })?);
        }
        if let Some(number) = value.precision {
            let precision = number_to_usize("precision", number)?;
            if precision > 6 {
                return Err(Error::new(
                    Status::InvalidArg,
                    "precision must be between 0 and 6",
                ));
            }
            prompt_options.precision = precision;
        }
        prompt_options.pages = match value.pages {
            None => None,
            Some(Either::A(spec)) => Some(parse_pages(&spec).map_err(document_error)?),
            Some(Either::B(numbers)) => Some(
                numbers
                    .into_iter()
                    .map(|number| number_to_usize("pages", number))
                    .collect::<Result<_>>()?,
            ),
        };
        if let Some(number) = value.max_tokens {
            prompt_options.max_tokens = Some(number_to_usize("maxTokens", number)?);
        }
        if let Some(keep) = value.keep_audio {
            prompt_options.keep_audio = keep;
        }
        if let Some(number) = value.max_input_bytes {
            convert.max_input_bytes = number_to_u64("maxInputBytes", number)?;
        }
        if let Some(number) = value.max_pages {
            convert.max_pages = number_to_usize("maxPages", number)?;
        }
    }
    Ok(AsyncTask::new(PromptTask {
        input_path,
        convert,
        options: prompt_options,
        format,
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn keys_are_camel_cased() {
        assert_eq!(super::camel_case("text_lines"), "textLines");
        assert_eq!(super::camel_case("approx_tokens"), "approxTokens");
        assert_eq!(super::camel_case("id"), "id");
    }
}
