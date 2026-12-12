//! Editable layered design assets made from one picture, such as an image a
//! model generated: text, RGBA pictures and vector parts as separate layers
//! that can be moved, hidden, recoloured, re-worded, extracted on their own
//! and exported to SVG, PNG and Office.
//!
//! A [`LayerDocument`] (JSON, `schemas/layer-asset-1.0.schema.json`) lists the
//! layers in paint order with their ids, transforms, opacity, clips, masks and
//! text settings, and refers to RGBA pictures and SVG fragments by asset id.
//! It records the source picture by hash and size and never changes it; a
//! background a model painted in is an asset of its own with the painted
//! regions listed, and every layer says where it came from.
//!
//! Where the structure came from is kept apart, because it means different
//! things: a document that has its own groups (an SVG, or a PPTX page through
//! the converter) is imported with those groups as **source-derived**
//! structure ([`import_svg`]); the parts of a flat picture are **inferred** by
//! an adapter ([`adapter::LayerAdapter`]) — a model, matting and inpainting
//! pipeline that runs outside this crate, or the offline
//! [`adapter::FakeAdapter`]. Tracing pixels into outlines ([`Edit::Trace`],
//! through [`crate::vectorize`]) is a third, separate capability.
//!
//! The core checks what it is given ([`LayeredAsset::validate`]: undefined
//! assets, malformed or active SVG fragments and external references go
//! through the same checks as every other SVG this crate reads), composes it
//! ([`compose`]), draws it ([`render_png`], [`preview`]), edits it
//! ([`apply`]), extracts one part with everything it needs ([`extract`]) and
//! exports it ([`export`]). Every export says which layers stay pictures; a
//! PNG or RGBA picture placed in SVG is never reported as vectorized. Low
//! confidence text, fonts no installed face provides and inferred splits are
//! returned for review ([`review`]).

pub mod adapter;
mod compose;
mod edit;
mod evaluate;
mod export;
mod import;
mod model;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

pub use compose::{
    Composition, DrawnAs, LayerReport, Preview, compose, extract, preview, render_png,
};
pub use edit::{Edit, apply};
pub use evaluate::{Evaluation, LayerMatch, Separation, TextAccuracy, TextMatch, evaluate};
pub use export::{ExportFormat, ExportReport, export};
pub use import::{ImportSource, import_flat, import_svg};
pub use model::*;

/// The version of the layer asset format this module reads and writes.
pub const VERSION: &str = "1.0";
/// Where the JSON Schema of [`VERSION`] is published.
pub const SCHEMA_ID: &str =
    "https://ryusui-hiro.github.io/document-svg/schemas/layer-asset-1.0.schema.json";
/// The JSON Schema of [`VERSION`].
pub const SCHEMA: &str = include_str!("../../schemas/layer-asset-1.0.schema.json");

/// Text recognised with less confidence than this is returned for review.
pub const DEFAULT_REVIEW_THRESHOLD: f64 = 0.8;

/// Bounds on what one document may hold and draw.
#[derive(Clone, Debug)]
pub struct Limits {
    pub max_document_bytes: usize,
    pub max_layers: usize,
    pub max_depth: usize,
    pub max_asset_bytes: usize,
    pub max_total_asset_bytes: usize,
    /// The longest canvas side, in units.
    pub max_canvas_side: f64,
    /// The most pixels one drawing may have.
    pub max_render_pixels: u64,
    pub max_text_chars: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_document_bytes: 4 * 1024 * 1024,
            max_layers: 1_000,
            max_depth: 16,
            max_asset_bytes: 32 * 1024 * 1024,
            max_total_asset_bytes: 128 * 1024 * 1024,
            max_canvas_side: 16_384.0,
            max_render_pixels: 40_000_000,
            max_text_chars: 10_000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// One finding: a stable code, where (a JSON Pointer into the document) and
/// why.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Issue {
    pub severity: Severity,
    pub code: &'static str,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    pub message: String,
}

impl std::fmt::Display for Issue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let level = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        write!(
            formatter,
            "{level}: {} {}: {}",
            self.code,
            if self.path.is_empty() {
                "/"
            } else {
                &self.path
            },
            self.message
        )
    }
}

/// What [`LayeredAsset::validate`] found.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Validation {
    pub issues: Vec<Issue>,
}

