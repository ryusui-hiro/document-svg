//! Composing layers into one SVG, extracting one part with what it needs,
//! drawing and the side-by-side preview.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use base64::Engine;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::Serialize;

use super::{Layer, LayerKind, LayeredAsset, Limits, LoadedAsset, MaskType, Origin, Structure};
pub(crate) use crate::xml_escape::markup as escape;
use crate::{Error, Result};

// --------------------------------------------------------------- fragments

/// What an SVG fragment asset holds.
pub(crate) struct FragmentInfo {
    pub view_box: [f64; 4],
    pub has_images: bool,
}

pub(crate) fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_ascii_lowercase();
    head.contains("<svg")
}

fn local(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    name.rsplit(':').next().unwrap_or(&name).to_string()
}

fn prefix_of(name: &[u8]) -> Option<String> {
    let name = String::from_utf8_lossy(name);
    name.split_once(':').map(|(p, _)| p.to_string())
}

/// `(key, raw value)` pairs of a tag, values still escaped as written.
fn raw_attributes(element: &BytesStart<'_>) -> Vec<(String, String)> {
    element
        .attributes()
        .with_checks(false)
        .flatten()
        .map(|a| {
            (
                String::from_utf8_lossy(a.key.as_ref()).into_owned(),
                String::from_utf8_lossy(&a.value).into_owned(),
            )
        })
        .collect()
}

fn unescape(value: &str) -> String {
    quick_xml::escape::unescape(value)
        .map(|v| v.into_owned())
        .unwrap_or_else(|_| value.to_string())
}

/// The ids `url(#id)` in `value` points at.
fn url_targets(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = value;
    while let Some(index) = rest.find("url(") {
        let after = &rest[index + 4..];
        let Some(end) = after.find(')') else { break };
        let target = after[..end].trim().trim_matches(['\'', '"']);
        if let Some(id) = target.strip_prefix('#') {
            out.push(id.to_string());
        }
        rest = &after[end + 1..];
    }
    out
}

