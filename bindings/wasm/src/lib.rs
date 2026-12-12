use std::cell::RefCell;

use document_svg::{ByteConvertLimits, ConvertOptions, SvgPage, TextSpan};
use js_sys::Function;
use serde::Serialize;
use wasm_bindgen::prelude::*;

/// Name and version of the browser package this module belongs to.
const PACKAGE_NAME: &str = "document-svg-browser";

// The browser limits are part of the capability table, so they live in the
// core next to it.
use document_svg::capabilities::browser::*;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowserPage {
    number: usize,
    svg: String,
    width_points: f64,
    height_points: f64,
    node_count: usize,
    warning_count: usize,
    warnings: Vec<String>,
    estimated_ir_bytes: usize,
    text_spans: Vec<BrowserTextSpan>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowserTextSpan {
    text: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    font_size: f64,
    transform: [f64; 6],
}

impl From<TextSpan> for BrowserTextSpan {
    fn from(span: TextSpan) -> Self {
        Self {
            text: span.text,
            x: span.x,
            y: span.y,
            width: span.width,
            height: span.height,
            font_size: span.font_size,
            transform: span.transform,
        }
    }
}

impl From<SvgPage> for BrowserPage {
    fn from(page: SvgPage) -> Self {
        Self {
            number: page.number,
            svg: page.svg,
            width_points: page.width_points,
            height_points: page.height_points,
            node_count: page.node_count,
            warning_count: page.warning_count,
            warnings: page.warnings,
            estimated_ir_bytes: page.estimated_ir_bytes,
            text_spans: page.text_spans.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowserReport {
    converter: &'static str,
    version: &'static str,
    source: String,
    source_format: String,
    elapsed_ms: f64,
    input_bytes: f64,
    page_count: usize,
    largest_page_ir_bytes: usize,
    warnings: Vec<String>,
}

fn option_limit(
    options: &JsValue,
    name: &str,
    default: u64,
    hard_maximum: u64,
) -> Result<u64, JsValue> {
    if options.is_undefined() || options.is_null() {
        return Ok(default);
    }
    let value = js_sys::Reflect::get(options, &JsValue::from_str(name))?;
    if value.is_undefined() || value.is_null() {
        return Ok(default);
    }
    let number = value
        .as_f64()
        .filter(|number| number.is_finite() && *number >= 1.0 && number.fract() == 0.0)
        .ok_or_else(|| JsValue::from_str(&format!("{name} must be a positive integer")))?;
    if number > hard_maximum as f64 {
        return Err(JsValue::from_str(&format!(
            "{name} exceeds the browser safety maximum of {hard_maximum}"
        )));
    }
    Ok(number as u64)
}

fn option_bool(options: &JsValue, name: &str, default: bool) -> Result<bool, JsValue> {
    if options.is_undefined() || options.is_null() {
        return Ok(default);
    }
    let value = js_sys::Reflect::get(options, &JsValue::from_str(name))?;
    if value.is_undefined() || value.is_null() {
        return Ok(default);
    }
    value
        .as_bool()
        .ok_or_else(|| JsValue::from_str(&format!("{name} must be a boolean")))
}

fn option_raster_fidelity(options: &JsValue) -> Result<document_svg::RasterFidelity, JsValue> {
    use document_svg::RasterFidelity;
    if options.is_undefined() || options.is_null() {
        return Ok(RasterFidelity::Standard);
    }
    let value = js_sys::Reflect::get(options, &JsValue::from_str("rasterFidelity"))?;
    if value.is_undefined() || value.is_null() {
        return Ok(RasterFidelity::Standard);
    }
    value
        .as_string()
        .and_then(|name| RasterFidelity::from_name(&name))
        .ok_or_else(|| {
            JsValue::from_str(&format!(
                "rasterFidelity must be one of {}",
                RasterFidelity::NAMES.join(", ")
            ))
        })
}

fn browser_options(options: &JsValue) -> Result<(ConvertOptions, ByteConvertLimits), JsValue> {
    let convert = ConvertOptions {
        max_input_bytes: option_limit(
            options,
            "maxInputBytes",
            DEFAULT_MAX_INPUT_BYTES,
            HARD_MAX_INPUT_BYTES,
        )?,
        max_zip_entry_bytes: option_limit(
            options,
            "maxZipEntryBytes",
            DEFAULT_MAX_ZIP_ENTRY_BYTES,
            HARD_MAX_ZIP_ENTRY_BYTES,
        )?,
        max_pages: usize::try_from(option_limit(
            options,
            "maxPages",
            DEFAULT_MAX_PAGES,
            HARD_MAX_PAGES,
        )?)
        .map_err(|_| JsValue::from_str("maxPages is outside this browser's integer range"))?,
        max_xml_events: usize::try_from(option_limit(
            options,
            "maxXmlEvents",
            DEFAULT_MAX_XML_EVENTS,
            HARD_MAX_XML_EVENTS,
        )?)
        .map_err(|_| JsValue::from_str("maxXmlEvents is outside this browser's integer range"))?,
        include_metadata: option_bool(options, "includeMetadata", true)?,
        precision: usize::try_from(option_limit(options, "precision", 4, 12)?)
            .map_err(|_| JsValue::from_str("precision is outside this browser's integer range"))?,
        // Page rendering is intentionally single-threaded in the Worker. Parallel
        // wasm32 browser builds require shared-memory/COOP/COEP deployment headers.
        jobs: 1,
        outline_embedded_pdf_text: option_bool(options, "outlineEmbeddedPdfText", false)?,
        raster_tones: option_limit(options, "rasterTones", 8, 16)?.max(1) as u8,
        raster_fidelity: option_raster_fidelity(options)?,
        ..ConvertOptions::default()
    };

    let max_page_svg_bytes = option_limit(
        options,
        "maxPageSvgBytes",
        DEFAULT_MAX_PAGE_SVG_BYTES,
        HARD_MAX_PAGE_SVG_BYTES,
    )?;
    let max_total_svg_bytes = option_limit(
        options,
        "maxTotalSvgBytes",
        DEFAULT_MAX_TOTAL_SVG_BYTES,
        HARD_MAX_TOTAL_SVG_BYTES,
    )?;
    let limits = ByteConvertLimits {
        max_page_svg_bytes: usize::try_from(max_page_svg_bytes)
            .map_err(|_| JsValue::from_str("maxPageSvgBytes is too large"))?,
        max_total_svg_bytes: usize::try_from(max_total_svg_bytes)
            .map_err(|_| JsValue::from_str("maxTotalSvgBytes is too large"))?,
        max_page_text_spans: usize::try_from(option_limit(
            options,
            "maxPageTextSpans",
            DEFAULT_MAX_PAGE_TEXT_SPANS,
            HARD_MAX_PAGE_TEXT_SPANS,
        )?)
        .map_err(|_| {
            JsValue::from_str("maxPageTextSpans is outside this browser's integer range")
        })?,
        max_total_text_spans: usize::try_from(option_limit(
            options,
            "maxTotalTextSpans",
            DEFAULT_MAX_TOTAL_TEXT_SPANS,
            HARD_MAX_TOTAL_TEXT_SPANS,
        )?)
        .map_err(|_| {
            JsValue::from_str("maxTotalTextSpans is outside this browser's integer range")
        })?,
        max_total_text_bytes: usize::try_from(option_limit(
            options,
            "maxTotalTextBytes",
            DEFAULT_MAX_TOTAL_TEXT_BYTES,
            HARD_MAX_TOTAL_TEXT_BYTES,
        )?)
        .map_err(|_| {
            JsValue::from_str("maxTotalTextBytes is outside this browser's integer range")
        })?,
    };
    Ok((convert, limits))
}

fn serialize<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    serde_wasm_bindgen::to_value(value).map_err(|error| JsValue::from_str(&error.to_string()))
}

/// Convert a PDF, DOCX, XLSX, or PPTX from browser memory and synchronously
/// emit each completed page to the supplied callback. Call this from a Worker
/// so parsing and SVG generation never block the page's UI thread.
#[wasm_bindgen]
pub fn convert_document(
    file_name: &str,
    bytes: &[u8],
    options: JsValue,
    on_page: &Function,
) -> Result<JsValue, JsValue> {
    console_error_panic_hook::set_once();
    let (convert, limits) = browser_options(&options)?;
    let callback_error = RefCell::new(None::<JsValue>);
    let report = document_svg::convert_bytes(file_name, bytes, &convert, limits, |page| {
        let page = BrowserPage::from(page);
        let value = serialize(&page).map_err(|error| {
            document_svg::Error::InvalidInput(format!("cannot encode page event: {error:?}"))
        })?;
        if let Err(error) = on_page.call1(&JsValue::UNDEFINED, &value) {
            *callback_error.borrow_mut() = Some(error);
            return Err(document_svg::Error::InvalidInput(
                "the page callback failed".into(),
            ));
        }
        Ok(())
    });
    if let Some(error) = callback_error.into_inner() {
        return Err(error);
    }
    let report = report.map_err(|error| JsValue::from_str(&error.to_string()))?;
    let report = BrowserReport {
        converter: report.converter,
        version: report.version,
        source: report.source,
        source_format: report.source_format.to_string().to_ascii_lowercase(),
        elapsed_ms: report.elapsed_ms as f64,
        input_bytes: report.input_bytes as f64,
        page_count: report.page_count,
        largest_page_ir_bytes: report.largest_page_ir_bytes,
        warnings: report.warnings,
    };
    serialize(&report)
}

// ---------------------------------------------------------------------------
// Anchors and annotations (document_svg::sdk). Values are plain objects in
// the shapes of the JSON Schemas in schemas/1.0; a document is what
// `index_document` returns: `{ manifest, pages: [{ elements, svg? }] }`.

fn json_in(value: &JsValue, what: &str) -> Result<serde_json::Value, JsValue> {
    if value.is_undefined() || value.is_null() {
        return Ok(serde_json::Value::Null);
    }
    serde_wasm_bindgen::from_value(value.clone())
        .map_err(|error| JsValue::from_str(&format!("{what}: {error}")))
}

fn json_out(value: &impl Serialize) -> Result<JsValue, JsValue> {
    value
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|error| JsValue::from_str(&error.to_string()))
}

/// Serialize with plain objects for maps, as `JSON.parse` would give.
fn serialize_json<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    value
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|error| JsValue::from_str(&error.to_string()))
}