impl Validation {
    /// No errors (warnings may remain).
    pub fn ok(&self) -> bool {
        !self.issues.iter().any(|i| i.severity == Severity::Error)
    }

    fn push(
        &mut self,
        severity: Severity,
        code: &'static str,
        path: impl Into<String>,
        layer: Option<&str>,
        message: impl Into<String>,
    ) {
        self.issues.push(Issue {
            severity,
            code,
            path: path.into(),
            layer: layer.map(str::to_string),
            message: message.into(),
        });
    }

    fn error(&mut self, code: &'static str, path: impl Into<String>, message: impl Into<String>) {
        self.push(Severity::Error, code, path, None, message);
    }

    fn warning(&mut self, code: &'static str, path: impl Into<String>, message: impl Into<String>) {
        self.push(Severity::Warning, code, path, None, message);
    }

    /// The first error, as one line.
    pub fn first_error(&self) -> Option<String> {
        self.issues
            .iter()
            .find(|i| i.severity == Severity::Error)
            .map(ToString::to_string)
    }
}

/// An asset's bytes and what was read from them.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedAsset {
    pub kind: AssetKind,
    pub media_type: &'static str,
    pub bytes: Vec<u8>,
    /// Pixels for a raster, the viewBox size for SVG.
    pub width: f64,
    pub height: f64,
    /// The SVG's viewBox origin; zero for a raster.
    pub origin: (f64, f64),
    /// A raster that has an alpha channel with transparent pixels.
    pub transparent: bool,
    /// An SVG fragment that places pictures (`<image>`).
    pub has_images: bool,
    pub sha256: String,
}

/// A layer document with its assets read and, when it could be found, its
/// source picture.
#[derive(Clone, Debug)]
pub struct LayeredAsset {
    pub document: LayerDocument,
    pub assets: BTreeMap<String, LoadedAsset>,
    /// The source picture's bytes, read only to compare and preview.
    pub source: Option<Vec<u8>>,
    /// The folder relative asset paths are read from.
    pub base: Option<PathBuf>,
    load_issues: Vec<Issue>,
}

/// Where relative asset paths are read from.
pub trait AssetFiles {
    /// The bytes at `href`, a relative path, or why there are none.
    fn read(&self, href: &str, limit: usize) -> Result<Vec<u8>, String>;
}

/// Asset paths relative to a folder, which they may not leave.
pub struct Folder<'a>(pub &'a Path);

impl AssetFiles for Folder<'_> {
    fn read(&self, href: &str, limit: usize) -> Result<Vec<u8>, String> {
        let path = crate::local_resource::resolve_relative_file(self.0, href)
            .ok_or_else(|| format!("{href} is not a file inside {}", self.0.display()))?;
        read_bounded(&path, limit)
    }
}

/// Assets given in memory by their href; nothing is read from disk.
pub struct InMemory<'a>(pub &'a BTreeMap<String, Vec<u8>>);

impl AssetFiles for InMemory<'_> {
    fn read(&self, href: &str, limit: usize) -> Result<Vec<u8>, String> {
        let bytes = self
            .0
            .get(href)
            .ok_or_else(|| format!("{href} was not given"))?;
        if bytes.len() > limit {
            return Err(format!("{href} is more than {limit} bytes"));
        }
        Ok(bytes.clone())
    }
}

/// The bytes of `path`, refused past `limit`.
pub fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() > limit {
        return Err(format!("{} is more than {limit} bytes", path.display()));
    }
    Ok(bytes)
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Is `href` a reference this format refuses to follow: a URL, an absolute
/// path or one that climbs out of the document's folder?
fn is_external(href: &str) -> bool {
    let lower = href.trim().to_ascii_lowercase();
    !lower.starts_with("data:")
        && (lower.contains("://")
            || lower.starts_with("//")
            || lower.starts_with('/')
            || lower.starts_with('\\')
            || lower.contains(':')
            || href.split(['/', '\\']).any(|part| part == ".."))
}

fn decode_data_uri(href: &str, limit: usize) -> Result<Vec<u8>, String> {
    use base64::Engine;
    let (header, payload) = href.split_once(',').ok_or("the data: URI has no comma")?;
    if !header.to_ascii_lowercase().ends_with(";base64") {
        return Err("only base64 data: URIs are read".into());
    }
    if payload.len() > limit / 3 * 4 + 4 {
        return Err(format!("the data: URI holds more than {limit} bytes"));
    }
    let compact: String = payload
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(compact)
        .map_err(|e| format!("the data: URI is not valid base64: {e}"))
}

