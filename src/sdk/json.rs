//! The SDK with JSON in and JSON out, for the Node.js and WebAssembly
//! bindings and any other host that passes values as JSON.
//!
//! A *document* here is what [`document_value`] returns:
//! `{"manifest": DocumentManifest, "pages": [{"elements": ElementIndex,
//! "svg": "..."?}]}`. Errors are messages, ready to throw.

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::annotation::{Annotation, AnnotationSet};
use super::export::ExportFormat;
use super::geometry::{CoordinateSpace, Viewport, apply, page_to_space, space_to_page};
use super::manifest::{DocumentManifest, ElementIndex, IndexedDocument};
use super::overlay::OverlayOptions;
use super::resolve::HitTestOptions;

/// A document as the bindings pass it.
#[derive(Clone, Debug, Deserialize)]
pub struct DocumentValue {
    pub manifest: DocumentManifest,
    #[serde(default)]
    pub pages: Vec<PageValue>,
}

/// One page of a [`DocumentValue`].
#[derive(Clone, Debug, Deserialize)]
pub struct PageValue {
    pub elements: ElementIndex,
    #[serde(default)]
    pub svg: Option<String>,
}

impl DocumentValue {
    fn indexes(&self) -> Vec<ElementIndex> {
        self.pages
            .iter()
            .map(|page| page.elements.clone())
            .collect()
    }

    fn page(&self, page_id: &str) -> Result<(&super::manifest::PageManifest, &PageValue), String> {
        let manifest = self
            .manifest
            .page(page_id)
            .ok_or_else(|| format!("the document has no page {page_id}"))?;
        let page = self
            .pages
            .iter()
            .find(|page| page.elements.page_id == page_id)
            .ok_or_else(|| format!("no element index for {page_id}"))?;
        Ok((manifest, page))
    }
}

/// An indexed document as one JSON value.
#[must_use]
pub fn document_value(document: &IndexedDocument) -> Value {
    json!({
        "manifest": document.manifest,
        "pages": document.pages.iter().map(|page| {
            let mut value = json!({"elements": page.elements});
            if let Some(svg) = &page.svg {
                value["svg"] = json!(svg);
            }
            value
        }).collect::<Vec<_>>(),
    })
}

fn parse<T: DeserializeOwned>(value: &Value, what: &str) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|error| format!("{what}: {error}"))
}