fn prefix_urls(value: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(index) = rest.find("url(") {
        out.push_str(&rest[..index + 4]);
        let after = &rest[index + 4..];
        let Some(end) = after.find(')') else {
            rest = after;
            break;
        };
        let inner = &after[..end];
        let trimmed = inner.trim().trim_matches(['\'', '"']);
        match trimmed.strip_prefix('#') {
            Some(id) => {
                let _ = write!(out, "#{prefix}{id}");
            }
            None => out.push_str(inner),
        }
        out.push(')');
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn numbers(value: &str) -> Vec<f64> {
    value
        .split([' ', ',', '\t', '\n', '\r'])
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.trim_end_matches("px").parse::<f64>().ok())
        .collect()
}

fn map_svg_error(error: Error) -> (&'static str, String) {
    match error {
        Error::Xml(e) => (
            "malformed-xml",
            format!("the SVG is not well-formed XML: {e}"),
        ),
        Error::LimitExceeded(m) => ("limit", m),
        Error::InvalidInput(m) | Error::Unsupported(m) => {
            let lower = m.to_ascii_lowercase();
            if lower.contains("external") {
                ("external-reference", m)
            } else if lower.contains("does not contain an svg root")
                || lower.contains("content after the svg root")
                || lower.contains("text outside")
            {
                ("malformed-xml", m)
            } else {
                ("svg-refused", m)
            }
        }
        other => ("svg-refused", other.to_string()),
    }
}

impl FragmentInfo {
    /// Check an SVG fragment through the checks every SVG this crate reads
    /// goes through (no scripts, foreign content, external references or
    /// entities), then that every `#id` it refers to is defined in it and
    /// that it has no style sheet, which would reach every other layer.
    pub(crate) fn read(bytes: &[u8]) -> std::result::Result<Self, (&'static str, String)> {
        crate::reverse::validate_svg_document(bytes, 1).map_err(map_svg_error)?;
        let text = std::str::from_utf8(bytes)
            .map_err(|_| ("malformed-xml", "the SVG is not UTF-8".to_string()))?;
        let mut reader = Reader::from_str(text.strip_prefix('\u{feff}').unwrap_or(text));
        let mut ids = BTreeSet::new();
        let mut references = BTreeSet::new();
        let mut has_images = false;
        let mut view_box = None;
        let mut root = true;
        loop {
            let event = reader.read_event().map_err(|e| {
                (
                    "malformed-xml",
                    format!("the SVG is not well-formed XML: {e}"),
                )
            })?;
            let element = match event {
                Event::Eof => break,
                Event::Start(e) | Event::Empty(e) => e,
                _ => continue,
            };
            let name = local(element.name().as_ref());
            let attributes = raw_attributes(&element);
            if root {
                root = false;
                let get = |key: &str| {
                    attributes
                        .iter()
                        .find(|(k, _)| k == key)
                        .map(|(_, v)| unescape(v))
                };
                let vb = get("viewBox").map(|v| numbers(&v));
                view_box = match vb {
                    Some(v) if v.len() == 4 && v[2] > 0.0 && v[3] > 0.0 => {
                        Some([v[0], v[1], v[2], v[3]])
                    }
                    _ => {
                        let w = get("width")
                            .map(|v| numbers(&v))
                            .and_then(|v| v.first().copied());
                        let h = get("height")
                            .map(|v| numbers(&v))
                            .and_then(|v| v.first().copied());
                        match (w, h) {
                            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some([0.0, 0.0, w, h]),
                            _ => None,
                        }
                    }
                };
            }
            if name == "style" {
                return Err((
                    "fragment-style",
                    "the SVG fragment has a <style> sheet, which would restyle every other layer once composed; write its styles as attributes".into(),
                ));
            }
            if name == "image" {
                has_images = true;
            }
            for (key, value) in &attributes {
                let key_local = local(key.as_bytes());
                let value = unescape(value);
                if key_local == "id" {
                    ids.insert(value.trim().to_string());
                } else if key_local == "href" {
                    if let Some(id) = value.trim().strip_prefix('#') {
                        references.insert(id.to_string());
                    }
                } else {
                    references.extend(url_targets(&value));
                }
            }
        }
        let view_box = view_box.ok_or((
            "svg-refused",
            "the SVG has neither a viewBox nor a width and height".to_string(),
        ))?;
        let missing: Vec<_> = references.difference(&ids).cloned().collect();
        if !missing.is_empty() {
            return Err((
                "undefined-reference",
                format!(
                    "the SVG fragment refers to #{} but defines no such id; a part has to carry the gradients, clips and patterns it uses",
                    missing.join(", #")
                ),
            ));
        }
        Ok(Self {
            view_box,
            has_images,
        })
    }
}

/// What to do with an attribute while rewriting.
pub(crate) enum AttributeEdit {
    Keep,
    Drop,
    /// Write this raw (escaped) value instead.
    Value(String),
    /// Write this key and raw value instead.
    Rename(String, String),
}

/// Write the markup of `bytes` again, passing every attribute of every
/// element through `edit(element, key, raw value)`. Without `keep_root`,
/// only the root's content is written. Comments, processing instructions and
/// the document type are left out, and so are elements in a foreign
/// namespace (editor metadata) unless `keep_foreign`.
pub(crate) fn rewrite_svg(
    bytes: &[u8],
    keep_root: bool,
    keep_foreign: bool,
    mut edit: impl FnMut(&str, &str, &str) -> AttributeEdit,
) -> std::result::Result<String, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "the SVG is not UTF-8".to_string())?;
    let mut reader = Reader::from_str(text.strip_prefix('\u{feff}').unwrap_or(text));
    let mut out = String::new();
    let mut depth = 0usize;
    let mut skip_from: Option<usize> = None;
    let write_tag = |out: &mut String,
                     element: &BytesStart<'_>,
                     empty: bool,
                     edit: &mut dyn FnMut(&str, &str, &str) -> AttributeEdit| {
        let qualified = String::from_utf8_lossy(element.name().as_ref()).into_owned();
        let name = local(qualified.as_bytes());
        out.push('<');
        out.push_str(&qualified);
        for (key, value) in raw_attributes(element) {
            match edit(&name, &key, &value) {
                AttributeEdit::Keep => {
                    let _ = write!(out, " {key}=\"{}\"", value.replace('"', "&quot;"));
                }
                AttributeEdit::Drop => {}
                AttributeEdit::Value(v) => {
                    let _ = write!(out, " {key}=\"{}\"", v.replace('"', "&quot;"));
                }
                AttributeEdit::Rename(k, v) => {
                    let _ = write!(out, " {k}=\"{}\"", v.replace('"', "&quot;"));
                }
            }
        }
        out.push_str(if empty { "/>" } else { ">" });
    };
    loop {
        let event = reader.read_event().map_err(|e| e.to_string())?;
        match event {
            Event::Eof => break,
            Event::Start(element) => {
                depth += 1;
                if skip_from.is_some() {
                    continue;
                }
                let foreign =
                    prefix_of(element.name().as_ref()).is_some_and(|p| p != "svg") && !keep_foreign;
                if foreign {
                    skip_from = Some(depth);
                    continue;
                }
                if depth == 1 && !keep_root {
                    continue;
                }
                write_tag(&mut out, &element, false, &mut edit);
            }
            Event::Empty(element) => {
                if skip_from.is_some() {
                    continue;
                }
                let foreign =
                    prefix_of(element.name().as_ref()).is_some_and(|p| p != "svg") && !keep_foreign;
                if foreign || (depth == 0 && !keep_root) {
                    continue;
                }
                write_tag(&mut out, &element, true, &mut edit);
            }
            Event::End(element) => {
                let closing = depth;
                depth = depth.saturating_sub(1);
                if let Some(from) = skip_from {
                    if closing == from {
                        skip_from = None;
                    }
                    continue;
                }
                if closing == 1 && !keep_root {
                    continue;
                }
                let _ = write!(
                    out,
                    "</{}>",
                    String::from_utf8_lossy(element.name().as_ref())
                );
            }
            Event::Text(text) if skip_from.is_none() && depth > 0 => {
                out.push_str(&String::from_utf8_lossy(&text));
            }
            Event::GeneralRef(reference) if skip_from.is_none() && depth > 0 => {
                let _ = write!(out, "&{};", String::from_utf8_lossy(&reference));
            }
            Event::CData(data) if skip_from.is_none() && depth > 0 => {
                let _ = write!(out, "<![CDATA[{}]]>", String::from_utf8_lossy(&data));
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The content of an SVG fragment with every id it defines and refers to
/// prefixed, so two layers drawn from the same file, or from files that use
/// the same ids, never draw each other's gradients or clips.
fn inline_fragment(bytes: &[u8], prefix: &str) -> Result<String> {
    rewrite_svg(bytes, false, false, |_, key, value| {
        let key_local = local(key.as_bytes());
        if key == "xmlns" || key.starts_with("xmlns:") {
            return AttributeEdit::Drop;
        }
        if key_local == "id" {
            return AttributeEdit::Value(format!("{prefix}{}", value.trim()));
        }
        if key_local == "href" {
            let trimmed = value.trim();
            let new = match trimmed.strip_prefix('#') {
                Some(id) => format!("#{prefix}{id}"),
                None => trimmed.to_string(),
            };
            return AttributeEdit::Rename("href".into(), new);
        }
        if key.contains(':') && !key.starts_with("xml:") {
            return AttributeEdit::Drop;
        }
        if value.contains("url(") {
            return AttributeEdit::Value(prefix_urls(value, prefix));
        }
        AttributeEdit::Keep
    })
    .map_err(Error::InvalidInput)
}

// ----------------------------------------------------------------- reports

/// How a layer ends up in SVG output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrawnAs {
    /// Live text.
    Text,
    /// Paths and shapes.
    Vector,
    /// An embedded raster picture: not vectorized.
    Picture,
    /// Vector art that also places or is masked by pictures.
    VectorWithPictures,
}

/// One layer in an output.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayerReport {
    pub id: String,
    pub kind: LayerKind,
    pub drawn_as: DrawnAs,
    /// The layer is, or holds, a picture: it is not vector art.
    pub stays_picture: bool,
    pub visible: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    pub note: String,
}

fn report_layer(asset: &LayeredAsset, layer: &Layer, visible: bool, out: &mut Vec<LayerReport>) {
    let visible = visible && layer.visible;
    let start = out.len();
    let (mut drawn_as, mut note) = match layer.kind {
        LayerKind::Text => (DrawnAs::Text, "live text".to_string()),
        LayerKind::Path => (
            DrawnAs::Vector,
            match layer.provenance.as_ref().map(|p| p.origin) {
                Some(Origin::Traced) => {
                    "vector outlines traced from pixels (approximate)".to_string()
                }
                _ => "vector paths".to_string(),
            },
        ),
        LayerKind::Svg => {
            let loaded = layer.asset.as_deref().and_then(|a| asset.assets.get(a));
            if loaded.is_some_and(|a| a.has_images) {
                (
                    DrawnAs::VectorWithPictures,
                    "SVG fragment that places embedded pictures; those stay pixels".to_string(),
                )
            } else {
                (DrawnAs::Vector, "SVG fragment of vector art".to_string())
            }
        }
        LayerKind::Image => {
            let loaded = layer.asset.as_deref().and_then(|a| asset.assets.get(a));
            let kind = loaded.map_or("raster", |a| {
                if a.media_type == "image/png" {
                    "PNG"
                } else {
                    "JPEG"
                }
            });
            let alpha = if loaded.is_some_and(|a| a.transparent) {
                " with transparency (RGBA)"
            } else {
                ""
            };
            (
                DrawnAs::Picture,
                format!("embedded {kind} picture{alpha}; not vectorized"),
            )
        }
        LayerKind::Group => (DrawnAs::Vector, "group".to_string()),
    };
    if layer.mask.is_some() && drawn_as != DrawnAs::Picture {
        drawn_as = DrawnAs::VectorWithPictures;
        note.push_str("; masked by a picture");
    }
    out.push(LayerReport {
        id: layer.id.clone(),
        kind: layer.kind,
        drawn_as,
        stays_picture: false,
        visible,
        origin: layer.provenance.as_ref().map(|p| p.origin),
        note,
    });
    for child in &layer.children {
        report_layer(asset, child, visible, out);
    }
    if layer.kind == LayerKind::Group {
        let pictures = out[start + 1..]
            .iter()
            .filter(|r| r.visible && r.drawn_as != DrawnAs::Vector && r.drawn_as != DrawnAs::Text)
            .count();
        if pictures > 0 && out[start].drawn_as == DrawnAs::Vector {
            out[start].drawn_as = DrawnAs::VectorWithPictures;
            out[start].note =
                format!("group holding {pictures} layer(s) that are or hold pictures");
        }
    }
    let entry = &mut out[start];
    entry.stays_picture = matches!(
        entry.drawn_as,
        DrawnAs::Picture | DrawnAs::VectorWithPictures
    );
}

/// The reports of `layers` and everything in them.
pub(crate) fn layer_reports(asset: &LayeredAsset, layers: &[&Layer]) -> Vec<LayerReport> {
    let mut out = Vec::new();
    for layer in layers {
        report_layer(asset, layer, true, &mut out);
    }
    out
}

// ------------------------------------------------------------- composition

/// One composed SVG and what each layer became in it.
#[derive(Clone, Debug, Serialize)]
pub struct Composition {
    #[serde(skip)]
    pub svg: String,
    /// The drawn area, in canvas units: x, y, width, height.
    pub view_box: [f64; 4],
    pub structure: Structure,
    pub layers: Vec<LayerReport>,
    /// No visible layer is or holds a picture. A PNG placed in SVG never
    /// counts as vectorized.
    pub fully_vectorized: bool,
    /// Visible layers that are or hold pictures.
    pub picture_layers: Vec<String>,
    pub hidden_layers: Vec<String>,
    pub notes: Vec<String>,
}

/// Six decimals, written the way every SVG writer here does (`crate::svg::number`).
pub(crate) fn num(value: f64) -> String {
    crate::svg::number(value, 6)
}

fn matrix(t: &[f64; 6]) -> String {
    format!(
        "matrix({} {} {} {} {} {})",
        num(t[0]),
        num(t[1]),
        num(t[2]),
        num(t[3]),
        num(t[4]),
        num(t[5])
    )
}

pub(crate) fn data_uri(loaded: &LoadedAsset) -> String {
    format!(
        "data:{};base64,{}",
        loaded.media_type,
        base64::engine::general_purpose::STANDARD.encode(&loaded.bytes)
    )
}

struct Writer<'a> {
    asset: &'a LayeredAsset,
    out: String,
    /// When extracting: the ids from the outermost ancestor to the part.
    chain: Option<Vec<String>>,
    hidden: Vec<String>,
}

