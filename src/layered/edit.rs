//! Operations on layers: move, hide, show, recolour, replace text and trace.

use std::io::Cursor;

use serde::{Deserialize, Serialize};

use super::compose::{AttributeEdit, rewrite_svg};
use super::{
    AssetEntry, AssetKind, AssetRole, FillRule, LayerKind, LayeredAsset, Limits, LoadedAsset,
    Origin, PathSpec, Provenance, parse_color, sha256_hex,
};
use crate::ir::{IDENTITY, Matrix, Node, compose as multiply};
use crate::{Error, Result};

/// One change to one layer. Edits apply in order, all or none, to a copy:
/// the source picture and the assets other layers draw stay as they were.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Edit {
    /// Move the layer by `dx`, `dy` in its parent's units.
    Move {
        id: String,
        dx: f64,
        dy: f64,
    },
    Hide {
        id: String,
    },
    Show {
        id: String,
    },
    /// Replace the colour `from` (every colour when left out) with `to` in
    /// the layer and everything in it. Text, paths and SVG fragments change
    /// their paint; a picture changes the pixels of that colour, keeping
    /// their alpha, in a new asset.
    Recolor {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        to: String,
    },
    /// Replace the words of a text layer.
    ReplaceText {
        id: String,
        text: String,
    },
    /// Trace a picture layer's alpha matte into a path layer of one colour
    /// with the crate's raster tracer. Approximate: soft edges become a hard
    /// outline and every colour becomes the average one.
    Trace {
        id: String,
    },
}

impl Edit {
    pub fn id(&self) -> &str {
        match self {
            Self::Move { id, .. }
            | Self::Hide { id }
            | Self::Show { id }
            | Self::Recolor { id, .. }
            | Self::ReplaceText { id, .. }
            | Self::Trace { id } => id,
        }
    }
}

/// Apply `edits` to a copy of `asset`. Every edit names what it changed;
/// the result is validated before it is returned.
pub fn apply(
    asset: &LayeredAsset,
    edits: &[Edit],
    limits: &Limits,
) -> Result<(LayeredAsset, Vec<String>)> {
    let mut out = asset.clone();
    let mut notes = Vec::new();
    for edit in edits {
        let id = edit.id().to_string();
        if out.document.layer(&id).is_none() {
            return Err(Error::InvalidInput(format!("there is no layer {id}")));
        }
        match edit {
            Edit::Move { dx, dy, .. } => {
                if !(dx.is_finite() && dy.is_finite()) {
                    return Err(Error::InvalidInput("a move needs finite numbers".into()));
                }
                let layer = out.document.layer_mut(&id).expect("checked");
                let current = layer.transform.unwrap_or(IDENTITY);
                layer.transform = Some(multiply([1.0, 0.0, 0.0, 1.0, *dx, *dy], current));
                notes.push(format!("moved {id} by {dx}, {dy}"));
            }
            Edit::Hide { .. } | Edit::Show { .. } => {
                let show = matches!(edit, Edit::Show { .. });
                out.document.layer_mut(&id).expect("checked").visible = show;
                notes.push(format!("{} {id}", if show { "showed" } else { "hid" }));
            }
            Edit::Recolor { from, to, .. } => {
                let target = parse_color(to)
                    .ok_or_else(|| Error::InvalidInput(format!("{to:?} is not a colour")))?;
                let from_color =
                    match from {
                        Some(from) => Some(parse_color(from).ok_or_else(|| {
                            Error::InvalidInput(format!("{from:?} is not a colour"))
                        })?),
                        None => None,
                    };
                let changed = recolor_layer(&mut out, &id, from_color, to, target)?;
                if changed == 0 {
                    return Err(Error::InvalidInput(format!(
                        "layer {id} has no {} to recolour",
                        from.as_deref()
                            .map_or("colour".to_string(), |f| format!("colour {f}"))
                    )));
                }
                notes.push(format!(
                    "recoloured {changed} paint(s) or picture(s) in {id}{} to {to}",
                    from.as_deref()
                        .map(|f| format!(" from {f}"))
                        .unwrap_or_default()
                ));
            }
            Edit::ReplaceText { text, .. } => {
                let layer = out.document.layer_mut(&id).expect("checked");
                let Some(spec) = layer.text.as_mut() else {
                    return Err(Error::InvalidInput(format!(
                        "layer {id} is a {} layer, not text",
                        layer.kind.name()
                    )));
                };
                let before = std::mem::replace(&mut spec.content, text.clone());
                spec.recognition = None;
                layer.provenance = Some(Provenance {
                    origin: Origin::Edited,
                    confidence: None,
                    method: Some("text replaced".into()),
                });
                notes.push(format!("replaced the text of {id}: {before:?} → {text:?}"));
            }
            Edit::Trace { .. } => notes.push(trace_layer(&mut out, &id)?),
        }
    }
    out.ensure_valid(limits)?;
    Ok((out, notes))
}

fn same_rgb(a: svgtypes::Color, b: svgtypes::Color) -> bool {
    (a.red, a.green, a.blue) == (b.red, b.green, b.blue)
}