fn to_value(value: &impl serde::Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

/// [`super::validate`]: the sidecar against the schema and, with a
/// document, against its pages and elements.
///
/// # Errors
///
/// When `document` is given and is not a document.
pub fn validate(sidecar: &Value, document: Option<&Value>) -> Result<Value, String> {
    let document: Option<DocumentValue> = document
        .filter(|value| !value.is_null())
        .map(|value| parse(value, "document"))
        .transpose()?;
    let indexes = document
        .as_ref()
        .map(DocumentValue::indexes)
        .unwrap_or_default();
    to_value(&super::validate(
        sidecar,
        document.as_ref().map(|document| &document.manifest),
        &indexes,
    ))
}

/// [`super::resolve_all`].
///
/// # Errors
///
/// When the sidecar or the document does not parse.
pub fn resolve(sidecar: &Value, document: &Value) -> Result<Value, String> {
    let set: AnnotationSet = parse(sidecar, "annotations")?;
    let document: DocumentValue = parse(document, "document")?;
    to_value(&super::resolve_all(
        &set,
        &document.manifest,
        &document.indexes(),
    ))
}

/// [`super::hit_test`] at a point given in `space` (default page points).
///
/// # Errors
///
/// When the document, page, space or viewport is wrong.
pub fn hit_test(
    document: &Value,
    page_id: &str,
    point: [f64; 2],
    space: Option<&str>,
    viewport: Option<&Value>,
    include_groups: bool,
) -> Result<Value, String> {
    let document: DocumentValue = parse(document, "document")?;
    let (manifest, page) = document.page(page_id)?;
    let at = map(
        manifest,
        point,
        space.unwrap_or("page-pt"),
        "page-pt",
        viewport,
    )?;
    let hits = super::hit_test(
        &page.elements,
        at,
        &HitTestOptions {
            include_groups,
            ..HitTestOptions::default()
        },
    );
    Ok(json!({"page": page_id, "point": at, "hits": hits}))
}

/// A point of a page from one coordinate space to another.
///
/// # Errors
///
/// When the page, a space or the viewport is wrong.
pub fn map_point(
    document: &Value,
    page_id: &str,
    point: [f64; 2],
    from: &str,
    to: &str,
    viewport: Option<&Value>,
) -> Result<[f64; 2], String> {
    let document: DocumentValue = parse(document, "document")?;
    let (manifest, _) = document.page(page_id)?;
    map(manifest, point, from, to, viewport)
}

fn map(
    page: &super::manifest::PageManifest,
    point: [f64; 2],
    from: &str,
    to: &str,
    viewport: Option<&Value>,
) -> Result<[f64; 2], String> {
    let space = |name: &str| -> Result<CoordinateSpace, String> { parse(&json!(name), "space") };
    let viewport: Option<Viewport> = viewport
        .filter(|value| !value.is_null())
        .map(|value| parse(value, "viewport"))
        .transpose()?;
    let to_page = space_to_page(page, space(from)?, viewport.as_ref())?;
    let to_space = page_to_space(page, space(to)?, viewport.as_ref())?;
    Ok(apply(to_space, apply(to_page, point)))
}

/// An overlay SVG of one page's annotations; with `compose`, the page
/// (from the document's `svg`) under it.
///
/// # Errors
///
/// When a value does not parse, the page does not exist, or `compose` is
/// asked for a document indexed without its SVG.
pub fn render_overlay(
    document: &Value,
    page_id: &str,
    sidecar: &Value,
    compose: bool,
    labels: bool,
) -> Result<String, String> {
    let set: AnnotationSet = parse(sidecar, "annotations")?;
    let document: DocumentValue = parse(document, "document")?;
    let (manifest, page) = document.page(page_id)?;
    let resolutions = super::resolve_all(&set, &document.manifest, &document.indexes());
    let annotations: Vec<&Annotation> = set.annotations.iter().collect();
    let options = OverlayOptions {
        labels,
        ..OverlayOptions::default()
    };
    if compose {
        let svg = page
            .svg
            .as_deref()
            .ok_or("compose needs the page SVG: index the document with includeSvg")?;
        Ok(super::compose(
            manifest,
            svg.as_bytes(),
            &annotations,
            &resolutions,
            &options,
        ))
    } else {
        Ok(super::render_overlay(
            manifest,
            &annotations,
            &resolutions,
            &options,
        ))
    }
}

/// [`super::reanchor_all`] from the document `before` to `after`.
///
/// # Errors
///
/// When a value does not parse.
pub fn reanchor(sidecar: &Value, before: &Value, after: &Value) -> Result<Value, String> {
    let set: AnnotationSet = parse(sidecar, "annotations")?;
    let before: DocumentValue = parse(before, "before")?;
    let after: DocumentValue = parse(after, "after")?;
    to_value(&super::reanchor_all(
        &set,
        (&before.manifest, &before.indexes()),
        (&after.manifest, &after.indexes()),
    ))
}

/// [`super::export`] as `jsonl`, `w3c`, `coco` or `yolo`.
///
/// # Errors
///
/// When a value does not parse or the format is unknown.
pub fn export(sidecar: &Value, document: &Value, format: &str) -> Result<Value, String> {
    let format = ExportFormat::from_name(format)
        .ok_or_else(|| format!("format is one of {}", ExportFormat::NAMES.join(", ")))?;
    let set: AnnotationSet = parse(sidecar, "annotations")?;
    let document: DocumentValue = parse(document, "document")?;
    let resolutions = super::resolve_all(&set, &document.manifest, &document.indexes());
    to_value(&super::export(
        &set,
        &document.manifest,
        &resolutions,
        format,
    ))
}

/// [`super::merge_candidates`]: `{"annotations": sidecar, "report": ...}`.
///
/// # Errors
///
/// When a value does not parse, or the sidecar is no longer at
/// `expected_revision`.
pub fn merge(
    sidecar: &Value,
    candidates: &Value,
    expected_revision: Option<u64>,
) -> Result<Value, String> {
    let mut set: AnnotationSet = parse(sidecar, "annotations")?;
    let candidates: Vec<Annotation> = match candidates.get("annotations") {
        Some(list) => parse(list, "candidates")?,
        None => parse(candidates, "candidates")?,
    };
    let expected = expected_revision.unwrap_or(set.revision);
    let report = super::merge_candidates(&mut set, candidates, expected)
        .map_err(|error| error.to_string())?;
    Ok(json!({"annotations": set, "report": report}))
}

// ---------------------------------------------------------------------------
// Sessions (super::session), with the same JSON in every runtime.

/// What a host chooses when it opens a session, as JSON.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenValue {
    session_id: String,
    permissions: super::session::Permissions,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    expires_at: Option<String>,
    /// The runtime whose capabilities the session reports; default the
    /// caller's.
    #[serde(default)]
    runtime: Option<String>,
    #[serde(default)]
    annotations: Option<AnnotationSet>,
}