/// Read and check an asset's bytes.
fn understand(kind: AssetKind, bytes: Vec<u8>) -> Result<LoadedAsset, (&'static str, String)> {
    let sha256 = sha256_hex(&bytes);
    match kind {
        AssetKind::Raster => {
            let media_type = match crate::ooxml::sniff_image_mime(&bytes) {
                Some(kind @ ("image/png" | "image/jpeg")) => kind,
                Some(other) => {
                    return Err((
                        "asset-kind",
                        format!("a raster asset is PNG or JPEG, not {other}"),
                    ));
                }
                None if compose::looks_like_svg(&bytes) => {
                    return Err((
                        "asset-kind",
                        "this is SVG; give it kind \"svg\" to draw it as vector art".into(),
                    ));
                }
                None => return Err(("asset-kind", "it is not a PNG or JPEG picture".into())),
            };
            let image =
                crate::similarity::decode_reference(&bytes).map_err(|e| ("asset-unreadable", e))?;
            let transparent = image.pixels().any(|p| p[3] < 255);
            Ok(LoadedAsset {
                kind,
                media_type,
                width: f64::from(image.width()),
                height: f64::from(image.height()),
                origin: (0.0, 0.0),
                transparent,
                has_images: false,
                bytes,
                sha256,
            })
        }
        AssetKind::Svg => {
            if crate::ooxml::sniff_image_mime(&bytes).is_some() {
                return Err((
                    "asset-kind",
                    "this is a picture; give it kind \"raster\"".into(),
                ));
            }
            let info = compose::FragmentInfo::read(&bytes)?;
            Ok(LoadedAsset {
                kind,
                media_type: "image/svg+xml",
                width: info.view_box[2],
                height: info.view_box[3],
                origin: (info.view_box[0], info.view_box[1]),
                transparent: true,
                has_images: info.has_images,
                bytes,
                sha256,
            })
        }
    }
}

fn is_valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

pub(crate) fn parse_color(value: &str) -> Option<svgtypes::Color> {
    use std::str::FromStr;
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("none") {
        return None;
    }
    svgtypes::Color::from_str(value).ok()
}

fn is_paint(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("none") || parse_color(value).is_some()
}

