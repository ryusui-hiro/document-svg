//! Capabilities, in-memory conversion, SVG checks, rendering, similarity and
//! prompt pages. Every function releases the GIL while it works and returns
//! JSON text (plus PNG bytes where there are any) that `__init__.py` parses.
//! Keys are the canonical snake_case, as `docsvg ... --json` writes them.

use std::path::PathBuf;

use document_svg::capabilities::{self as core_capabilities, Runtime};
use document_svg::{ByteConvertLimits, Error as DocumentSvgError, review};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde_json::{Value, json};

use crate::{PythonOptions, document_error_to_python, parse_raster_fidelity, source_format_name};

fn to_json(value: &impl serde::Serialize) -> Result<String, DocumentSvgError> {
    serde_json::to_string(value).map_err(DocumentSvgError::Json)
}

fn to_value(value: &impl serde::Serialize) -> Result<Value, DocumentSvgError> {
    serde_json::to_value(value).map_err(DocumentSvgError::Json)
}

/// Who made a result, from which bytes, and where its text geometry came from.
pub(crate) fn provenance(source_sha256: Option<String>, text_span_origin: Option<&str>) -> Value {
    let mut value = json!({
        "converter": "document-svg",
        "version": env!("CARGO_PKG_VERSION"),
        "build_revision": core_capabilities::build_revision(),
        "runtime": "python",
        "schema_version": core_capabilities::SCHEMA_VERSION,
    });
    if let Some(sha) = source_sha256 {
        value["source_sha256"] = json!(sha);
    }
    if let Some(origin) = text_span_origin {
        value["text_span_origin"] = json!(origin);
    }
    value
}

#[pyfunction]
#[pyo3(name = "_capabilities_json")]
pub(crate) fn capabilities_json() -> PyResult<String> {
    to_json(&core_capabilities::capabilities_for_package(
        Runtime::Python,
        "document-svg",
        env!("CARGO_PKG_VERSION"),
    ))
    .map_err(document_error_to_python)
}

#[pyfunction]
#[pyo3(name = "_error_code")]
pub(crate) fn error_code(message: &str) -> &'static str {
    core_capabilities::error_code_of_message(message)
}

#[pyfunction]
#[pyo3(name = "_convert_bytes_json")]
#[pyo3(signature = (
    file_name,
    data,
    *,
    text_spans=false,
    max_input_bytes=None,
    max_zip_entry_bytes=None,
    max_pages=None,
    max_xml_events=None,
    include_metadata=None,
    precision=None,
    jobs=None,
    outline_embedded_pdf_text=None,
    raster_tones=None,
    raster_fidelity=None,
    max_page_svg_bytes=None,
    max_total_svg_bytes=None,
    max_page_text_spans=None,
    max_total_text_spans=None,
    max_total_text_bytes=None
))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn convert_bytes_json(
    py: Python<'_>,
    file_name: String,
    data: Vec<u8>,
    text_spans: bool,
    max_input_bytes: Option<u64>,
    max_zip_entry_bytes: Option<u64>,
    max_pages: Option<usize>,
    max_xml_events: Option<usize>,
    include_metadata: Option<bool>,
    precision: Option<usize>,
    jobs: Option<usize>,
    outline_embedded_pdf_text: Option<bool>,
    raster_tones: Option<usize>,
    raster_fidelity: Option<String>,
    max_page_svg_bytes: Option<usize>,
    max_total_svg_bytes: Option<usize>,
    max_page_text_spans: Option<usize>,
    max_total_text_spans: Option<usize>,
    max_total_text_bytes: Option<usize>,
) -> PyResult<String> {
    let options = PythonOptions {
        max_input_bytes,
        max_zip_entry_bytes,
        max_pages,
        max_xml_events,
        include_metadata,
        precision,
        jobs,
        outline_embedded_pdf_text,
        raster_tones,
        raster_fidelity: parse_raster_fidelity(raster_fidelity)?,
        ..PythonOptions::default()
    }
    .apply();
    let mut limits = ByteConvertLimits::default();
    if let Some(value) = max_page_svg_bytes {
        limits.max_page_svg_bytes = value;
    }
    if let Some(value) = max_total_svg_bytes {
        limits.max_total_svg_bytes = value;
    }
    if let Some(value) = max_page_text_spans {
        limits.max_page_text_spans = value;
    }
    if let Some(value) = max_total_text_spans {
        limits.max_total_text_spans = value;
    }
    if let Some(value) = max_total_text_bytes {
        limits.max_total_text_bytes = value;
    }
    py.detach(|| -> Result<String, DocumentSvgError> {
        let mut pages = Vec::new();
        let mut partial = false;
        let report = document_svg::convert_bytes(&file_name, &data, &options, limits, |page| {
            let truncated = page
                .warnings
                .iter()
                .any(|warning| warning == core_capabilities::TEXT_LAYER_LIMIT_WARNING);
            partial |= text_spans && truncated;
            let mut value = json!({
                "number": page.number,
                "svg": page.svg,
                "width_points": page.width_points,
                "height_points": page.height_points,
                "view_box": [0.0, 0.0, page.width_points, page.height_points],
                "node_count": page.node_count,
                "warning_count": page.warning_count,
                "warnings": page.warnings,
                "estimated_ir_bytes": page.estimated_ir_bytes,
            });
            if text_spans {
                value["text_spans"] = to_value(&page.text_spans)?;
                value["text_spans_truncated"] = json!(truncated);
            }
            pages.push(value);
            Ok(())
        })?;
        let needs_review = !report.warnings.is_empty()
            || pages
                .iter()
                .any(|page| page["warning_count"].as_u64().unwrap_or(0) > 0);
        to_json(&json!({
            "converter": report.converter,
            "version": report.version,
            "source": report.source,
            "source_format": source_format_name(report.source_format),
            "elapsed_ms": report.elapsed_ms,
            "input_bytes": report.input_bytes,
            "page_count": report.page_count,
            "largest_page_ir_bytes": report.largest_page_ir_bytes,
            "pages": pages,
            "warnings": report.warnings,
            "needs_review": needs_review,
            "partial": partial,
            "provenance": provenance(
                Some(review::source_sha256(&data)),
                text_spans.then_some("converter"),
            ),
        }))
    })
    .map_err(document_error_to_python)
}