/// Serialize with JSON-compatible values (plain objects, not `Map`s) and
/// camelCase keys, as every other browser result has them.
fn serialize_camel_case(value: &impl Serialize) -> Result<JsValue, JsValue> {
    let value =
        serde_json::to_value(value).map_err(|error| JsValue::from_str(&error.to_string()))?;
    camel_case_keys(value)
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|error| JsValue::from_str(&error.to_string()))
}

fn sdk_error(message: String) -> JsValue {
    JsValue::from_str(&message)
}

fn option_string(options: &JsValue, name: &str) -> Result<Option<String>, JsValue> {
    if options.is_undefined() || options.is_null() {
        return Ok(None);
    }
    let value = js_sys::Reflect::get(options, &JsValue::from_str(name))?;
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    value
        .as_string()
        .map(Some)
        .ok_or_else(|| JsValue::from_str(&format!("{name} must be a string")))
}

fn option_value(options: &JsValue, name: &str) -> Result<serde_json::Value, JsValue> {
    if options.is_undefined() || options.is_null() {
        return Ok(serde_json::Value::Null);
    }
    json_in(
        &js_sys::Reflect::get(options, &JsValue::from_str(name))?,
        name,
    )
}

/// Convert a PDF, DOCX, XLSX or PPTX from browser memory and describe it for
/// anchoring annotations: `{ manifest, pages: [{ elements, svg? }] }`.
/// Options are those of `convert_document` plus `documentId`, `includeSvg`
/// and `maxElementsPerPage`.
#[wasm_bindgen]
pub fn index_document(file_name: &str, bytes: &[u8], options: JsValue) -> Result<JsValue, JsValue> {
    console_error_panic_hook::set_once();
    let (convert, _) = browser_options(&options)?;
    let index = document_svg::sdk::IndexOptions {
        document_id: option_string(&options, "documentId")?,
        include_svg: option_bool(&options, "includeSvg", false)?,
        max_elements_per_page: usize::try_from(option_limit(
            &options,
            "maxElementsPerPage",
            200_000,
            2_000_000,
        )?)
        .map_err(|_| JsValue::from_str("maxElementsPerPage is too large"))?,
    };
    let document = document_svg::sdk::index_bytes(file_name, bytes, &convert, index)
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    json_out(&document_svg::sdk::json::document_value(&document))
}