fn open_options(
    options: &Value,
    runtime: crate::capabilities::Runtime,
) -> Result<super::session::OpenOptions, String> {
    let options: OpenValue = parse(options, "options")?;
    let runtime = match options.runtime.as_deref() {
        Some(name) => crate::capabilities::Runtime::from_name(name).ok_or_else(|| {
            format!(
                "runtime is one of {}",
                crate::capabilities::Runtime::NAMES.join(", ")
            )
        })?,
        None => runtime,
    };
    Ok(super::session::OpenOptions {
        session_id: options.session_id,
        permissions: options.permissions,
        created_at: options.created_at,
        expires_at: options.expires_at,
        runtime,
        annotations: options.annotations,
    })
}

/// A document value (`{"manifest", "pages"}`) as a session uses it.
///
/// # Errors
///
/// When it is not a document or a page has no element index.
pub fn session_document(document: &Value) -> Result<super::session::SessionDocument, String> {
    let document: DocumentValue = parse(document, "document")?;
    let indexes = document.indexes();
    super::session::SessionDocument::new(document.manifest, indexes)
}

fn optional_document(
    document: Option<&Value>,
) -> Result<Option<super::session::SessionDocument>, String> {
    document
        .filter(|value| !value.is_null())
        .map(session_document)
        .transpose()
}

fn parse_session(session: &Value) -> Result<super::session::DocumentSession, String> {
    parse(session, "session")
}

/// The identities of a document: source, rendition and display revision.
///
/// # Errors
///
/// When it is not a document.
pub fn session_identity(document: &Value) -> Result<Value, String> {
    let document = session_document(document)?;
    let manifest = &document.manifest;
    Ok(json!({
        "documentId": manifest.document_id,
        "sourceSha256": manifest.source_sha256,
        "renditionId": manifest.rendition_id,
        "displayRevision": document.display_revision,
        "converter": {
            "name": manifest.converter.name,
            "version": manifest.converter.version,
            "optionsDigest": manifest.converter.options_digest,
        },
        "pages": manifest.pages.iter().map(|page| page.page_id.clone()).collect::<Vec<_>>(),
    }))
}

/// [`super::session::DocumentSession::open`].
///
/// # Errors
///
/// When a value does not parse or the options are refused.
pub fn open_session(
    document: &Value,
    options: &Value,
    runtime: crate::capabilities::Runtime,
) -> Result<Value, String> {
    let document = session_document(document)?;
    let session =
        super::session::DocumentSession::open(&document, open_options(options, runtime)?)?;
    to_value(&session)
}

/// [`super::session::DocumentSession::apply`]: `{"session", "outcome"}`. A
/// command that does not parse is an `invalid_command` outcome, not an
/// error.
///
/// # Errors
///
/// When the session or the document does not parse.
pub fn apply_session(
    session: &Value,
    command: &Value,
    document: Option<&Value>,
) -> Result<Value, String> {
    let mut session = parse_session(session)?;
    let document = optional_document(document)?;
    let outcome = session.apply_value(command, document.as_ref());
    Ok(json!({"session": to_value(&session)?, "outcome": to_value(&outcome)?}))
}

/// [`super::session::replay`]: `{"session", "outcomes"}`. `commands` is an
/// array, or an object with a `commands` array.
///
/// # Errors
///
/// When the session, the commands list or the document does not parse.
pub fn replay_session(
    session: &Value,
    commands: &Value,
    document: Option<&Value>,
) -> Result<Value, String> {
    let session = parse_session(session)?;
    let document = optional_document(document)?;
    let commands = commands
        .get("commands")
        .unwrap_or(commands)
        .as_array()
        .ok_or("commands are a JSON array")?;
    let (session, outcomes) = super::session::replay(&session, commands, document.as_ref());
    Ok(json!({"session": to_value(&session)?, "outcomes": to_value(&outcomes)?}))
}

/// [`super::session::DocumentSession::reopen`]: `{"session", "report"}`.
///
/// # Errors
///
/// When a value does not parse or the session cannot be re-created on the
/// document.
pub fn reopen_session(
    previous: &Value,
    document: &Value,
    options: &Value,
    runtime: crate::capabilities::Runtime,
) -> Result<Value, String> {
    let previous = parse_session(previous)?;
    let document = session_document(document)?;
    let (session, report) = previous.reopen(&document, open_options(options, runtime)?)?;
    Ok(json!({"session": to_value(&session)?, "report": to_value(&report)?}))
}

/// [`super::session::validate`].
///
/// # Errors
///
/// When the document does not parse.
pub fn validate_session(
    value: &Value,
    kind: Option<&str>,
    document: Option<&Value>,
) -> Result<Value, String> {
    let document = optional_document(document)?;
    to_value(&super::session::validate(value, kind, document.as_ref()))
}