impl Writer<'_> {
    fn asset(&self, id: Option<&str>) -> Result<&LoadedAsset> {
        let id = id.unwrap_or_default();
        self.asset
            .assets
            .get(id)
            .ok_or_else(|| Error::InvalidInput(format!("asset {id} is not loaded")))
    }

    fn layers(&mut self, layers: &[Layer], depth: usize, inside_part: bool) -> Result<()> {
        for layer in layers {
            if let Some(chain) = &self.chain
                && !inside_part
            {
                match chain.get(depth) {
                    Some(id) if *id == layer.id => {
                        let is_part = depth + 1 == chain.len();
                        self.layer(layer, depth, is_part)?;
                    }
                    _ => {}
                }
                continue;
            }
            if !layer.visible {
                self.hidden.push(layer.id.clone());
                continue;
            }
            self.layer(layer, depth, inside_part)?;
        }
        Ok(())
    }

    fn layer(&mut self, layer: &Layer, depth: usize, inside_part: bool) -> Result<()> {
        let id = &layer.id;
        let mut attributes = format!(" id=\"{id}\" data-layer-kind=\"{}\"", layer.kind.name());
        if let Some(t) = &layer.transform {
            let _ = write!(attributes, " transform=\"{}\"", matrix(t));
        }
        if layer.opacity < 1.0 {
            let _ = write!(attributes, " opacity=\"{}\"", num(layer.opacity));
        }
        if let Some(clip) = &layer.clip {
            let _ = write!(
                self.out,
                "<clipPath id=\"docsvg-clip-{id}\" clipPathUnits=\"userSpaceOnUse\"><path d=\"{}\" clip-rule=\"{}\"/></clipPath>",
                escape(&clip.d),
                clip.fill_rule.name()
            );
            let _ = write!(attributes, " clip-path=\"url(#docsvg-clip-{id})\"");
        }
        if let Some(mask) = &layer.mask {
            let loaded = self.asset(Some(&mask.asset))?;
            let width = mask.width.unwrap_or(loaded.width);
            let height = mask.height.unwrap_or(loaded.height);
            let _ = write!(
                self.out,
                "<mask id=\"docsvg-mask-{id}\" maskUnits=\"userSpaceOnUse\" x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" mask-type=\"{kind}\"><image x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" preserveAspectRatio=\"none\" href=\"{href}\"/></mask>",
                x = num(mask.x),
                y = num(mask.y),
                w = num(width),
                h = num(height),
                kind = if mask.mask_type == MaskType::Alpha {
                    "alpha"
                } else {
                    "luminance"
                },
                href = data_uri(loaded),
            );
            let _ = write!(attributes, " mask=\"url(#docsvg-mask-{id})\"");
        }
        let _ = write!(self.out, "<g{attributes}>");
        match layer.kind {
            LayerKind::Image => {
                let loaded = self.asset(layer.asset.as_deref())?;
                let _ = write!(
                    self.out,
                    "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" href=\"{}\"/>",
                    num(layer.x),
                    num(layer.y),
                    num(layer.width.unwrap_or(loaded.width)),
                    num(layer.height.unwrap_or(loaded.height)),
                    data_uri(loaded)
                );
            }
            LayerKind::Svg => {
                let loaded = self.asset(layer.asset.as_deref())?;
                let sx = layer.width.unwrap_or(loaded.width) / loaded.width;
                let sy = layer.height.unwrap_or(loaded.height) / loaded.height;
                let mut place = String::new();
                if layer.x != 0.0 || layer.y != 0.0 {
                    let _ = write!(place, "translate({} {}) ", num(layer.x), num(layer.y));
                }
                if sx != 1.0 || sy != 1.0 {
                    let _ = write!(place, "scale({} {}) ", num(sx), num(sy));
                }
                if loaded.origin != (0.0, 0.0) {
                    let _ = write!(
                        place,
                        "translate({} {})",
                        num(-loaded.origin.0),
                        num(-loaded.origin.1)
                    );
                }
                let content = inline_fragment(&loaded.bytes, &format!("{id}--"))?;
                if place.is_empty() {
                    self.out.push_str(&content);
                } else {
                    let _ = write!(
                        self.out,
                        "<g transform=\"{}\">{content}</g>",
                        place.trim_end()
                    );
                }
            }
            LayerKind::Text => {
                let text = layer
                    .text
                    .as_ref()
                    .ok_or_else(|| Error::InvalidInput(format!("text layer {id} has no text")))?;
                let font = &text.font;
                let _ = write!(
                    self.out,
                    "<text x=\"{}\" y=\"{}\" font-family=\"{}\" font-size=\"{}\"",
                    num(text.x),
                    num(text.y),
                    escape(&font.family),
                    num(font.size)
                );
                if font.weight != 400 {
                    let _ = write!(self.out, " font-weight=\"{}\"", font.weight);
                }
                if font.style == super::FontStyle::Italic {
                    self.out.push_str(" font-style=\"italic\"");
                }
                let _ = write!(self.out, " fill=\"{}\"", escape(&text.fill));
                if text.anchor != super::Anchor::Start {
                    let _ = write!(self.out, " text-anchor=\"{}\"", text.anchor.name());
                }
                if text.letter_spacing != 0.0 {
                    let _ = write!(self.out, " letter-spacing=\"{}\"", num(text.letter_spacing));
                }
                self.out.push_str(" xml:space=\"preserve\">");
                let lines: Vec<&str> = text.content.split('\n').collect();
                if lines.len() == 1 {
                    self.out.push_str(&escape(lines[0]));
                } else {
                    for (n, line) in lines.iter().enumerate() {
                        let _ = write!(
                            self.out,
                            "<tspan x=\"{}\" y=\"{}\">{}</tspan>",
                            num(text.x),
                            num(text.y + n as f64 * text.line_height * font.size),
                            escape(line)
                        );
                    }
                }
                self.out.push_str("</text>");
            }
            LayerKind::Path => {
                for path in &layer.paths {
                    let _ = write!(
                        self.out,
                        "<path d=\"{}\" fill=\"{}\"",
                        escape(&path.d),
                        escape(&path.fill)
                    );
                    if path.fill_rule == super::FillRule::Evenodd {
                        self.out.push_str(" fill-rule=\"evenodd\"");
                    }
                    if let Some(stroke) = &path.stroke {
                        let _ = write!(
                            self.out,
                            " stroke=\"{}\" stroke-width=\"{}\"",
                            escape(stroke),
                            num(path.stroke_width)
                        );
                    }
                    if let Some(t) = &path.transform {
                        let _ = write!(self.out, " transform=\"{}\"", matrix(t));
                    }
                    self.out.push_str("/>");
                }
            }
            LayerKind::Group => {
                self.layers(&layer.children, depth + 1, inside_part)?;
            }
        }
        self.out.push_str("</g>");
        Ok(())
    }
}

