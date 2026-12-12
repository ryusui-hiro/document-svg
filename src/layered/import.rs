//! Layer documents from a source that has its own structure (an SVG, or a
//! document page the converter drew as SVG), and from a flat picture with
//! none.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use quick_xml::Reader;
use quick_xml::events::Event;

use super::compose::num;
use super::{
    AssetEntry, AssetKind, AssetRole, Canvas, Inference, Layer, LayerDocument, LayerKind,
    LayeredAsset, Origin, Provenance, RunSettings, Source, SourceKind, Structure, VERSION,
    sha256_hex,
};
use crate::ir::{IDENTITY, Matrix, compose as multiply};
use crate::{Error, Result};

/// The source a document is imported from: its bytes are hashed and kept
/// for previews, never changed.
pub struct ImportSource<'a> {
    /// Where the document will find it, relative to the document.
    pub href: String,
    pub bytes: &'a [u8],
    pub media_type: String,
    pub kind: SourceKind,
}

struct Element {
    start: usize,
    end: usize,
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<usize>,
    has_text: bool,
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn unescape(value: &str) -> String {
    quick_xml::escape::unescape(value)
        .map(|v| v.into_owned())
        .unwrap_or_else(|_| value.to_string())
}

fn parse(text: &str) -> Result<Vec<Element>> {
    let mut reader = Reader::from_str(text);
    let mut elements: Vec<Element> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    loop {
        let before = reader.buffer_position() as usize;
        let event = reader.read_event()?;
        let after = reader.buffer_position() as usize;
        match event {
            Event::Eof => break,
            Event::Start(_) | Event::Empty(_) => {
                let empty = matches!(event, Event::Empty(_));
                let (Event::Start(e) | Event::Empty(e)) = event else {
                    unreachable!()
                };
                let index = elements.len();
                elements.push(Element {
                    start: before,
                    end: after,
                    name: String::from_utf8_lossy(e.name().as_ref()).into_owned(),
                    attributes: e
                        .attributes()
                        .with_checks(false)
                        .flatten()
                        .map(|a| {
                            (
                                String::from_utf8_lossy(a.key.as_ref()).into_owned(),
                                String::from_utf8_lossy(&a.value).into_owned(),
                            )
                        })
                        .collect(),
                    children: Vec::new(),
                    has_text: false,
                });
                if let Some(&parent) = stack.last() {
                    elements[parent].children.push(index);
                }
                if !empty {
                    stack.push(index);
                }
            }
            Event::End(_) => {
                if let Some(index) = stack.pop() {
                    elements[index].end = after;
                }
            }
            Event::Text(t) => {
                if let Some(&parent) = stack.last()
                    && !String::from_utf8_lossy(&t).trim().is_empty()
                {
                    elements[parent].has_text = true;
                }
            }
            _ => {}
        }
    }
    Ok(elements)
}

fn attribute<'a>(element: &'a Element, key: &str) -> Option<&'a str> {
    element
        .attributes
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn references(raw: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for marker in ["href=\"#", "href='#"] {
        let mut rest = raw;
        while let Some(index) = rest.find(marker) {
            let after = &rest[index + marker.len()..];
            let end = after.find(['"', '\'']).unwrap_or(after.len());
            out.insert(after[..end].to_string());
            rest = &after[end..];
        }
    }
    let mut rest = raw;
    while let Some(index) = rest.find("url(") {
        let after = &rest[index + 4..];
        let Some(end) = after.find(')') else { break };
        let target = after[..end].trim().trim_matches(['\'', '"', ' ']);
        let target = target
            .trim_start_matches("&quot;")
            .trim_end_matches("&quot;");
        if let Some(id) = target.strip_prefix('#') {
            out.insert(id.to_string());
        }
        rest = &after[end + 1..];
    }
    out
}

/// Attributes of a `<g>` that a group layer carries itself; any other
/// attribute (a fill, a font, a filter) is inherited by the group's content,
/// so such a group is kept whole as one part.
const GROUP_OWN: &[&str] = &["id", "transform", "opacity"];
/// Root attributes that place the drawing rather than style it.
const ROOT_PLACEMENT: &[&str] = &[
    "xmlns",
    "version",
    "width",
    "height",
    "viewBox",
    "x",
    "y",
    "id",
    "preserveAspectRatio",
    "baseProfile",
    "content",
];
const SKIPPED: &[&str] = &["defs", "title", "desc", "metadata", "style", "script"];