/// Check an annotation sidecar against schema 1.0 and, with a document, that
/// its pages, element ids, text ranges and regions exist.
#[wasm_bindgen]
pub fn validate_annotations(annotations: JsValue, document: JsValue) -> Result<JsValue, JsValue> {
    let document = json_in(&document, "document")?;
    let report = document_svg::sdk::json::validate(
        &json_in(&annotations, "annotations")?,
        Some(&document).filter(|value| !value.is_null()),
    )
    .map_err(sdk_error)?;
    json_out(&report)
}

/// Resolve each annotation on the document: its box in page points and its
/// elements, or why it is orphaned, ambiguous, stale or invalid.
#[wasm_bindgen]
pub fn resolve_annotations(annotations: JsValue, document: JsValue) -> Result<JsValue, JsValue> {
    let resolved = document_svg::sdk::json::resolve(
        &json_in(&annotations, "annotations")?,
        &json_in(&document, "document")?,
    )
    .map_err(sdk_error)?;
    json_out(&resolved)
}

/// The elements under a point of a page, topmost first. Options: `space`
/// (page-pt, normalized, svg-user, pixel, source), `viewport` for pixels,
/// `includeGroups`.
#[wasm_bindgen]
pub fn hit_test(
    document: JsValue,
    page_id: &str,
    x: f64,
    y: f64,
    options: JsValue,
) -> Result<JsValue, JsValue> {
    let viewport = option_value(&options, "viewport")?;
    let hits = document_svg::sdk::json::hit_test(
        &json_in(&document, "document")?,
        page_id,
        [x, y],
        option_string(&options, "space")?.as_deref(),
        Some(&viewport).filter(|value| !value.is_null()),
        option_bool(&options, "includeGroups", false)?,
    )
    .map_err(sdk_error)?;
    json_out(&hits)
}