fn write_document(
    asset: &LayeredAsset,
    chain: Option<Vec<String>>,
    view_box: [f64; 4],
) -> Result<(String, Vec<String>)> {
    let document = &asset.document;
    let mut writer = Writer {
        asset,
        out: String::new(),
        chain,
        hidden: Vec::new(),
    };
    let _ = write!(
        writer.out,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"{x} {y} {w} {h}\" data-layer-asset=\"{}\" data-structure=\"{}\">",
        super::VERSION,
        document.structure.name(),
        x = num(view_box[0]),
        y = num(view_box[1]),
        w = num(view_box[2]),
        h = num(view_box[3]),
    );
    if writer.chain.is_none()
        && let Some(background) = &document.canvas.background
    {
        let _ = write!(
            writer.out,
            "<rect id=\"docsvg-canvas\" width=\"{}\" height=\"{}\" fill=\"{}\"/>",
            num(document.canvas.width),
            num(document.canvas.height),
            escape(background)
        );
    }
    writer.layers(&document.layers, 0, false)?;
    writer.out.push_str("</svg>\n");
    // The composed file goes through the same checks as any SVG this crate
    // reads, so nothing a fragment carried can make it fetch or run anything.
    crate::reverse::validate_svg_document(writer.out.as_bytes(), 0)?;
    Ok((writer.out, writer.hidden))
}