fn safe_id(raw: &str, used: &mut BTreeSet<String>, n: &mut usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let mut id = if cleaned
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        cleaned
    } else {
        *n += 1;
        format!("part-{n}")
    };
    if used.contains(&id) {
        let base = id.clone();
        let mut k = 2;
        while used.contains(&format!("{base}-{k}")) {
            k += 1;
        }
        id = format!("{base}-{k}");
    }
    used.insert(id.clone());
    id
}

struct Importer<'a> {
    text: &'a str,
    elements: Vec<Element>,
    /// Every element with an id: its index.
    by_id: BTreeMap<String, usize>,
    root_style: String,
    width: f64,
    height: f64,
    used: BTreeSet<String>,
    n: usize,
    assets: BTreeMap<String, (AssetEntry, Vec<u8>)>,
    notes: Vec<String>,
}

impl Importer<'_> {
    fn raw(&self, index: usize) -> &str {
        &self.text[self.elements[index].start..self.elements[index].end]
    }

    /// A self-contained SVG for element `index`: the element with the
    /// root's inherited styles, and every element it refers to, directly or
    /// through another, as definitions.
    fn fragment(&self, index: usize) -> Result<Vec<u8>> {
        let mut included: Vec<(usize, usize)> =
            vec![(self.elements[index].start, self.elements[index].end)];
        let mut defs: Vec<usize> = Vec::new();
        let mut pending: Vec<String> = references(self.raw(index)).into_iter().collect();
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            let Some(&target) = self.by_id.get(&id) else {
                return Err(Error::InvalidInput(format!(
                    "the source refers to #{id}, which it does not define"
                )));
            };
            let (start, end) = (self.elements[target].start, self.elements[target].end);
            if included.iter().any(|&(s, e)| s <= start && end <= e) {
                continue;
            }
            // An element that holds ones already taken replaces them.
            included.retain(|&(s, e)| !(start <= s && e <= end));
            defs.retain(|&d| !(start <= self.elements[d].start && self.elements[d].end <= end));
            included.push((start, end));
            defs.push(target);
            pending.extend(references(self.raw(target)));
        }
        let mut out = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">",
            w = num(self.width),
            h = num(self.height)
        );
        if !defs.is_empty() {
            defs.sort_by_key(|&d| self.elements[d].start);
            out.push_str("<defs>");
            for d in defs {
                out.push_str(self.raw(d));
            }
            out.push_str("</defs>");
        }
        if self.root_style.is_empty() {
            out.push_str(self.raw(index));
        } else {
            let _ = write!(out, "<g{}>{}</g>", self.root_style, self.raw(index));
        }
        out.push_str("</svg>\n");
        Ok(out.into_bytes())
    }

    fn layer(&mut self, index: usize, top: Option<Matrix>) -> Result<Layer> {
        let element = &self.elements[index];
        let name = local(&element.name).to_string();
        let raw_id = attribute(element, "id").map(unescape);
        let id = safe_id(raw_id.as_deref().unwrap_or(""), &mut self.used, &mut self.n);
        let splittable = name == "g"
            && !element.has_text
            && element
                .attributes
                .iter()
                .all(|(k, _)| GROUP_OWN.contains(&k.as_str()) || k.starts_with("data-"))
            && element
                .children
                .iter()
                .any(|&c| !SKIPPED.contains(&local(&self.elements[c].name)));
        let mut layer;
        if splittable {
            layer = Layer::new(id.clone(), LayerKind::Group);
            let mut transform = IDENTITY;
            if let Some(value) = attribute(element, "transform") {
                use std::str::FromStr;
                let t = svgtypes::Transform::from_str(&unescape(value)).map_err(|e| {
                    Error::InvalidInput(format!("the transform of #{id} cannot be read: {e}"))
                })?;
                transform = [t.a, t.b, t.c, t.d, t.e, t.f];
            }
            if let Some(value) = attribute(element, "opacity")
                && let Ok(opacity) = unescape(value).trim().parse::<f64>()
            {
                layer.opacity = opacity.clamp(0.0, 1.0);
            }
            let children: Vec<usize> = element
                .children
                .iter()
                .copied()
                .filter(|&c| {
                    let n = local(&self.elements[c].name);
                    !SKIPPED.contains(&n) && !self.elements[c].name.contains(':')
                })
                .collect();
            for child in children {
                let child_layer = self.layer(child, None)?;
                layer.children.push(child_layer);
            }
            let transform = match top {
                Some(top) => multiply(top, transform),
                None => transform,
            };
            if transform != IDENTITY {
                layer.transform = Some(transform);
            }
        } else {
            layer = Layer::new(id.clone(), LayerKind::Svg);
            let bytes = self.fragment(index)?;
            let asset_id = format!("{id}.svg");
            let entry = AssetEntry {
                kind: AssetKind::Svg,
                href: format!("assets/{asset_id}"),
                sha256: Some(sha256_hex(&bytes)),
                role: AssetRole::Authored,
                derived_from: None,
                generated_regions: Vec::new(),
            };
            self.assets.insert(asset_id.clone(), (entry, bytes));
            layer.asset = Some(asset_id);
            if let Some(top) = top
                && top != IDENTITY
            {
                layer.transform = Some(top);
            }
        }
        layer.name = raw_id;
        layer.provenance = Some(Provenance {
            origin: Origin::Source,
            confidence: None,
            method: Some(format!("<{name}> of the source")),
        });
        Ok(layer)
    }
}