/// Text spans estimated from finished preview pages, within the budgets.
pub(crate) fn preview_text_spans(
    svg_pages: &[String],
    limits: ByteConvertLimits,
) -> Vec<(Value, bool)> {
    let mut spans_left = limits.max_total_text_spans;
    let mut bytes_left = limits.max_total_text_bytes;
    svg_pages
        .iter()
        .map(|svg| {
            let (spans, truncated) =
                review::svg_text_spans(svg, spans_left.min(limits.max_page_text_spans), bytes_left);
            spans_left = spans_left.saturating_sub(spans.len());
            bytes_left =
                bytes_left.saturating_sub(spans.iter().map(|span| span.text.len()).sum::<usize>());
            (
                serde_json::to_value(&spans).unwrap_or(Value::Array(Vec::new())),
                truncated,
            )
        })
        .collect()
}

#[pyfunction]
#[pyo3(name = "_check_svg_json")]
#[pyo3(signature = (svg, *, before=None, allow=None, protect=false, approve=None, protect_tolerance=None))]
pub(crate) fn check_svg_json(
    py: Python<'_>,
    svg: Vec<u8>,
    before: Option<String>,
    allow: Option<Vec<String>>,
    protect: bool,
    approve: Option<Vec<(f64, f64, f64, f64)>>,
    protect_tolerance: Option<u8>,
) -> PyResult<String> {
    let mut options = review::CheckOptions {
        before,
        allow: allow.unwrap_or_default(),
        protect: None,
    };
    if protect {
        let mut protect = document_svg::check::ProtectOptions::default();
        for (x, y, width, height) in approve.unwrap_or_default() {
            protect.approved.push(
                document_svg::check::PageRect::new(x, y, width, height)
                    .map_err(|problem| PyValueError::new_err(format!("approve: {problem}")))?,
            );
        }
        if let Some(tolerance) = protect_tolerance {
            protect.tolerance = tolerance;
        }
        options.protect = Some(protect);
    }
    py.detach(|| -> Result<String, DocumentSvgError> {
        let result = review::check(&svg, &options)?;
        let mut value = to_value(&result)?;
        value["provenance"] = provenance(None, None);
        to_json(&value)
    })
    .map_err(document_error_to_python)
}