/// Replace a paint value: `Some(new)` when it is (or, without `from`, is any)
/// colour.
fn swap(value: &str, from: Option<svgtypes::Color>, to: &str) -> Option<String> {
    let color = parse_color(value)?;
    match from {
        Some(from) if !same_rgb(color, from) => None,
        _ => Some(to.to_string()),
    }
}

fn recolor_layer(
    asset: &mut LayeredAsset,
    id: &str,
    from: Option<svgtypes::Color>,
    to: &str,
    target: svgtypes::Color,
) -> Result<usize> {
    let layer = asset.document.layer(id).expect("checked").clone();
    let mut changed = 0;
    match layer.kind {
        LayerKind::Group => {
            for child in &layer.children {
                changed += recolor_layer(asset, &child.id, from, to, target)?;
            }
        }
        LayerKind::Text => {
            let layer = asset.document.layer_mut(id).expect("checked");
            let spec = layer.text.as_mut().expect("validated");
            if let Some(new) = swap(&spec.fill, from, to) {
                spec.fill = new;
                changed += 1;
            }
        }
        LayerKind::Path => {
            let layer = asset.document.layer_mut(id).expect("checked");
            for path in &mut layer.paths {
                if let Some(new) = swap(&path.fill, from, to) {
                    path.fill = new;
                    changed += 1;
                }
                if let Some(stroke) = &mut path.stroke
                    && let Some(new) = swap(stroke, from, to)
                {
                    *stroke = new;
                    changed += 1;
                }
            }
        }
        LayerKind::Svg => {
            let asset_id = layer.asset.clone().expect("validated");
            let loaded = asset.assets.get(&asset_id).expect("validated").clone();
            let mut count = 0usize;
            const PAINTS: &[&str] = &[
                "fill",
                "stroke",
                "stop-color",
                "flood-color",
                "lighting-color",
                "color",
            ];
            let text = rewrite_svg(&loaded.bytes, true, true, |_, key, raw| {
                let value = quick_xml::escape::unescape(raw)
                    .map(|v| v.into_owned())
                    .unwrap_or_else(|_| raw.to_string());
                if PAINTS.contains(&key) {
                    if let Some(new) = swap(&value, from, to) {
                        count += 1;
                        return AttributeEdit::Value(super::compose::escape(&new));
                    }
                } else if key == "style" {
                    let mut any = false;
                    let declarations: Vec<String> = value
                        .split(';')
                        .map(|declaration| {
                            if let Some((property, v)) = declaration.split_once(':')
                                && PAINTS.contains(&property.trim())
                                && let Some(new) = swap(v, from, to)
                            {
                                any = true;
                                count += 1;
                                return format!("{}:{new}", property.trim());
                            }
                            declaration.to_string()
                        })
                        .collect();
                    if any {
                        return AttributeEdit::Value(super::compose::escape(
                            &declarations.join(";"),
                        ));
                    }
                }
                AttributeEdit::Keep
            })
            .map_err(Error::InvalidInput)?;
            if count > 0 {
                let new_id = derive_asset(asset, &asset_id, id, AssetKind::Svg, text.into_bytes())?;
                asset.document.layer_mut(id).expect("checked").asset = Some(new_id);
            }
            changed += count;
        }
        LayerKind::Image => {
            let asset_id = layer.asset.clone().expect("validated");
            let loaded = asset.assets.get(&asset_id).expect("validated").clone();
            let mut image =
                crate::similarity::decode_reference(&loaded.bytes).map_err(Error::InvalidInput)?;
            let mut count = 0usize;
            for pixel in image.pixels_mut() {
                if pixel[3] == 0 {
                    continue;
                }
                let close = match from {
                    None => true,
                    Some(from) => {
                        let d = |a: u8, b: u8| (i16::from(a) - i16::from(b)).unsigned_abs();
                        d(pixel[0], from.red)
                            .max(d(pixel[1], from.green))
                            .max(d(pixel[2], from.blue))
                            <= 32
                    }
                };
                if close {
                    pixel[0] = target.red;
                    pixel[1] = target.green;
                    pixel[2] = target.blue;
                    count += 1;
                }
            }
            if count > 0 {
                let png = encode_png(image)?;
                let new_id = derive_asset(asset, &asset_id, id, AssetKind::Raster, png)?;
                asset.document.layer_mut(id).expect("checked").asset = Some(new_id);
                changed += 1;
            }
        }
    }
    Ok(changed)
}

pub(crate) fn encode_png(image: image::RgbaImage) -> Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| Error::InvalidInput(format!("PNG encoding failed: {e}")))?;
    Ok(out.into_inner())
}