/// A point of a page taken from one coordinate space to another. Options:
/// `viewport` for pixels.
#[wasm_bindgen]
pub fn map_point(
    document: JsValue,
    page_id: &str,
    x: f64,
    y: f64,
    from: &str,
    to: &str,
    options: JsValue,
) -> Result<Vec<f64>, JsValue> {
    let viewport = option_value(&options, "viewport")?;
    document_svg::sdk::json::map_point(
        &json_in(&document, "document")?,
        page_id,
        [x, y],
        from,
        to,
        Some(&viewport).filter(|value| !value.is_null()),
    )
    .map(|point| point.to_vec())
    .map_err(sdk_error)
}

/// An SVG of one page's resolved annotations, separate from the page.
/// Options: `compose` (put the page, from `includeSvg`, under it), `labels`.
#[wasm_bindgen]
pub fn render_annotation_overlay(
    document: JsValue,
    page_id: &str,
    annotations: JsValue,
    options: JsValue,
) -> Result<String, JsValue> {
    document_svg::sdk::json::render_overlay(
        &json_in(&document, "document")?,
        page_id,
        &json_in(&annotations, "annotations")?,
        option_bool(&options, "compose", false)?,
        option_bool(&options, "labels", true)?,
    )
    .map_err(sdk_error)
}

/// Carry annotations made on the document `before` to `after`: each is
/// resolved (and retargeted), orphaned, or ambiguous with candidates.
#[wasm_bindgen]
pub fn reanchor_annotations(
    annotations: JsValue,
    before: JsValue,
    after: JsValue,
) -> Result<JsValue, JsValue> {
    let results = document_svg::sdk::json::reanchor(
        &json_in(&annotations, "annotations")?,
        &json_in(&before, "before")?,
        &json_in(&after, "after")?,
    )
    .map_err(sdk_error)?;
    json_out(&results)
}

/// Export annotations as jsonl, w3c, coco or yolo, with warnings saying
/// what the format cannot hold.
#[wasm_bindgen]
pub fn export_annotations(
    annotations: JsValue,
    document: JsValue,
    format: &str,
) -> Result<JsValue, JsValue> {
    let export = document_svg::sdk::json::export(
        &json_in(&annotations, "annotations")?,
        &json_in(&document, "document")?,
        format,
    )
    .map_err(sdk_error)?;
    json_out(&export)
}

/// Add proposals from a model or rule to a sidecar without overwriting what
/// a person made or decided; fails when the sidecar is no longer at
/// `expected_revision`.
#[wasm_bindgen]
pub fn merge_annotation_candidates(
    annotations: JsValue,
    candidates: JsValue,
    expected_revision: Option<f64>,
) -> Result<JsValue, JsValue> {
    let expected = expected_revision
        .map(|number| {
            if number.is_finite() && number >= 0.0 && number.fract() == 0.0 {
                Ok(number as u64)
            } else {
                Err(JsValue::from_str(
                    "expected_revision must be a whole number",
                ))
            }
        })
        .transpose()?;
    let merged = document_svg::sdk::json::merge(
        &json_in(&annotations, "annotations")?,
        &json_in(&candidates, "candidates")?,
        expected,
    )
    .map_err(sdk_error)?;
    json_out(&merged)
}

/// Check an inspection recipe: shape, step types, references, value types,
/// units and limits, and with `variables` the values given.
#[wasm_bindgen]
pub fn validate_recipe(recipe: JsValue, variables: JsValue) -> Result<JsValue, JsValue> {
    let variables = json_in(&variables, "variables")?;
    let report = document_svg::sdk::recipe::json::validate(
        &json_in(&recipe, "recipe")?,
        (!variables.is_null()).then_some(&variables),
    );
    json_out(&report)
}

fn optional(value: serde_json::Value) -> Option<serde_json::Value> {
    (!value.is_null()).then_some(value)
}

/// Plan an inspection recipe on documents indexed with `index_document`
/// (one, or an object of role to document). Changes nothing.
#[wasm_bindgen]
pub fn plan_recipe(
    recipe: JsValue,
    documents: JsValue,
    options: JsValue,
) -> Result<JsValue, JsValue> {
    let options = optional(json_in(&options, "options")?);
    let run = document_svg::sdk::recipe::json::plan(
        &json_in(&recipe, "recipe")?,
        &json_in(&documents, "documents")?,
        options.as_ref(),
    )
    .map_err(sdk_error)?;
    json_out(&run)
}