impl LayeredAsset {
    /// Read a layer document and its assets from `path`; relative asset
    /// paths are read from its folder. Problems with the assets are kept for
    /// [`Self::validate`]; only a document that is not JSON of this format is
    /// an error here.
    pub fn open(path: &Path, limits: &Limits) -> crate::Result<Self> {
        let bytes =
            read_bounded(path, limits.max_document_bytes).map_err(crate::Error::InvalidInput)?;
        let text = String::from_utf8(bytes)
            .map_err(|_| crate::Error::InvalidInput("the document is not UTF-8".into()))?;
        let document = LayerDocument::from_json(&text)?;
        let base = path
            .parent()
            .map(|p| {
                if p.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    p.to_path_buf()
                }
            })
            .unwrap_or_else(|| PathBuf::from("."));
        let mut asset = Self::load(document, &Folder(&base), limits);
        asset.base = Some(base);
        Ok(asset)
    }

    /// Read the assets of `document` through `files` (data: URIs are read
    /// directly).
    pub fn load(document: LayerDocument, files: &dyn AssetFiles, limits: &Limits) -> Self {
        let mut issues = Validation::default();
        let mut assets = BTreeMap::new();
        let mut total = 0usize;
        for (id, entry) in &document.assets {
            let pointer = format!("/assets/{}", pointer_escape(id));
            let href = entry.href.trim();
            if is_external(href) {
                issues.error(
                    "external-reference",
                    format!("{pointer}/href"),
                    format!(
                        "asset {id} refers to {href}; only files inside the document's folder and data: URIs are read, and nothing is fetched"
                    ),
                );
                continue;
            }
            let read = if href.to_ascii_lowercase().starts_with("data:") {
                decode_data_uri(href, limits.max_asset_bytes)
            } else {
                files.read(href, limits.max_asset_bytes)
            };
            let bytes = match read {
                Ok(bytes) => bytes,
                Err(why) => {
                    issues.error(
                        "asset-unreadable",
                        format!("{pointer}/href"),
                        format!("asset {id} cannot be read: {why}"),
                    );
                    continue;
                }
            };
            total += bytes.len();
            if total > limits.max_total_asset_bytes {
                issues.error(
                    "limit",
                    pointer.clone(),
                    format!(
                        "the assets hold more than {} bytes",
                        limits.max_total_asset_bytes
                    ),
                );
                break;
            }
            match understand(entry.kind, bytes) {
                Ok(loaded) => {
                    assets.insert(id.clone(), loaded);
                }
                Err((code, why)) => issues.error(code, pointer, format!("asset {id}: {why}")),
            }
        }
        let mut source = None;
        if let Some(entry) = &document.source
            && let Some(href) = entry.href.as_deref()
        {
            if is_external(href) {
                issues.error(
                    "external-reference",
                    "/source/href",
                    format!("the source {href} is outside the document's folder or remote"),
                );
            } else {
                let read = if href.to_ascii_lowercase().starts_with("data:") {
                    decode_data_uri(href, limits.max_asset_bytes)
                } else {
                    files.read(href, limits.max_asset_bytes)
                };
                match read {
                    Ok(bytes) => source = Some(bytes),
                    Err(why) => issues.warning(
                        "source-missing",
                        "/source/href",
                        format!(
                            "the source picture cannot be read ({why}); previews show the layers alone"
                        ),
                    ),
                }
            }
        }
        Self {
            document,
            assets,
            source,
            base: None,
            load_issues: issues.issues,
        }
    }

    /// Wrap a document and assets already in memory.
    pub fn from_parts(
        document: LayerDocument,
        assets: BTreeMap<String, LoadedAsset>,
        source: Option<Vec<u8>>,
    ) -> Self {
        Self {
            document,
            assets,
            source,
            base: None,
            load_issues: Vec::new(),
        }
    }

    /// Read the bytes of an asset not yet loaded (an adapter's output).
    pub fn understand_asset(kind: AssetKind, bytes: Vec<u8>) -> crate::Result<LoadedAsset> {
        understand(kind, bytes).map_err(|(_, why)| crate::Error::InvalidInput(why))
    }

    /// Check the document against its assets and the limits.
    pub fn validate(&self, limits: &Limits) -> Validation {
        let mut report = Validation {
            issues: self.load_issues.clone(),
        };
        let document = &self.document;
        if document.layer_asset != VERSION {
            report.error(
                "version",
                "/layerAsset",
                format!(
                    "version {:?} is not supported; this reader reads {VERSION}",
                    document.layer_asset
                ),
            );
        }
        let canvas = &document.canvas;
        if !(canvas.width.is_finite()
            && canvas.height.is_finite()
            && canvas.width > 0.0
            && canvas.height > 0.0)
        {
            report.error(
                "canvas",
                "/canvas",
                "the canvas needs a finite width and height above 0",
            );
        } else if canvas.width.max(canvas.height) > limits.max_canvas_side {
            report.error(
                "limit",
                "/canvas",
                format!(
                    "the canvas is larger than {} units on a side",
                    limits.max_canvas_side
                ),
            );
        }
        if let Some(background) = &canvas.background
            && parse_color(background).is_none()
        {
            report.error(
                "invalid-color",
                "/canvas/background",
                format!("{background:?} is not a colour"),
            );
        }
        // The source is read, never written: an asset may share its path
        // only as the unchanged source itself.
        if let Some(source) = &document.source {
            if let Some(bytes) = &self.source {
                let actual = sha256_hex(bytes);
                if actual != source.sha256 {
                    report.error(
                        "source-hash",
                        "/source/sha256",
                        format!(
                            "the source picture's SHA-256 is {actual}, not {}; it is not the picture these layers were made from",
                            source.sha256
                        ),
                    );
                }
            }
            for (id, entry) in &document.assets {
                let pointer = format!("/assets/{}", pointer_escape(id));
                let same_path = source
                    .href
                    .as_deref()
                    .is_some_and(|href| same_href(href, &entry.href));
                let same_bytes = self
                    .assets
                    .get(id)
                    .is_some_and(|a| a.sha256 == source.sha256);
                if entry.role == AssetRole::Source && !same_bytes && self.assets.contains_key(id) {
                    report.error(
                        "source-modified",
                        pointer,
                        format!(
                            "asset {id} has role source but is not the source picture; a changed copy is a derived, matte or inpainted asset of its own"
                        ),
                    );
                } else if entry.role != AssetRole::Source && (same_path || same_bytes) {
                    report.error(
                        "source-modified",
                        pointer,
                        format!(
                            "asset {id} is the source picture but has role {:?}; inpainted backgrounds and mattes are separate files, and the source is never changed",
                            entry.role
                        ),
                    );
                }
            }
        }
        for (id, entry) in &document.assets {
            let pointer = format!("/assets/{}", pointer_escape(id));
            if !is_valid_id(id) {
                report.error(
                    "invalid-id",
                    pointer.clone(),
                    format!("asset id {id:?} must start with a letter or _ and hold only letters, digits, _, . and -"),
                );
            }
            if let (Some(expected), Some(loaded)) = (&entry.sha256, self.assets.get(id))
                && *expected != loaded.sha256
            {
                report.error(
                    "asset-hash",
                    format!("{pointer}/sha256"),
                    format!("asset {id} has SHA-256 {}, not {expected}", loaded.sha256),
                );
            }
            if !entry.generated_regions.is_empty() && !entry.role.is_generated() {
                report.warning(
                    "generated-regions",
                    format!("{pointer}/generatedRegions"),
                    format!(
                        "asset {id} lists painted-in regions but its role is {:?}; such an asset is inpainted or generated",
                        entry.role
                    ),
                );
            }
            if entry.role == AssetRole::Inpainted && entry.generated_regions.is_empty() {
                report.warning(
                    "generated-regions",
                    format!("{pointer}/generatedRegions"),
                    format!("inpainted asset {id} does not say which regions were painted in"),
                );
            }
            if let Some(from) = &entry.derived_from
                && !document.assets.contains_key(from)
            {
                report.warning(
                    "undefined-asset",
                    format!("{pointer}/derivedFrom"),
                    format!("asset {id} is derived from {from}, which is not in assets"),
                );
            }
        }
        let mut seen = BTreeMap::<String, String>::new();
        let mut count = 0usize;
        self.validate_layers(
            &document.layers,
            "/layers",
            0,
            limits,
            &mut seen,
            &mut count,
            &mut report,
        );
        if count > limits.max_layers {
            report.error(
                "limit",
                "/layers",
                format!(
                    "the document has {count} layers; at most {} are read",
                    limits.max_layers
                ),
            );
        }
        for (index, split) in document.inference.splits.iter().enumerate() {
            for (position, id) in split.layers.iter().enumerate() {
                if !seen.contains_key(id) {
                    report.error(
                        "undefined-layer",
                        format!("/inference/splits/{index}/layers/{position}"),
                        format!("the split names layer {id}, which is not in the document"),
                    );
                }
            }
            if let Some(c) = split.confidence
                && !(0.0..=1.0).contains(&c)
            {
                report.error(
                    "invalid-number",
                    format!("/inference/splits/{index}/confidence"),
                    "confidence runs from 0 to 1",
                );
            }
        }
        report
    }

    #[allow(clippy::too_many_arguments)]
    fn validate_layers(
        &self,
        layers: &[Layer],
        pointer: &str,
        depth: usize,
        limits: &Limits,
        seen: &mut BTreeMap<String, String>,
        count: &mut usize,
        report: &mut Validation,
    ) {
        if depth > limits.max_depth {
            report.error(
                "limit",
                pointer,
                format!("groups are nested more than {} deep", limits.max_depth),
            );
            return;
        }
        for (index, layer) in layers.iter().enumerate() {
            *count += 1;
            let here = format!("{pointer}/{index}");
            let id = layer.id.as_str();
            let mut error = |code: &'static str, path: String, message: String| {
                report.push(Severity::Error, code, path, Some(id), message);
            };
            if !is_valid_id(id) {
                error(
                    "invalid-id",
                    format!("{here}/id"),
                    format!(
                        "layer id {id:?} must start with a letter or _ and hold only letters, digits, _, . and -"
                    ),
                );
            }
            if let Some(first) = seen.insert(id.to_string(), here.clone()) {
                error(
                    "duplicate-id",
                    format!("{here}/id"),
                    format!("layer id {id} is already used at {first}"),
                );
            }
            if !(layer.opacity.is_finite() && (0.0..=1.0).contains(&layer.opacity)) {
                error(
                    "invalid-number",
                    format!("{here}/opacity"),
                    "opacity runs from 0 to 1".into(),
                );
            }
            if let Some(t) = &layer.transform
                && t.iter().any(|v| !v.is_finite())
            {
                error(
                    "invalid-number",
                    format!("{here}/transform"),
                    "the transform holds a number that is not finite".into(),
                );
            }
            for (field, value) in [
                ("x", Some(layer.x)),
                ("y", Some(layer.y)),
                ("width", layer.width),
                ("height", layer.height),
            ] {
                if let Some(value) = value
                    && (!value.is_finite() || (matches!(field, "width" | "height") && value <= 0.0))
                {
                    error(
                        "invalid-number",
                        format!("{here}/{field}"),
                        format!(
                            "{field} must be a finite number{}",
                            if field.len() > 1 { " above 0" } else { "" }
                        ),
                    );
                }
            }
            if let Some(clip) = &layer.clip
                && svgtypes::PathParser::from(clip.d.as_str()).any(|s| s.is_err())
            {
                error(
                    "invalid-path",
                    format!("{here}/clip/d"),
                    "the clip is not valid SVG path data".into(),
                );
            }
            if let Some(mask) = &layer.mask {
                match self.document.assets.get(&mask.asset) {
                    None => error(
                        "undefined-asset",
                        format!("{here}/mask/asset"),
                        format!("the mask uses asset {}, which is not in assets", mask.asset),
                    ),
                    Some(entry) if entry.kind != AssetKind::Raster => error(
                        "asset-kind",
                        format!("{here}/mask/asset"),
                        format!("the mask asset {} must be a raster", mask.asset),
                    ),
                    _ => {}
                }
            }
            let allowed: &[&str] = match layer.kind {
                LayerKind::Image | LayerKind::Svg => &["asset"],
                LayerKind::Text => &["text"],
                LayerKind::Path => &["paths"],
                LayerKind::Group => &["children"],
            };
            let present = [
                ("asset", layer.asset.is_some()),
                ("text", layer.text.is_some()),
                ("paths", !layer.paths.is_empty()),
                ("children", !layer.children.is_empty()),
            ];
            for (field, is_present) in present {
                if is_present && !allowed.contains(&field) {
                    error(
                        "kind-fields",
                        format!("{here}/{field}"),
                        format!("a {} layer has no {field}", layer.kind.name()),
                    );
                }
            }
            match layer.kind {
                LayerKind::Image | LayerKind::Svg => {
                    let want = if layer.kind == LayerKind::Image {
                        AssetKind::Raster
                    } else {
                        AssetKind::Svg
                    };
                    match layer.asset.as_deref() {
                        None => error(
                            "kind-fields",
                            format!("{here}/asset"),
                            format!("a {} layer needs an asset", layer.kind.name()),
                        ),
                        Some(asset) => match self.document.assets.get(asset) {
                            None => error(
                                "undefined-asset",
                                format!("{here}/asset"),
                                format!("layer {id} draws asset {asset}, which is not in assets"),
                            ),
                            Some(entry) if entry.kind != want => error(
                                "asset-kind",
                                format!("{here}/asset"),
                                format!(
                                    "a {} layer draws a {} asset; {asset} is {}",
                                    layer.kind.name(),
                                    if want == AssetKind::Raster {
                                        "raster"
                                    } else {
                                        "svg"
                                    },
                                    if entry.kind == AssetKind::Raster {
                                        "raster"
                                    } else {
                                        "svg"
                                    }
                                ),
                            ),
                            _ => {}
                        },
                    }
                }
                LayerKind::Text => match &layer.text {
                    None => error(
                        "kind-fields",
                        format!("{here}/text"),
                        "a text layer needs text".into(),
                    ),
                    Some(text) => {
                        if text.content.chars().count() > limits.max_text_chars {
                            error(
                                "limit",
                                format!("{here}/text/content"),
                                format!(
                                    "the text is longer than {} characters",
                                    limits.max_text_chars
                                ),
                            );
                        }
                        if !(text.font.size.is_finite() && text.font.size > 0.0) {
                            error(
                                "invalid-number",
                                format!("{here}/text/font/size"),
                                "the font size must be above 0".into(),
                            );
                        }
                        if text.font.family.trim().is_empty() {
                            error(
                                "kind-fields",
                                format!("{here}/text/font/family"),
                                "the font family is empty".into(),
                            );
                        }
                        if parse_color(&text.fill).is_none() {
                            error(
                                "invalid-color",
                                format!("{here}/text/fill"),
                                format!("{:?} is not a colour", text.fill),
                            );
                        }
                        if let Some(r) = &text.recognition
                            && !(0.0..=1.0).contains(&r.confidence)
                        {
                            error(
                                "invalid-number",
                                format!("{here}/text/recognition/confidence"),
                                "confidence runs from 0 to 1".into(),
                            );
                        }
                    }
                },
                LayerKind::Path => {
                    if layer.paths.is_empty() {
                        error(
                            "kind-fields",
                            format!("{here}/paths"),
                            "a path layer needs paths".into(),
                        );
                    }
                    for (n, path) in layer.paths.iter().enumerate() {
                        if path.d.trim().is_empty()
                            || svgtypes::PathParser::from(path.d.as_str()).any(|s| s.is_err())
                        {
                            error(
                                "invalid-path",
                                format!("{here}/paths/{n}/d"),
                                "this is not valid SVG path data".into(),
                            );
                        }
                        if !is_paint(&path.fill) {
                            error(
                                "invalid-color",
                                format!("{here}/paths/{n}/fill"),
                                format!("{:?} is not a colour or none", path.fill),
                            );
                        }
                        if let Some(stroke) = &path.stroke
                            && !is_paint(stroke)
                        {
                            error(
                                "invalid-color",
                                format!("{here}/paths/{n}/stroke"),
                                format!("{stroke:?} is not a colour or none"),
                            );
                        }
                    }
                }
                LayerKind::Group => {
                    if layer.children.is_empty() {
                        report.push(
                            Severity::Warning,
                            "kind-fields",
                            format!("{here}/children"),
                            Some(id),
                            "the group is empty",
                        );
                    }
                }
            }
            if let Some(p) = &layer.provenance
                && let Some(c) = p.confidence
                && !(0.0..=1.0).contains(&c)
            {
                report.push(
                    Severity::Error,
                    "invalid-number",
                    format!("{here}/provenance/confidence"),
                    Some(id),
                    "confidence runs from 0 to 1",
                );
            }
            self.validate_layers(
                &layer.children,
                &format!("{here}/children"),
                depth + 1,
                limits,
                seen,
                count,
                report,
            );
        }
    }

    /// Fail with the first error, if there is one.
    pub fn ensure_valid(&self, limits: &Limits) -> crate::Result<Validation> {
        let report = self.validate(limits);
        match report.first_error() {
            Some(first) => Err(crate::Error::InvalidInput(format!(
                "the layer document is not valid: {first}"
            ))),
            None => Ok(report),
        }
    }

    /// Write the document to `path` and every asset not already there
    /// beside it. The source picture and files of other assets are never
    /// overwritten: an asset file that exists with other bytes is an error.
    pub fn save(&self, path: &Path) -> crate::Result<Vec<PathBuf>> {
        let folder = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut written = Vec::new();
        for (id, entry) in &self.document.assets {
            let href = entry.href.trim();
            if href.to_ascii_lowercase().starts_with("data:") {
                continue;
            }
            if is_external(href) {
                return Err(crate::Error::InvalidInput(format!(
                    "asset {id} has href {href}, which is outside the document's folder"
                )));
            }
            let Some(loaded) = self.assets.get(id) else {
                continue;
            };
            let target = folder.join(href);
            if let Ok(existing) = std::fs::read(&target) {
                if sha256_hex(&existing) == loaded.sha256 {
                    continue;
                }
                return Err(crate::Error::InvalidInput(format!(
                    "{} exists with other bytes; it is not overwritten (asset {id})",
                    target.display()
                )));
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&target, &loaded.bytes)?;
            written.push(target);
        }
        if let (Some(entry), Some(bytes)) = (&self.document.source, &self.source)
            && let Some(href) = entry.href.as_deref()
            && !href.trim().to_ascii_lowercase().starts_with("data:")
            && !is_external(href)
        {
            let target = folder.join(href.trim());
            if !target.exists() {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&target, bytes)?;
                written.push(target);
            }
        }
        std::fs::write(path, self.document.to_json())?;
        written.push(path.to_path_buf());
        Ok(written)
    }
}