#[pyfunction]
#[pyo3(name = "_render_svg")]
#[pyo3(signature = (svg, *, at=None))]
pub(crate) fn render_svg(
    py: Python<'_>,
    svg: Vec<u8>,
    at: Option<f64>,
) -> PyResult<(Vec<u8>, String)> {
    py.detach(|| -> Result<(Vec<u8>, String), DocumentSvgError> {
        let rendered = review::render_png(&svg, &review::RenderOptions { at })?;
        let info = to_json(&rendered)?;
        Ok((rendered.png, info))
    })
    .map_err(document_error_to_python)
}

/// The scores as JSON, the drawing as PNG and, when asked for, the
/// difference image as PNG.
type SimilarityParts = (String, Vec<u8>, Option<Vec<u8>>);

#[pyfunction]
#[pyo3(name = "_svg_similarity")]
#[pyo3(signature = (svg, *, reference_path=None, reference_bytes=None, at=None, difference_image=false))]
pub(crate) fn svg_similarity(
    py: Python<'_>,
    svg: Vec<u8>,
    reference_path: Option<PathBuf>,
    reference_bytes: Option<Vec<u8>>,
    at: Option<f64>,
    difference_image: bool,
) -> PyResult<SimilarityParts> {
    let options = review::SimilarityOptions {
        render: review::RenderOptions { at },
        difference_image,
    };
    py.detach(|| -> Result<SimilarityParts, DocumentSvgError> {
        let reference = match (&reference_path, &reference_bytes) {
            (Some(path), None) => review::Reference::Path(path),
            (None, Some(bytes)) => review::Reference::Bytes(bytes),
            _ => {
                return Err(DocumentSvgError::InvalidInput(
                    "give the reference as a path or as bytes, not both".into(),
                ));
            }
        };
        let score = review::similarity(&svg, reference, &options)?;
        let info = to_json(&score)?;
        Ok((info, score.drawing_png, score.difference_png))
    })
    .map_err(document_error_to_python)
}

#[pyfunction]
#[pyo3(name = "_prompt_json")]
#[pyo3(signature = (
    input_path,
    *,
    mode=None,
    format=None,
    precision=None,
    pages=None,
    page_list=None,
    max_tokens=None,
    keep_audio=false,
    max_input_bytes=None,
    max_pages=None
))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn prompt_json(
    py: Python<'_>,
    input_path: PathBuf,
    mode: Option<String>,
    format: Option<String>,
    precision: Option<usize>,
    pages: Option<String>,
    page_list: Option<Vec<usize>>,
    max_tokens: Option<usize>,
    keep_audio: bool,
    max_input_bytes: Option<u64>,
    max_pages: Option<usize>,
) -> PyResult<String> {
    use document_svg::prompt::{PromptFormat, PromptMode, PromptOptions, parse_pages};
    let mut options = PromptOptions::default();
    if let Some(mode) = mode {
        options.mode = PromptMode::from_name(&mode).ok_or_else(|| {
            PyValueError::new_err(format!(
                "mode must be one of {}",
                PromptMode::NAMES.join(", ")
            ))
        })?;
    }
    let format = format
        .map(|name| {
            PromptFormat::from_name(&name).ok_or_else(|| {
                PyValueError::new_err(format!(
                    "format must be one of {}",
                    PromptFormat::NAMES.join(", ")
                ))
            })
        })
        .transpose()?;
    if let Some(precision) = precision {
        if precision > 6 {
            return Err(PyValueError::new_err("precision must be between 0 and 6"));
        }
        options.precision = precision;
    }
    options.pages = match (pages, page_list) {
        (Some(spec), None) => Some(parse_pages(&spec).map_err(document_error_to_python)?),
        (None, list) => list,
        (Some(_), Some(_)) => {
            return Err(PyValueError::new_err(
                "give pages as a string or as a list, not both",
            ));
        }
    };
    options.max_tokens = max_tokens;
    options.keep_audio = keep_audio;
    let convert = PythonOptions {
        max_input_bytes,
        max_pages,
        ..PythonOptions::default()
    }
    .apply();
    py.detach(|| -> Result<String, DocumentSvgError> {
        let result = review::prompt(&input_path, &convert, &options, format)?;
        let mut value = to_value(&result)?;
        value["provenance"] = provenance(None, None);
        to_json(&value)
    })
    .map_err(document_error_to_python)
}