/// Add an edited copy of asset `from` for layer `layer`, keeping the
/// original for every other layer that draws it.
fn derive_asset(
    asset: &mut LayeredAsset,
    from: &str,
    layer: &str,
    kind: AssetKind,
    bytes: Vec<u8>,
) -> Result<String> {
    let original = asset.document.assets.get(from).expect("validated").clone();
    let mut id = format!("{layer}.edited");
    let mut n = 2;
    while asset.document.assets.contains_key(&id) {
        id = format!("{layer}.edited{n}");
        n += 1;
    }
    let loaded: LoadedAsset = LayeredAsset::understand_asset(kind, bytes)?;
    let extension = if kind == AssetKind::Svg { "svg" } else { "png" };
    let href = if original
        .href
        .trim()
        .to_ascii_lowercase()
        .starts_with("data:")
    {
        super::compose::data_uri(&loaded)
    } else {
        let folder = std::path::Path::new(original.href.trim())
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .filter(|p| !p.is_empty());
        match folder {
            Some(folder) => format!("{folder}/{id}.{extension}"),
            None => format!("{id}.{extension}"),
        }
    };
    let role = if original.role.is_generated() {
        original.role
    } else {
        AssetRole::Derived
    };
    asset.document.assets.insert(
        id.clone(),
        AssetEntry {
            kind,
            href,
            sha256: Some(loaded.sha256.clone()),
            role,
            derived_from: Some(from.to_string()),
            generated_regions: if role.is_generated() {
                original.generated_regions
            } else {
                Vec::new()
            },
        },
    );
    debug_assert_eq!(sha256_hex(&loaded.bytes), loaded.sha256);
    asset.assets.insert(id.clone(), loaded);
    Ok(id)
}

fn collect_paths(nodes: &[Node], parent: Matrix, out: &mut Vec<(String, String, Matrix)>) {
    for node in nodes {
        match node {
            Node::Path {
                d,
                fill_rule,
                transform,
                ..
            } => out.push((d.clone(), fill_rule.clone(), multiply(parent, *transform))),
            Node::Group {
                nodes, transform, ..
            } => collect_paths(nodes, multiply(parent, *transform), out),
            _ => {}
        }
    }
}

fn trace_layer(asset: &mut LayeredAsset, id: &str) -> Result<String> {
    let layer = asset.document.layer(id).expect("checked").clone();
    if layer.kind != LayerKind::Image {
        return Err(Error::InvalidInput(format!(
            "only picture layers are traced; {id} is a {} layer",
            layer.kind.name()
        )));
    }
    let asset_id = layer.asset.clone().expect("validated");
    let loaded = asset.assets.get(&asset_id).expect("validated");
    if !loaded.transparent {
        return Err(Error::InvalidInput(format!(
            "{id} is an opaque picture; tracing follows an alpha matte, so it needs transparent pixels around the part"
        )));
    }
    let image = crate::similarity::decode_reference(&loaded.bytes).map_err(Error::InvalidInput)?;
    let (w, h) = (image.width() as usize, image.height() as usize);
    let mut grey = Vec::with_capacity(w * h);
    let (mut r, mut g, mut b, mut total) = (0f64, 0f64, 0f64, 0f64);
    let mut colours = std::collections::BTreeSet::new();
    for pixel in image.pixels() {
        grey.push(255 - pixel[3]);
        if pixel[3] > 0 {
            let a = f64::from(pixel[3]);
            r += f64::from(pixel[0]) * a;
            g += f64::from(pixel[1]) * a;
            b += f64::from(pixel[2]) * a;
            total += a;
            if pixel[3] >= 128 {
                colours.insert((pixel[0] >> 5, pixel[1] >> 5, pixel[2] >> 5));
            }
        }
    }
    if total == 0.0 {
        return Err(Error::InvalidInput(format!("{id} is fully transparent")));
    }
    let colour = format!(
        "#{:02x}{:02x}{:02x}",
        (r / total).round() as u8,
        (g / total).round() as u8,
        (b / total).round() as u8
    );
    let page = crate::vectorize::vectorize_tones(w, h, &grey, 1)?;
    let mut paths = Vec::new();
    collect_paths(&page.nodes, IDENTITY, &mut paths);
    if paths.is_empty() {
        return Err(Error::InvalidInput(format!(
            "{id} has no part opaque enough to trace"
        )));
    }
    let width = layer.width.unwrap_or(loaded.width);
    let height = layer.height.unwrap_or(loaded.height);
    let place = [
        width / w as f64,
        0.0,
        0.0,
        height / h as f64,
        layer.x,
        layer.y,
    ];
    let layer = asset.document.layer_mut(id).expect("checked");
    layer.kind = LayerKind::Path;
    layer.asset = None;
    layer.x = 0.0;
    layer.y = 0.0;
    layer.width = None;
    layer.height = None;
    layer.paths = paths
        .into_iter()
        .map(|(d, rule, transform)| PathSpec {
            d,
            fill: colour.clone(),
            fill_rule: if rule == "evenodd" {
                FillRule::Evenodd
            } else {
                FillRule::Nonzero
            },
            stroke: None,
            stroke_width: 1.0,
            transform: Some(multiply(place, transform)),
        })
        .collect();
    layer.provenance = Some(Provenance {
        origin: Origin::Traced,
        confidence: None,
        method: Some("docsvg raster tracer, one outline at half opacity".into()),
    });
    let mut note = format!(
        "traced {id} from asset {asset_id} into {} path(s) of {colour}; soft edges became a hard outline",
        layer.paths.len()
    );
    if colours.len() > 1 {
        note.push_str(&format!(", and its {} colours became one", colours.len()));
    }
    Ok(note)
}