fn same_href(a: &str, b: &str) -> bool {
    let clean = |s: &str| s.trim().trim_start_matches("./").replace('\\', "/");
    clean(a) == clean(b)
}

pub(crate) fn pointer_escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

// ------------------------------------------------------------------ review

/// Text recognised with low confidence.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LowConfidenceText {
    pub layer: String,
    pub text: String,
    pub confidence: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<String>,
}

/// A text layer whose first font family no installed face provides.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct UnresolvedFont {
    pub layer: String,
    pub family: String,
    /// The family drawn instead, when a later one in the list is installed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
}

/// A layer an adapter separated, with how sure it is.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct InferredLayer {
    pub layer: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
}

/// Pixels or art a model painted in, by asset.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GeneratedAsset {
    pub asset: String,
    pub role: AssetRole,
    pub regions: Vec<Region>,
}

/// What the app should show a person before the layers are trusted.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Review {
    pub structure: Structure,
    pub low_confidence_text: Vec<LowConfidenceText>,
    pub unresolved_fonts: Vec<UnresolvedFont>,
    pub inferred_layers: Vec<InferredLayer>,
    pub inferred_splits: Vec<Split>,
    pub generated: Vec<GeneratedAsset>,
}

/// The installed font families, lower case.
fn installed_families() -> &'static std::collections::BTreeSet<String> {
    static FAMILIES: std::sync::OnceLock<std::collections::BTreeSet<String>> =
        std::sync::OnceLock::new();
    FAMILIES.get_or_init(|| {
        let options = crate::reverse::system_render_options();
        options
            .fontdb
            .faces()
            .flat_map(|face| face.families.iter().map(|(name, _)| name.to_lowercase()))
            .collect()
    })
}

