//! Loading the pictures a spec refers to, without ever going to the network.

use std::collections::BTreeMap;
use std::io::Cursor;

use base64::Engine;

use super::model::VisualSpec;
use super::validate::{Diagnostic, Severity};

/// The largest picture a spec may embed.
pub const MAX_ASSET_BYTES: usize = 32 * 1024 * 1024;

/// Where asset files come from. `data:` URIs never reach a resolver.
///
/// The core never fetches anything: an app that holds pictures somewhere
/// else implements this and hands the bytes over.
pub trait AssetResolver {
    /// The bytes of the file `src` names, or why they cannot be had.
    fn load(&self, src: &str) -> Result<Vec<u8>, String>;
}

/// Resolves nothing but `data:` URIs: the browser build, and specs that
/// must be self-contained.
#[derive(Clone, Copy, Debug, Default)]
pub struct InlineAssetsOnly;

impl AssetResolver for InlineAssetsOnly {
    fn load(&self, src: &str) -> Result<Vec<u8>, String> {
        Err(format!(
            "{src:?} is a file path, and only data: URIs are read here; inline the picture as a data: URI"
        ))
    }
}

/// Reads asset paths relative to one folder, and refuses any that leave it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub struct FolderAssets {
    root: std::path::PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl FolderAssets {
    pub fn new(root: impl Into<std::path::PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl AssetResolver for FolderAssets {
    fn load(&self, src: &str) -> Result<Vec<u8>, String> {
        use std::path::{Component, Path};
        let relative = Path::new(src);
        if relative.is_absolute()
            || relative
                .components()
                .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
        {
            return Err(format!(
                "{src:?} must be a path inside the spec's folder, without .. or a leading /"
            ));
        }
        let root = self
            .root
            .canonicalize()
            .map_err(|problem| format!("the spec's folder cannot be read: {problem}"))?;
        let path = root.join(relative);
        let resolved = path
            .canonicalize()
            .map_err(|_| format!("{src:?} does not exist next to the spec"))?;
        if !resolved.starts_with(&root) {
            return Err(format!("{src:?} links to a file outside the spec's folder"));
        }
        if !resolved.is_file() {
            return Err(format!("{src:?} is not a file"));
        }
        let length = resolved
            .metadata()
            .map_err(|problem| format!("{src:?}: {problem}"))?
            .len();
        if length > MAX_ASSET_BYTES as u64 {
            return Err(format!(
                "{src:?} is {length} bytes, more than the {MAX_ASSET_BYTES} a picture may have"
            ));
        }
        std::fs::read(&resolved).map_err(|problem| format!("{src:?}: {problem}"))
    }
}

/// A picture read and understood.
#[derive(Clone, Debug)]
pub(crate) struct LoadedAsset {
    pub media_type: &'static str,
    pub bytes: Vec<u8>,
    /// Natural size in CSS pixels.
    pub width: f64,
    pub height: f64,
}

impl LoadedAsset {
    pub(crate) fn data_uri(&self) -> String {
        format!(
            "data:{};base64,{}",
            self.media_type,
            base64::engine::general_purpose::STANDARD.encode(&self.bytes)
        )
    }
}

/// Every asset the spec declares, loaded, and a diagnostic for each that
/// could not be. `missing` is the severity an unloadable asset gets.
pub(crate) fn load_all(
    spec: &VisualSpec,
    resolver: &dyn AssetResolver,
    missing: Severity,
) -> (BTreeMap<String, LoadedAsset>, Vec<Diagnostic>) {
    let mut loaded = BTreeMap::new();
    let mut diagnostics = Vec::new();
    for (id, asset) in &spec.assets {
        let outcome = read_source(&asset.src, resolver).and_then(understand);
        match outcome {
            Ok(asset) => {
                loaded.insert(id.clone(), asset);
            }
            Err(reason) => diagnostics.push(Diagnostic {
                severity: missing,
                code: "unresolved-asset",
                path: format!("/assets/{}", pointer_token(id)),
                element: None,
                message: format!("asset {id:?} cannot be used: {reason}"),
                hint: Some(if missing == Severity::Error {
                    "fix src, or compose with allow_missing_assets (--allow-missing-assets) to draw a marked placeholder instead".into()
                } else {
                    "a marked placeholder is drawn in its place".into()
                }),
            }),
        }
    }
    (loaded, diagnostics)
}

fn read_source(src: &str, resolver: &dyn AssetResolver) -> Result<Vec<u8>, String> {
    let trimmed = src.trim();
    if let Some(rest) = trimmed.strip_prefix("data:") {
        let (header, payload) = rest
            .split_once(',')
            .ok_or("the data: URI has no comma before its data")?;
        if !header.ends_with(";base64") {
            return Err("only base64 data: URIs are read".into());
        }
        if payload.len() > MAX_ASSET_BYTES / 3 * 4 + 4 {
            return Err(format!(
                "the data: URI holds more than the {MAX_ASSET_BYTES} bytes a picture may have"
            ));
        }
        let compact = payload
            .chars()
            .filter(|character| !character.is_ascii_whitespace())
            .collect::<String>();
        return base64::engine::general_purpose::STANDARD
            .decode(compact)
            .map_err(|problem| format!("the data: URI is not valid base64: {problem}"));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("://") || lower.starts_with("//") {
        return Err(
            "remote pictures are not fetched; download it next to the spec or inline it as a data: URI"
                .into(),
        );
    }
    if trimmed.is_empty() {
        return Err("src is empty".into());
    }
    resolver.load(trimmed)
}

/// The type and natural size of a picture, from its bytes.
fn understand(bytes: Vec<u8>) -> Result<LoadedAsset, String> {
    let head = bytes.as_slice();
    if bytes.len() > MAX_ASSET_BYTES {
        return Err(format!(
            "it is {} bytes, more than the {MAX_ASSET_BYTES} a picture may have",
            bytes.len()
        ));
    }
    let sniffed = crate::ooxml::sniff_image_mime(head);
    let (media_type, width, height) = match sniffed {
        Some(kind @ ("image/png" | "image/jpeg")) => {
            let (width, height) = image::ImageReader::new(Cursor::new(head))
                .with_guessed_format()
                .map_err(|problem| problem.to_string())?
                .into_dimensions()
                .map_err(|problem| format!("the picture cannot be read: {problem}"))?;
            (kind, f64::from(width), f64::from(height))
        }
        Some("image/gif") => {
            let mut options = gif::DecodeOptions::new();
            options.set_color_output(gif::ColorOutput::Indexed);
            let decoder = options
                .read_info(Cursor::new(head))
                .map_err(|problem| format!("the GIF cannot be read: {problem}"))?;
            (
                "image/gif",
                f64::from(decoder.width()),
                f64::from(decoder.height()),
            )
        }
        Some("image/webp") => {
            let decoder = image_webp::WebPDecoder::new(Cursor::new(head))
                .map_err(|problem| format!("the WebP picture cannot be read: {problem}"))?;
            let (width, height) = decoder.dimensions();
            ("image/webp", f64::from(width), f64::from(height))
        }
        _ if looks_like_svg(head) => {
            crate::reverse::validate_svg_document(head, 1)
                .map_err(|problem| format!("the SVG picture is refused: {problem}"))?;
            let options = resvg::usvg::Options::default();
            let tree = resvg::usvg::Tree::from_data(head, &options)
                .map_err(|problem| format!("the SVG picture cannot be read: {problem}"))?;
            let size = tree.size();
            (
                "image/svg+xml",
                f64::from(size.width()),
                f64::from(size.height()),
            )
        }
        _ => {
            return Err("it is not a PNG, JPEG, GIF, WebP or SVG picture".into());
        }
    };
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return Err("the picture has no size".into());
    }
    Ok(LoadedAsset {
        media_type,
        bytes,
        width,
        height,
    })
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    text.contains("<svg")
}

/// `value` escaped as one JSON Pointer token.
pub(crate) fn pointer_token(value: &str) -> String {
    value.replace('~', "~0").replace('/', "~1")
}