fn summarize(
    asset: &LayeredAsset,
    svg: String,
    view_box: [f64; 4],
    roots: &[&Layer],
    hidden: Vec<String>,
) -> Composition {
    let layers = layer_reports(asset, roots);
    let picture_layers: Vec<String> = layers
        .iter()
        .filter(|r| r.visible && r.stays_picture && r.kind != LayerKind::Group)
        .map(|r| r.id.clone())
        .collect();
    let mut notes = Vec::new();
    if !picture_layers.is_empty() {
        notes.push(format!(
            "{} layer(s) stay pictures and are not vectorized: {}",
            picture_layers.len(),
            picture_layers.join(", ")
        ));
    }
    match asset.document.structure {
        Structure::Inferred => notes.push(
            "the layer structure was inferred by an adapter; it is not the designer's own layers"
                .into(),
        ),
        Structure::SourceDerived => {
            notes.push("the layer structure is the source document's own groups".into())
        }
        Structure::Flat => notes.push("the asset is one picture with no layer structure".into()),
        Structure::Authored => {}
    }
    Composition {
        svg,
        view_box,
        structure: asset.document.structure,
        fully_vectorized: picture_layers.is_empty(),
        picture_layers,
        hidden_layers: hidden,
        layers,
        notes,
    }
}

/// Compose every visible layer, in paint order, into one self-contained SVG
/// (pictures embedded as data: URIs) whose layer groups carry the layer ids.
pub fn compose(asset: &LayeredAsset, limits: &Limits) -> Result<Composition> {
    asset.ensure_valid(limits)?;
    let canvas = &asset.document.canvas;
    let view_box = [0.0, 0.0, canvas.width, canvas.height];
    let (svg, hidden) = write_document(asset, None, view_box)?;
    let roots: Vec<&Layer> = asset.document.layers.iter().collect();
    Ok(summarize(asset, svg, view_box, &roots, hidden))
}