const GENERIC_FAMILIES: &[&str] = &[
    "serif",
    "sans-serif",
    "monospace",
    "cursive",
    "fantasy",
    "system-ui",
];

/// The first family of `list` that is installed (or generic), and whether it
/// is the first one asked for.
fn resolve_family(list: &str) -> (String, Option<String>) {
    let families: Vec<String> = list
        .split(',')
        .map(|f| f.trim().trim_matches(['\'', '"']).trim().to_string())
        .filter(|f| !f.is_empty())
        .collect();
    let first = families.first().cloned().unwrap_or_default();
    let installed = installed_families();
    let found = families.iter().find(|f| {
        GENERIC_FAMILIES.contains(&f.to_lowercase().as_str()) && !installed.is_empty()
            || installed.contains(&f.to_lowercase())
    });
    (first, found.cloned())
}

/// What needs a person's eye: text below `threshold` confidence, fonts not
/// installed, layers and splits an adapter inferred and painted-in regions.
pub fn review(asset: &LayeredAsset, threshold: f64) -> Review {
    let document = &asset.document;
    let mut review = Review {
        structure: document.structure,
        low_confidence_text: Vec::new(),
        unresolved_fonts: Vec::new(),
        inferred_layers: Vec::new(),
        inferred_splits: document.inference.splits.clone(),
        generated: Vec::new(),
    };
    for (_, layer) in document.walk() {
        if let Some(text) = &layer.text {
            if let Some(r) = &text.recognition
                && r.confidence < threshold
            {
                review.low_confidence_text.push(LowConfidenceText {
                    layer: layer.id.clone(),
                    text: text.content.clone(),
                    confidence: r.confidence,
                    alternatives: r.alternatives.clone(),
                });
            }
            let (first, found) = resolve_family(&text.font.family);
            if found.as_deref().map(str::to_lowercase) != Some(first.to_lowercase()) {
                review.unresolved_fonts.push(UnresolvedFont {
                    layer: layer.id.clone(),
                    family: first,
                    fallback: found,
                });
            }
        }
        if let Some(p) = &layer.provenance
            && p.origin == Origin::Inferred
        {
            review.inferred_layers.push(InferredLayer {
                layer: layer.id.clone(),
                confidence: p.confidence,
                method: p.method.clone(),
            });
        }
    }
    for (id, entry) in &document.assets {
        if entry.role.is_generated() {
            review.generated.push(GeneratedAsset {
                asset: id.clone(),
                role: entry.role,
                regions: entry.generated_regions.clone(),
            });
        }
    }
    review
}