/// `plan_recipe`, and what applying the run to `options.annotations` would
/// change: `{run, dryRun}`.
#[wasm_bindgen]
pub fn dry_run_recipe(
    recipe: JsValue,
    documents: JsValue,
    options: JsValue,
) -> Result<JsValue, JsValue> {
    let options = optional(json_in(&options, "options")?);
    let result = document_svg::sdk::recipe::json::dry_run(
        &json_in(&recipe, "recipe")?,
        &json_in(&documents, "documents")?,
        options.as_ref(),
    )
    .map_err(sdk_error)?;
    json_out(&result)
}

/// Apply a planned run to a sidecar, each operation once, after checking
/// the revisions the plan read: `{annotations, report}`.
#[wasm_bindgen]
pub fn apply_recipe(
    run: JsValue,
    annotations: JsValue,
    documents: JsValue,
    policy: JsValue,
) -> Result<JsValue, JsValue> {
    let policy = optional(json_in(&policy, "policy")?);
    let result = document_svg::sdk::recipe::json::apply(
        &json_in(&run, "run")?,
        &json_in(&annotations, "annotations")?,
        &json_in(&documents, "documents")?,
        policy.as_ref(),
    )
    .map_err(sdk_error)?;
    json_out(&result)
}

/// Plan a stored run again from what it recorded and compare.
#[wasm_bindgen]
pub fn replay_recipe(
    run: JsValue,
    recipe: JsValue,
    documents: JsValue,
) -> Result<JsValue, JsValue> {
    let result = document_svg::sdk::recipe::json::replay(
        &json_in(&run, "run")?,
        &json_in(&recipe, "recipe")?,
        &json_in(&documents, "documents")?,
    )
    .map_err(sdk_error)?;
    json_out(&result)
}

/// A recipe package for sharing, without its demonstration logs unless
/// `include_demonstrations`.
#[wasm_bindgen]
pub fn export_recipe(
    recipe_package: JsValue,
    include_demonstrations: Option<bool>,
) -> Result<JsValue, JsValue> {
    let result = document_svg::sdk::recipe::json::export(
        &json_in(&recipe_package, "package")?,
        include_demonstrations.unwrap_or(false),
    )
    .map_err(sdk_error)?;
    json_out(&result)
}