/// A layer document from an SVG's own structure: each element of the root
/// becomes a layer, and a `<g>` that only places its content (id,
/// transform, opacity) becomes a group of layers. Every part is a
/// self-contained SVG fragment carrying the definitions it uses. The
/// structure is labelled source-derived.
pub fn import_svg(svg: &[u8], source: ImportSource<'_>) -> Result<(LayeredAsset, Vec<String>)> {
    crate::reverse::validate_svg_document(svg, 0)?;
    let text =
        std::str::from_utf8(svg).map_err(|_| Error::InvalidInput("the SVG is not UTF-8".into()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let elements = parse(text)?;
    let root = elements
        .first()
        .ok_or_else(|| Error::InvalidInput("there is no <svg> element".into()))?;
    if elements.iter().any(|e| local(&e.name) == "style") {
        return Err(Error::InvalidInput(
            "the SVG has a <style> sheet, so its parts cannot be separated without it; write the styles as attributes (for example with docsvg transform) and import again".into(),
        ));
    }
    let numbers = |value: &str| -> Vec<f64> {
        unescape(value)
            .split([' ', ',', '\t', '\n'])
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.trim_end_matches("px").parse().ok())
            .collect()
    };
    let view_box = attribute(root, "viewBox").map(numbers);
    let (origin, width, height) = match view_box {
        Some(v) if v.len() == 4 && v[2] > 0.0 && v[3] > 0.0 => ((v[0], v[1]), v[2], v[3]),
        _ => {
            let w = attribute(root, "width")
                .map(numbers)
                .and_then(|v| v.first().copied());
            let h = attribute(root, "height")
                .map(numbers)
                .and_then(|v| v.first().copied());
            match (w, h) {
                (Some(w), Some(h)) if w > 0.0 && h > 0.0 => ((0.0, 0.0), w, h),
                _ => {
                    return Err(Error::InvalidInput(
                        "the SVG has neither a viewBox nor a width and height".into(),
                    ));
                }
            }
        }
    };
    let mut root_style = String::new();
    for (key, value) in &root.attributes {
        if !ROOT_PLACEMENT.contains(&key.as_str())
            && !key.starts_with("xmlns")
            && !key.contains(':')
            && !key.starts_with("data-")
        {
            let _ = write!(root_style, " {key}=\"{value}\"");
        }
    }
    let by_id = elements
        .iter()
        .enumerate()
        .filter_map(|(i, e)| attribute(e, "id").map(|id| (unescape(id).trim().to_string(), i)))
        .collect();
    let top_children: Vec<usize> = root
        .children
        .iter()
        .copied()
        .filter(|&c| {
            !SKIPPED.contains(&local(&elements[c].name)) && !elements[c].name.contains(':')
        })
        .collect();
    let mut importer = Importer {
        text,
        elements,
        by_id,
        root_style,
        width,
        height,
        used: BTreeSet::new(),
        n: 0,
        assets: BTreeMap::new(),
        notes: Vec::new(),
    };
    let top = (origin != (0.0, 0.0)).then_some([1.0, 0.0, 0.0, 1.0, -origin.0, -origin.1]);
    let mut layers = Vec::new();
    for child in top_children {
        layers.push(importer.layer(child, top)?);
    }
    if layers.is_empty() {
        return Err(Error::InvalidInput(
            "the SVG draws nothing to import".into(),
        ));
    }
    let mut notes = std::mem::take(&mut importer.notes);
    notes.push(format!(
        "{} part(s) taken from the source's own structure (source-derived, not inferred)",
        importer.assets.len()
    ));
    if matches!(source.kind, SourceKind::Document) {
        notes.push(
            "the groups are those the converter drew for the document's shapes, not the editing application's own layers".into(),
        );
    }
    let mut document = LayerDocument {
        schema: Some(super::SCHEMA_ID.into()),
        layer_asset: VERSION.into(),
        canvas: Canvas {
            width,
            height,
            background: None,
        },
        source: Some(Source {
            href: Some(source.href.clone()),
            sha256: sha256_hex(source.bytes),
            width: width.ceil().max(1.0) as u32,
            height: height.ceil().max(1.0) as u32,
            media_type: source.media_type.clone(),
            kind: source.kind,
        }),
        run: Some(RunSettings {
            adapter: "source-svg".into(),
            ..RunSettings::default()
        }),
        structure: Structure::SourceDerived,
        assets: BTreeMap::new(),
        layers,
        inference: Inference::default(),
    };
    let mut loaded = BTreeMap::new();
    for (id, (entry, bytes)) in importer.assets {
        let asset = LayeredAsset::understand_asset(AssetKind::Svg, bytes)
            .map_err(|e| Error::InvalidInput(format!("part {id} cannot stand alone: {e}")))?;
        document.assets.insert(id.clone(), entry);
        loaded.insert(id, asset);
    }
    let asset = LayeredAsset::from_parts(document, loaded, Some(source.bytes.to_vec()));
    Ok((asset, notes))
}

/// A layer document of one picture layer: the source as it is, with no
/// structure. Hand it to an adapter to infer parts.
pub fn import_flat(bytes: &[u8], href: &str) -> Result<LayeredAsset> {
    let loaded = LayeredAsset::understand_asset(AssetKind::Raster, bytes.to_vec())?;
    let mut layer = Layer::new("source", LayerKind::Image);
    layer.asset = Some("source".into());
    layer.provenance = Some(Provenance {
        origin: Origin::Source,
        confidence: None,
        method: Some("the source picture, unchanged".into()),
    });
    let mut assets = BTreeMap::new();
    assets.insert(
        "source".to_string(),
        AssetEntry {
            kind: AssetKind::Raster,
            href: href.to_string(),
            sha256: Some(loaded.sha256.clone()),
            role: AssetRole::Source,
            derived_from: None,
            generated_regions: Vec::new(),
        },
    );
    let document = LayerDocument {
        schema: Some(super::SCHEMA_ID.into()),
        layer_asset: VERSION.into(),
        canvas: Canvas {
            width: loaded.width,
            height: loaded.height,
            background: None,
        },
        source: Some(Source {
            href: Some(href.to_string()),
            sha256: loaded.sha256.clone(),
            width: loaded.width as u32,
            height: loaded.height as u32,
            media_type: loaded.media_type.to_string(),
            kind: SourceKind::FlatImage,
        }),
        run: None,
        structure: Structure::Flat,
        assets,
        layers: vec![layer],
        inference: Inference::default(),
    };
    let mut map = BTreeMap::new();
    map.insert("source".to_string(), loaded);
    Ok(LayeredAsset::from_parts(
        document,
        map,
        Some(bytes.to_vec()),
    ))
}
