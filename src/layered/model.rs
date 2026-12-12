//! The layer asset format, as `schemas/layer-asset-1.0.schema.json` writes it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ir::Matrix;

/// A layered design asset: the canvas, the source it was made from, how it
/// was made, its assets and its layers in paint order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LayerDocument {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Always [`super::VERSION`].
    pub layer_asset: String,
    pub canvas: Canvas,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunSettings>,
    pub structure: Structure,
    #[serde(default)]
    pub assets: BTreeMap<String, AssetEntry>,
    /// Paint order: the first layer is at the bottom.
    pub layers: Vec<Layer>,
    #[serde(default, skip_serializing_if = "Inference::is_empty")]
    pub inference: Inference,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Canvas {
    pub width: f64,
    pub height: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Source {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub media_type: String,
    pub kind: SourceKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceKind {
    FlatImage,
    Svg,
    Document,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunSettings {
    pub adapter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub settings: serde_json::Map<String, serde_json::Value>,
}

/// Where the layer structure came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Structure {
    /// The source document's own groups.
    SourceDerived,
    /// A guess by an adapter; never the designer's own layers.
    Inferred,
    /// Written by a person.
    Authored,
    /// One picture, no structure.
    Flat,
}

impl Structure {
    pub fn name(self) -> &'static str {
        match self {
            Self::SourceDerived => "source-derived",
            Self::Inferred => "inferred",
            Self::Authored => "authored",
            Self::Flat => "flat",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AssetEntry {
    pub kind: AssetKind,
    pub href: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub role: AssetRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derived_from: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generated_regions: Vec<Region>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetKind {
    Raster,
    Svg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetRole {
    Source,
    Matte,
    Inpainted,
    Generated,
    Authored,
    Derived,
}

impl AssetRole {
    /// The asset holds pixels or art a model made up rather than took from
    /// the source.
    pub fn is_generated(self) -> bool {
        matches!(self, Self::Inpainted | Self::Generated)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayerKind {
    Image,
    Text,
    Path,
    Svg,
    Group,
}

impl LayerKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Text => "text",
            Self::Path => "path",
            Self::Svg => "svg",
            Self::Group => "group",
        }
    }
}

fn one() -> f64 {
    1.0
}

fn yes() -> bool {
    true
}

fn is_one(value: &f64) -> bool {
    *value == 1.0
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

/// One layer. Which fields apply depends on `kind`; validation names a field
/// that is missing or does not belong.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub kind: LayerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub x: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<TextSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<PathSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<Matrix>,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub opacity: f64,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub visible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<Clip>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<Mask>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<Provenance>,
}

impl Layer {
    /// An empty layer of `kind`, for adapters and importers to fill in.
    pub fn new(id: impl Into<String>, kind: LayerKind) -> Self {
        Self {
            id: id.into(),
            name: None,
            kind,
            asset: None,
            x: 0.0,
            y: 0.0,
            width: None,
            height: None,
            text: None,
            paths: Vec::new(),
            children: Vec::new(),
            transform: None,
            opacity: 1.0,
            visible: true,
            clip: None,
            mask: None,
            provenance: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Clip {
    pub d: String,
    #[serde(default, skip_serializing_if = "FillRule::is_nonzero")]
    pub fill_rule: FillRule,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FillRule {
    #[default]
    Nonzero,
    Evenodd,
}

impl FillRule {
    fn is_nonzero(&self) -> bool {
        *self == Self::Nonzero
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Nonzero => "nonzero",
            Self::Evenodd => "evenodd",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mask {
    pub asset: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub x: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, rename = "type", skip_serializing_if = "MaskType::is_alpha")]
    pub mask_type: MaskType,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MaskType {
    #[default]
    Alpha,
    Luminance,
}

impl MaskType {
    fn is_alpha(&self) -> bool {
        *self == Self::Alpha
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Source,
    Inferred,
    Generated,
    Traced,
    Authored,
    Edited,
}

fn default_line_height() -> f64 {
    1.2
}

fn is_default_line_height(value: &f64) -> bool {
    *value == 1.2
}

fn default_fill() -> String {
    "#000000".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TextSpec {
    pub content: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub x: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub y: f64,
    pub font: Font,
    #[serde(default = "default_fill")]
    pub fill: String,
    #[serde(default, skip_serializing_if = "Anchor::is_start")]
    pub anchor: Anchor,
    #[serde(
        default = "default_line_height",
        skip_serializing_if = "is_default_line_height"
    )]
    pub line_height: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub letter_spacing: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recognition: Option<Recognition>,
}

fn default_weight() -> u16 {
    400
}

fn is_default_weight(value: &u16) -> bool {
    *value == 400
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Font {
    pub family: String,
    pub size: f64,
    #[serde(default = "default_weight", skip_serializing_if = "is_default_weight")]
    pub weight: u16,
    #[serde(default, skip_serializing_if = "FontStyle::is_normal")]
    pub style: FontStyle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontStyle {
    #[default]
    Normal,
    Italic,
}

impl FontStyle {
    fn is_normal(&self) -> bool {
        *self == Self::Normal
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Anchor {
    #[default]
    Start,
    Middle,
    End,
}

impl Anchor {
    fn is_start(&self) -> bool {
        *self == Self::Start
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Middle => "middle",
            Self::End => "end",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recognition {
    pub confidence: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PathSpec {
    pub d: String,
    #[serde(default = "default_fill")]
    pub fill: String,
    #[serde(default, skip_serializing_if = "FillRule::is_nonzero")]
    pub fill_rule: FillRule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub stroke_width: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<Matrix>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inference {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub splits: Vec<Split>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl Inference {
    pub fn is_empty(&self) -> bool {
        self.splits.is_empty() && self.notes.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Split {
    pub layers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    pub reason: String,
}

impl LayerDocument {
    /// Parse a layer document. Only JSON syntax and field types are checked
    /// here; [`super::LayeredAsset`] checks the rest.
    pub fn from_json(text: &str) -> crate::Result<Self> {
        serde_json::from_str(text).map_err(crate::Error::Json)
    }

    /// The document as indented JSON.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).unwrap_or_default();
        text.push('\n');
        text
    }

    /// Every layer, depth first in paint order, with the ids of its
    /// ancestors.
    pub fn walk(&self) -> Vec<(Vec<String>, &Layer)> {
        fn visit<'a>(
            layers: &'a [Layer],
            ancestors: &mut Vec<String>,
            out: &mut Vec<(Vec<String>, &'a Layer)>,
        ) {
            for layer in layers {
                out.push((ancestors.clone(), layer));
                ancestors.push(layer.id.clone());
                visit(&layer.children, ancestors, out);
                ancestors.pop();
            }
        }
        let mut out = Vec::new();
        visit(&self.layers, &mut Vec::new(), &mut out);
        out
    }

    /// The layer with `id`.
    pub fn layer(&self, id: &str) -> Option<&Layer> {
        fn find<'a>(layers: &'a [Layer], id: &str) -> Option<&'a Layer> {
            layers.iter().find_map(|layer| {
                (layer.id == id)
                    .then_some(layer)
                    .or_else(|| find(&layer.children, id))
            })
        }
        find(&self.layers, id)
    }

    /// The layer with `id`, to change.
    pub fn layer_mut(&mut self, id: &str) -> Option<&mut Layer> {
        fn find<'a>(layers: &'a mut [Layer], id: &str) -> Option<&'a mut Layer> {
            for layer in layers {
                if layer.id == id {
                    return Some(layer);
                }
                if let Some(found) = find(&mut layer.children, id) {
                    return Some(found);
                }
            }
            None
        }
        find(&mut self.layers, id)
    }

    /// The ids of the layers that hold `id`, outermost first, or `None` when
    /// there is no such layer.
    pub fn ancestors(&self, id: &str) -> Option<Vec<String>> {
        self.walk()
            .into_iter()
            .find(|(_, layer)| layer.id == id)
            .map(|(ancestors, _)| ancestors)
    }
}