/// Completion rate, unresolved targets, wrong targets and correction steps
/// over runs.
#[wasm_bindgen]
pub fn recipe_metrics(runs: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    let options = optional(json_in(&options, "options")?);
    let result =
        document_svg::sdk::recipe::json::metrics(&json_in(&runs, "runs")?, options.as_ref())
            .map_err(sdk_error)?;
    json_out(&result)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowserComposition {
    ok: bool,
    /// The spec as drawn, after the changes, as JSON text.
    #[serde(skip_serializing_if = "Option::is_none")]
    spec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    svg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sidecar: Option<document_svg::visual_spec::Sidecar>,
    diagnostics: Vec<document_svg::visual_spec::Diagnostic>,
    placeholders: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timings: Option<document_svg::visual_spec::ComposeTimings>,
    /// SVG and the sidecar are drawn here; PNG, PDF and PPTX are reported
    /// as native-only capabilities.
    capabilities: Vec<document_svg::visual_spec::Capability>,
}

fn rejected(diagnostics: Vec<document_svg::visual_spec::Diagnostic>) -> BrowserComposition {
    BrowserComposition {
        ok: false,
        spec: None,
        svg: None,
        sidecar: None,
        diagnostics,
        placeholders: Vec::new(),
        timings: None,
        capabilities: document_svg::visual_spec::capabilities(),
    }
}

/// Check, lay out and draw a visual spec (JSON text) as SVG with its
/// sidecar, for a browser preview. `options.changes` is a JSON array of
/// changes applied first; `options.allowMissingAssets` draws placeholders for
/// pictures that cannot be loaded. Pictures must be `data:` URIs here: the
/// browser build reads no files and fetches nothing. A spec with errors comes
/// back with `ok: false` and its diagnostics rather than as an exception.
#[wasm_bindgen]
pub fn compose_visual_spec(spec_json: &str, options: JsValue) -> Result<JsValue, JsValue> {
    use document_svg::visual_spec::{
        ComposeOptions, InlineAssetsOnly, apply_changes, compose, parse_changes, parse_spec,
    };
    console_error_panic_hook::set_once();
    let changes_json = if options.is_undefined() || options.is_null() {
        None
    } else {
        let value = js_sys::Reflect::get(&options, &JsValue::from_str("changes"))?;
        if value.is_undefined() || value.is_null() {
            None
        } else {
            Some(
                value
                    .as_string()
                    .ok_or_else(|| JsValue::from_str("changes must be a JSON string"))?,
            )
        }
    };
    let compose_options = ComposeOptions {
        allow_missing_assets: option_bool(&options, "allowMissingAssets", false)?,
        include_metadata: option_bool(&options, "includeMetadata", true)?,
        precision: usize::try_from(option_limit(&options, "precision", 3, 12)?)
            .map_err(|_| JsValue::from_str("precision is outside this browser's integer range"))?,
    };
    let spec = match parse_spec(spec_json) {
        Ok(spec) => spec,
        Err(diagnostics) => return serialize_json(&rejected(diagnostics)),
    };
    let spec = match changes_json {
        None => spec,
        Some(text) => match parse_changes(&text).and_then(|changes| apply_changes(&spec, &changes))
        {
            Ok(spec) => spec,
            Err(diagnostics) => return serialize_json(&rejected(diagnostics)),
        },
    };
    let result = match compose(&spec, &InlineAssetsOnly, &compose_options) {
        Ok(composition) => BrowserComposition {
            ok: true,
            spec: composition.spec.to_json().ok(),
            svg: Some(composition.svg),
            sidecar: Some(composition.sidecar),
            diagnostics: composition.diagnostics,
            placeholders: composition.placeholders,
            timings: Some(composition.timings),
            capabilities: document_svg::visual_spec::capabilities(),
        },
        Err(rejection) => rejected(rejection.diagnostics),
    };
    serialize_json(&result)
}

/// The JSON Schema of visual spec version 1.0, as text.
#[wasm_bindgen]
pub fn visual_spec_schema() -> String {
    document_svg::visual_spec::SCHEMA.to_owned()
}

#[derive(Serialize)]
struct BrowserWorkspaceResult {
    ok: bool,
    /// The workspace after the call, as JSON text, when it was applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    applied: Option<document_svg::workspace::Applied>,
    /// Why nothing was changed: a conflict or the findings.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<document_svg::workspace::ApplyError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

fn workspace_findings(
    diagnostics: Vec<document_svg::visual_spec::Diagnostic>,
) -> BrowserWorkspaceResult {
    let error = document_svg::workspace::ApplyError::Rejected { diagnostics };
    BrowserWorkspaceResult {
        ok: false,
        workspace: None,
        applied: None,
        message: Some(error.to_string()),
        error: Some(error),
    }
}

/// Apply one call (`{expected_revision, units, actor, ops}` as JSON text)
/// to a visual workspace (JSON text), as `docsvg workspace apply` does. A
/// person's change in the browser is a call with `actor: "manual"`; a call
/// made on an older revision comes back with `ok: false` and the conflict,
/// and nothing changes. On success `workspace` is the new document.
#[wasm_bindgen]
pub fn workspace_apply(workspace_json: &str, call_json: &str) -> Result<JsValue, JsValue> {
    use document_svg::workspace::{parse_request, parse_workspace};
    console_error_panic_hook::set_once();
    let workspace = match parse_workspace(workspace_json) {
        Ok(workspace) => workspace,
        Err(diagnostics) => return serialize_json(&workspace_findings(diagnostics)),
    };
    let request = match parse_request(call_json) {
        Ok(request) => request,
        Err(diagnostics) => return serialize_json(&workspace_findings(diagnostics)),
    };
    let result = match workspace.apply(&request) {
        Ok(applied) => BrowserWorkspaceResult {
            ok: true,
            workspace: Some(
                applied
                    .workspace
                    .to_json()
                    .map_err(|error| JsValue::from_str(&error.to_string()))?,
            ),
            applied: Some(applied),
            error: None,
            message: None,
        },
        Err(error) => BrowserWorkspaceResult {
            ok: false,
            workspace: None,
            applied: None,
            message: Some(error.to_string()),
            error: Some(error),
        },
    };
    serialize_json(&result)
}

/// Answer geometry queries (a JSON array of `{query: ...}`) about a visual
/// workspace. Each answer says whether it is exact, approximate or unknown.
#[wasm_bindgen]
pub fn workspace_query(workspace_json: &str, queries_json: &str) -> Result<JsValue, JsValue> {
    use document_svg::workspace::{parse_queries, parse_workspace};
    console_error_panic_hook::set_once();
    let answers = parse_workspace(workspace_json)
        .and_then(|workspace| {
            parse_queries(queries_json).and_then(|queries| workspace.query(&queries))
        })
        .map_err(|diagnostics| {
            JsValue::from_str(
                &document_svg::workspace::ApplyError::Rejected { diagnostics }.to_string(),
            )
        })?;
    serialize_json(&answers)
}

/// Draw a visual workspace as SVG with its element list and task report.
/// Options: `region` ({x, y, width, height} in the scene's units),
/// `image` and `structure` (booleans, default true), `limit`.
#[wasm_bindgen]
pub fn workspace_render(workspace_json: &str, options: JsValue) -> Result<JsValue, JsValue> {
    use document_svg::workspace::{
        DEFAULT_ELEMENT_LIMIT, MAX_ELEMENT_LIMIT, RenderOptions, parse_workspace, render,
    };
    console_error_panic_hook::set_once();
    let region = if options.is_undefined() || options.is_null() {
        None
    } else {
        let value = js_sys::Reflect::get(&options, &JsValue::from_str("region"))?;
        if value.is_undefined() || value.is_null() {
            None
        } else {
            let number = |name: &str| -> Result<f64, JsValue> {
                js_sys::Reflect::get(&value, &JsValue::from_str(name))?
                    .as_f64()
                    .ok_or_else(|| JsValue::from_str("region is {x, y, width, height}"))
            };
            Some(document_svg::visual_spec::Frame {
                x: number("x")?,
                y: number("y")?,
                width: number("width")?,
                height: number("height")?,
            })
        }
    };
    let render_options = RenderOptions {
        region,
        image: option_bool(&options, "image", true)?,
        structure: option_bool(&options, "structure", true)?,
        limit: usize::try_from(option_limit(
            &options,
            "limit",
            DEFAULT_ELEMENT_LIMIT as u64,
            MAX_ELEMENT_LIMIT as u64,
        )?)
        .map_err(|_| JsValue::from_str("limit is outside this browser's integer range"))?,
        ..RenderOptions::default()
    };
    let view = parse_workspace(workspace_json)
        .and_then(|workspace| render(&workspace, &render_options))
        .map_err(|diagnostics| {
            JsValue::from_str(
                &document_svg::workspace::ApplyError::Rejected { diagnostics }.to_string(),
            )
        })?;
    serialize_json(&view)
}

/// Apply a workspace's log again to its base and report whether it gives
/// the same scene and SVG.
#[wasm_bindgen]
pub fn workspace_replay(workspace_json: &str) -> Result<JsValue, JsValue> {
    console_error_panic_hook::set_once();
    let workspace =
        document_svg::workspace::parse_workspace(workspace_json).map_err(|diagnostics| {
            JsValue::from_str(
                &document_svg::workspace::ApplyError::Rejected { diagnostics }.to_string(),
            )
        })?;
    serialize_json(&document_svg::workspace::replay(&workspace))
}

/// The JSON Schema of visual workspace version 1.0, as text.
#[wasm_bindgen]
pub fn workspace_schema() -> String {
    document_svg::workspace::SCHEMA.to_owned()
}

fn camel_case_keys(value: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| {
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
                    (out, camel_case_keys(value))
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(camel_case_keys).collect()),
        other => other,
    }
}

/// What the browser build can do: `convert_document` reads PDF, OOXML and
/// Flat OPC from memory, `transform_svg` tidies SVG, and every native-only
/// operation is listed as unsupported with the reason and the runtimes that
/// offer it. Keys are camelCase.
#[wasm_bindgen]
pub fn capabilities() -> Result<JsValue, JsValue> {
    serialize_camel_case(&document_svg::capabilities::capabilities_for_package(
        document_svg::capabilities::Runtime::Wasm,
        PACKAGE_NAME,
        env!("CARGO_PKG_VERSION"),
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BuildInfo {
    package_name: &'static str,
    package_version: &'static str,
    core_version: &'static str,
    build_revision: &'static str,
    schema_version: &'static str,
}

/// Versions of this module and the core it was built from, for the glue and
/// the viewer to check they belong together.
#[wasm_bindgen]
pub fn build_info() -> Result<JsValue, JsValue> {
    serialize(&BuildInfo {
        package_name: PACKAGE_NAME,
        package_version: env!("CARGO_PKG_VERSION"),
        core_version: document_svg::capabilities::capabilities(
            document_svg::capabilities::Runtime::Wasm,
        )
        .core
        .version,
        build_revision: document_svg::capabilities::build_revision(),
        schema_version: document_svg::capabilities::SCHEMA_VERSION,
    })
}

/// Tidy an SVG string as `docsvg transform` does: minify, round
/// coordinates, recolour, make it scale, drop metadata, clean paths and
/// empty groups, or move repeated attributes into classes. Options use the
/// Node.js names (`minify`, `monochrome`, `responsive`, `precision`,
/// `removeMetadata`, `cleanPaths`, `stripEmptyGroups`, `styleClasses`).
/// A document's identities: source, rendition and display revision. The
/// display revision is the hash of the layout; zoom, device pixel ratio and
/// turning the page do not change it.
#[wasm_bindgen]
pub fn session_identity(document: JsValue) -> Result<JsValue, JsValue> {
    let identity = document_svg::sdk::json::session_identity(&json_in(&document, "document")?)
        .map_err(sdk_error)?;
    json_out(&identity)
}

/// Open a document from `index_document_bytes` for a host page: `options`
/// is `{ sessionId, permissions: { level, pages?, outputs? }, createdAt?,
/// expiresAt?, runtime?, annotations? }`. The page keeps the returned
/// session and stores it where it keeps annotations; nothing is sent
/// anywhere.
#[wasm_bindgen]
pub fn open_session(document: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
    let session = document_svg::sdk::json::open_session(
        &json_in(&document, "document")?,
        &json_in(&options, "options")?,
        document_svg::capabilities::Runtime::Wasm,
    )
    .map_err(sdk_error)?;
    json_out(&session)
}

/// Apply one command: `{ session, outcome }`. A refused command is an
/// outcome with a code, not an exception.
#[wasm_bindgen]
pub fn apply_session_command(
    session: JsValue,
    command: JsValue,
    document: JsValue,
) -> Result<JsValue, JsValue> {
    let document = json_in(&document, "document")?;
    let result = document_svg::sdk::json::apply_session(
        &json_in(&session, "session")?,
        &json_in(&command, "command")?,
        Some(&document).filter(|value| !value.is_null()),
    )
    .map_err(sdk_error)?;
    json_out(&result)
}

/// Apply commands in order: `{ session, outcomes }`.
#[wasm_bindgen]
pub fn replay_session(
    session: JsValue,
    commands: JsValue,
    document: JsValue,
) -> Result<JsValue, JsValue> {
    let document = json_in(&document, "document")?;
    let result = document_svg::sdk::json::replay_session(
        &json_in(&session, "session")?,
        &json_in(&commands, "commands")?,
        Some(&document).filter(|value| !value.is_null()),
    )
    .map_err(sdk_error)?;
    json_out(&result)
}

/// Re-create a session on a document: `{ session, report }`. Decisions made
/// on another display are kept and listed for re-specifying, never applied.
#[wasm_bindgen]
pub fn reopen_session(
    previous: JsValue,
    document: JsValue,
    options: JsValue,
) -> Result<JsValue, JsValue> {
    let result = document_svg::sdk::json::reopen_session(
        &json_in(&previous, "previous")?,
        &json_in(&document, "document")?,
        &json_in(&options, "options")?,
        document_svg::capabilities::Runtime::Wasm,
    )
    .map_err(sdk_error)?;
    json_out(&result)
}

/// Check a session, command, list of commands or event.
#[wasm_bindgen]
pub fn validate_session(
    value: JsValue,
    kind: Option<String>,
    document: JsValue,
) -> Result<JsValue, JsValue> {
    let document = json_in(&document, "document")?;
    let report = document_svg::sdk::json::validate_session(
        &json_in(&value, "value")?,
        kind.as_deref(),
        Some(&document).filter(|value| !value.is_null()),
    )
    .map_err(sdk_error)?;
    json_out(&report)
}

#[wasm_bindgen]
pub fn transform_svg(svg: &str, options: JsValue) -> Result<String, JsValue> {
    console_error_panic_hook::set_once();
    let precision = if options.is_undefined() || options.is_null() {
        None
    } else {
        let value = js_sys::Reflect::get(&options, &JsValue::from_str("precision"))?;
        if value.is_undefined() || value.is_null() {
            None
        } else {
            let digits = value
                .as_f64()
                .filter(|number| (0.0..=12.0).contains(number) && number.fract() == 0.0)
                .ok_or_else(|| JsValue::from_str("precision must be an integer from 0 to 12"))?;
            Some(digits as usize)
        }
    };
    let monochrome = if options.is_undefined() || options.is_null() {
        None
    } else {
        js_sys::Reflect::get(&options, &JsValue::from_str("monochrome"))?.as_string()
    };
    let transform = document_svg::TransformOptions {
        minify: option_bool(&options, "minify", false)?,
        monochrome,
        responsive: option_bool(&options, "responsive", false)?,
        precision,
        remove_metadata: option_bool(&options, "removeMetadata", false)?,
        clean_paths: option_bool(&options, "cleanPaths", false)?,
        strip_empty_groups: option_bool(&options, "stripEmptyGroups", false)?,
        style_classes: option_bool(&options, "styleClasses", false)?,
    };
    let output = document_svg::transform_svg(svg.as_bytes(), &transform)
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    String::from_utf8(output)
        .map_err(|error| JsValue::from_str(&format!("transformed SVG is not UTF-8: {error}")))
}