/// One part on its own: the layer `id` with its children, inside the
/// transforms, opacity, clips and masks of the groups that hold it, and
/// every picture, gradient and clip it uses, so it draws alone exactly as it
/// draws in place. The part and the groups around it are drawn even when
/// hidden. With `fit`, the drawing is cropped to the part's bounds within
/// the canvas.
pub fn extract(asset: &LayeredAsset, id: &str, fit: bool, limits: &Limits) -> Result<Composition> {
    asset.ensure_valid(limits)?;
    let mut chain = asset
        .document
        .ancestors(id)
        .ok_or_else(|| Error::InvalidInput(format!("there is no layer {id}")))?;
    chain.push(id.to_string());
    let canvas = &asset.document.canvas;
    let mut view_box = [0.0, 0.0, canvas.width, canvas.height];
    let (mut svg, hidden) = write_document(asset, Some(chain.clone()), view_box)?;
    if fit {
        let tree =
            resvg::usvg::Tree::from_data(svg.as_bytes(), &crate::reverse::system_render_options())
                .map_err(|e| Error::InvalidInput(format!("SVG parse failed: {e}")))?;
        if !tree.root().has_children() {
            return Err(Error::InvalidInput(format!("layer {id} draws nothing")));
        }
        let bounds = tree.root().abs_layer_bounding_box();
        // The tree is in pixels of the root's width and height, which are
        // canvas units here.
        let left = f64::from(bounds.left()).floor().max(0.0);
        let top = f64::from(bounds.top()).floor().max(0.0);
        let right = f64::from(bounds.right()).ceil().min(canvas.width);
        let bottom = f64::from(bounds.bottom()).ceil().min(canvas.height);
        if right <= left || bottom <= top {
            return Err(Error::InvalidInput(format!(
                "layer {id} draws nothing inside the canvas"
            )));
        }
        view_box = [left, top, right - left, bottom - top];
        svg = write_document(asset, Some(chain.clone()), view_box)?.0;
    }
    let part = asset.document.layer(id).expect("the layer exists");
    let mut composition = summarize(asset, svg, view_box, &[part], hidden);
    let hidden_on_the_way: Vec<&String> = chain
        .iter()
        .filter(|c| asset.document.layer(c).is_some_and(|l| !l.visible))
        .collect();
    if !hidden_on_the_way.is_empty() {
        composition.notes.push(format!(
            "drawn although hidden in the document: {}",
            hidden_on_the_way
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if chain.len() > 1 {
        composition.notes.push(format!(
            "inside the transforms, opacity, clips and masks of {}",
            chain[..chain.len() - 1].join(" > ")
        ));
    }
    Ok(composition)
}

// ---------------------------------------------------------------- drawing

/// Draw an SVG as a PNG of `width` by `height` pixels with transparency,
/// through the checks and renderer every PNG output of this crate uses.
pub fn render_png(svg: &str, width: u32, height: u32, limits: &Limits) -> Result<Vec<u8>> {
    if width == 0 || height == 0 {
        return Err(Error::InvalidInput(
            "a drawing needs at least one pixel".into(),
        ));
    }
    if u64::from(width) * u64::from(height) > limits.max_render_pixels {
        return Err(Error::LimitExceeded(format!(
            "{width} × {height} pixels is more than the {} a drawing may have",
            limits.max_render_pixels
        )));
    }
    crate::reverse::draw_still_png(svg.as_bytes(), width, height)
}

/// The pixel size of a drawing of `view_box` at `scale` pixels per unit.
pub(crate) fn pixel_size(view_box: [f64; 4], scale: f64) -> (u32, u32) {
    let w = (view_box[2] * scale).round().max(1.0) as u32;
    let h = (view_box[3] * scale).round().max(1.0) as u32;
    (w, h)
}

/// The source picture beside the composed layers.
#[derive(Clone, Debug, Serialize)]
pub struct Preview {
    /// The side-by-side picture as SVG: source on the left, layers on the
    /// right, both over a checkerboard that shows transparency.
    #[serde(skip)]
    pub svg: String,
    #[serde(skip)]
    pub png: Vec<u8>,
    /// The composed layers alone, drawn at the canvas size.
    #[serde(skip)]
    pub composition_png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub composition: Composition,
    /// How close the composed layers look to the source, when the source
    /// could be read: pixels, structure and edges from 0 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visual_match: Option<crate::similarity::Similarity>,
    pub notes: Vec<String>,
}

/// The source as a data URI an SVG may embed, when it is a picture or SVG.
fn source_uri(bytes: &[u8]) -> Option<String> {
    match crate::ooxml::sniff_image_mime(bytes) {
        Some(kind @ ("image/png" | "image/jpeg")) => Some(format!(
            "data:{kind};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )),
        None if looks_like_svg(bytes)
            && crate::reverse::validate_svg_document(bytes, 1).is_ok() =>
        {
            Some(format!(
                "data:image/svg+xml;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            ))
        }
        _ => None,
    }
}

/// The source drawn as RGBA pixels, when it is a picture or SVG.
pub(crate) fn source_pixels(
    bytes: &[u8],
    width: u32,
    height: u32,
    limits: &Limits,
) -> Option<image::RgbaImage> {
    match crate::ooxml::sniff_image_mime(bytes) {
        Some("image/png" | "image/jpeg") => crate::similarity::decode_reference(bytes).ok(),
        None if looks_like_svg(bytes) => {
            let svg = std::str::from_utf8(bytes).ok()?;
            let png = render_png(svg, width, height, limits).ok()?;
            crate::similarity::decode_reference(&png).ok()
        }
        _ => None,
    }
}

/// The source and the composed layers side by side, and how alike they
/// look.
pub fn preview(asset: &LayeredAsset, limits: &Limits) -> Result<Preview> {
    let composition = compose(asset, limits)?;
    let canvas = &asset.document.canvas;
    let (w, h) = pixel_size([0.0, 0.0, canvas.width, canvas.height], 1.0);
    let composition_png = render_png(&composition.svg, w, h, limits)?;
    let mut notes = Vec::new();
    let gap = 16u32;
    let header = 28u32;
    let total_w = w * 2 + gap * 3;
    let total_h = h + header + gap;
    let source = asset.source.as_deref().and_then(source_uri);
    let mut svg = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{total_w}\" height=\"{total_h}\" viewBox=\"0 0 {total_w} {total_h}\"><defs><pattern id=\"checker\" width=\"16\" height=\"16\" patternUnits=\"userSpaceOnUse\"><rect width=\"16\" height=\"16\" fill=\"#ffffff\"/><rect width=\"8\" height=\"8\" fill=\"#e4e4e4\"/><rect x=\"8\" y=\"8\" width=\"8\" height=\"8\" fill=\"#e4e4e4\"/></pattern></defs><rect width=\"{total_w}\" height=\"{total_h}\" fill=\"#f4f4f4\"/>"
    );
    let label = |x: u32, text: &str| {
        format!(
            "<text x=\"{x}\" y=\"19\" font-family=\"sans-serif\" font-size=\"13\" fill=\"#333333\">{}</text>",
            escape(text)
        )
    };
    let left = gap;
    let right = gap * 2 + w;
    svg.push_str(&label(left, "source"));
    svg.push_str(&label(
        right,
        &format!("layers ({})", asset.document.structure.name()),
    ));
    for x in [left, right] {
        let _ = write!(
            svg,
            "<rect x=\"{x}\" y=\"{header}\" width=\"{w}\" height=\"{h}\" fill=\"url(#checker)\"/>"
        );
    }
    match &source {
        Some(uri) => {
            let _ = write!(
                svg,
                "<image x=\"{left}\" y=\"{header}\" width=\"{w}\" height=\"{h}\" preserveAspectRatio=\"none\" href=\"{uri}\"/>"
            );
        }
        None => {
            notes.push(
                "the source picture is not available as a picture or SVG; its side is empty".into(),
            );
            let _ = write!(
                svg,
                "<path d=\"M{left} {header}l{w} {h}M{} {header}l-{w} {h}\" stroke=\"#bbbbbb\" fill=\"none\"/>",
                left + w
            );
        }
    }
    let _ = writeln!(
        svg,
        "<image x=\"{right}\" y=\"{header}\" width=\"{w}\" height=\"{h}\" preserveAspectRatio=\"none\" href=\"data:image/svg+xml;base64,{}\"/></svg>",
        base64::engine::general_purpose::STANDARD.encode(composition.svg.as_bytes())
    );
    crate::reverse::validate_svg_document(svg.as_bytes(), 0)?;
    let png = render_png(&svg, total_w, total_h, limits)?;
    let mut visual_match = None;
    if let (Some(bytes), Some(source)) = (asset.source.as_deref(), &asset.document.source)
        && let Some(target) = source_pixels(bytes, source.width, source.height, limits)
    {
        let drawing = if (target.width(), target.height()) == (w, h) {
            crate::similarity::decode_reference(&composition_png).ok()
        } else {
            render_png(&composition.svg, target.width(), target.height(), limits)
                .ok()
                .and_then(|png| crate::similarity::decode_reference(&png).ok())
        };
        visual_match = drawing.and_then(|d| crate::similarity::compare(&d, &target));
    }
    Ok(Preview {
        svg,
        png,
        composition_png,
        width: total_w,
        height: total_h,
        composition,
        visual_match,
        notes,
    })
}

#[cfg(test)]
mod number_tests {
    use super::num;

    #[test]
    fn layer_numbers_keep_six_decimals_and_stay_readable_svg() {
        assert_eq!(num(640.0), "640");
        assert_eq!(num(-12.0), "-12");
        assert_eq!(num(0.123_456_78), "0.123457");
        assert_eq!(num(1.5), "1.5");
        assert_eq!(num(-0.0), "0");
        assert_eq!(num(-0.000_000_1), "0");
        assert_eq!(num(1e15), "1000000000000000");
        // An exact half rounds away from zero, as in the page's own SVG.
        assert_eq!(num(0.007_812_5), "0.007813");
        // These were written as `NaN` and `inf`, which no SVG reader accepts.
        assert_eq!(num(f64::NAN), "0");
        assert_eq!(num(f64::INFINITY), "0");
        assert_eq!(num(f64::NEG_INFINITY), "0");
    }
}
