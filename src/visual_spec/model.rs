//! The visual spec document: what a one-page explanatory diagram says, kept
//! apart from where things go and what they point at.
//!
//! The sections are separate on purpose, so one can change without the
//! others: `elements` hold the content (text, the kind of shape, which asset
//! a picture shows, which elements a connector joins), `relations` the
//! meaning of the links between elements, `assets` where pictures come from,
//! and `placement` where each element sits. `data` and every element's `data`
//! carry the caller's input data through to the sidecar untouched.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The spec version this crate reads and writes.
pub const SPEC_VERSION: &str = "1.0";

/// A one-page explanatory diagram.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualSpec {
    /// The JSON Schema the document follows; ignored when read.
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Spec version, `"1.0"`.
    pub version: String,
    /// Unit of every length in the document.
    #[serde(default)]
    pub units: Units,
    /// The page: its size is the output size of every format.
    pub canvas: Canvas,
    #[serde(default, skip_serializing_if = "Theme::is_empty")]
    pub theme: Theme,
    #[serde(default, skip_serializing_if = "Meta::is_empty")]
    pub meta: Meta,
    /// Pictures the diagram shows, by asset id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assets: BTreeMap<String, Asset>,
    /// The content, in paint order: later elements are drawn above earlier ones.
    pub elements: Vec<Element>,
    /// What the links between elements mean. Connectors draw them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relations: Vec<Relation>,
    /// Where each element sits, by element id. A child's position is
    /// relative to its group.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub placement: BTreeMap<String, Placement>,
    /// The input data the diagram was made from, kept in the sidecar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    /// Medium-specific settings for external adapters, kept as they are.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Units {
    /// CSS pixels, 96 to the inch.
    #[default]
    Px,
    /// Points, 72 to the inch: the unit of the page model.
    Pt,
    Mm,
    In,
}

impl Units {
    /// Points per unit.
    #[must_use]
    pub fn points(self) -> f64 {
        match self {
            Self::Px => 0.75,
            Self::Pt => 1.0,
            Self::Mm => 72.0 / 25.4,
            Self::In => 72.0,
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Px => "px",
            Self::Pt => "pt",
            Self::Mm => "mm",
            Self::In => "in",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Canvas {
    pub width: f64,
    pub height: f64,
    /// Page colour: `#RRGGBB`, `#RGB`, a theme colour name, or `none`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// BCP 47 language of the text, such as `ja` or `en`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
}

impl Meta {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreset {
    #[default]
    Light,
    Dark,
    /// Black on white with no tints, for print and photocopies.
    Print,
}

/// Colours, type and spacing every element falls back on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<ThemePreset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    /// Line height as a multiple of the font size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corner_radius: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_width: Option<f64>,
    /// Space between a box's edge and its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<f64>,
    /// Colour overrides and additions by name: `background`, `surface`,
    /// `group`, `primary`, `on_primary`, `accent`, `text`, `muted`,
    /// `border`, `connector`, or any name of your own.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<String, String>,
}

impl Theme {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// Lays `other` over this theme: every field `other` sets wins, and its
    /// colours are added to these.
    pub fn merge(&mut self, other: &Theme) {
        if other.preset.is_some() {
            self.preset = other.preset;
        }
        if other.font_family.is_some() {
            self.font_family.clone_from(&other.font_family);
        }
        for (target, value) in [
            (&mut self.font_size, other.font_size),
            (&mut self.line_height, other.line_height),
            (&mut self.corner_radius, other.corner_radius),
            (&mut self.stroke_width, other.stroke_width),
            (&mut self.padding, other.padding),
        ] {
            if value.is_some() {
                *target = value;
            }
        }
        for (name, color) in &other.colors {
            self.colors.insert(name.clone(), color.clone());
        }
    }
}

/// A picture the diagram can show.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    /// A `data:` URI, or a path relative to the spec's folder. Remote URLs
    /// are not fetched.
    pub src: String,
    /// The type the caller expects, such as `image/png`; the bytes decide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// Where the picture came from and under what licence, kept as given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ElementKind {
    Text,
    Shape,
    Image,
    Group,
    Connector,
}

impl ElementKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Shape => "shape",
            Self::Image => "image",
            Self::Group => "group",
            Self::Connector => "connector",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    Rect,
    #[default]
    RoundedRect,
    Ellipse,
    Diamond,
    /// The element's `path`, in units relative to its frame's top-left corner.
    Path,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFit {
    /// The whole picture, as large as fits, centred.
    #[default]
    Contain,
    /// The frame filled, the picture cut to it.
    Cover,
    /// The picture stretched to the frame.
    Fill,
}

/// One piece of the diagram.
///
/// Which fields apply depends on `type`; the validator explains a field
/// given to a type that does not use it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Element {
    /// Unique across the document: letters, digits, `_` and `-`.
    pub id: String,
    #[serde(rename = "type")]
    pub kind: ElementKind,
    /// The words shown: a text element's text, a shape's or group's label,
    /// or a connector's label. `\n` starts a new line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// For shapes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<ShapeKind>,
    /// For `shape: path`: SVG path data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// For images: the asset id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<ImageFit>,
    /// Text alternative for an image, or a description of any element.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
    /// For groups.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Element>,
    /// For connectors: the element the line starts at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Endpoint>,
    /// For connectors: the element the line ends at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Endpoint>,
    /// For connectors: the relation the line draws. Its `from` and `to`
    /// stand in for the connector's own when those are left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing: Option<Routing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrow: Option<Arrow>,
    #[serde(default, skip_serializing_if = "Style::is_empty")]
    pub style: Style,
    /// The caller's data for this element, kept in the sidecar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl Element {
    /// An element of `kind` with nothing else set.
    #[must_use]
    pub fn new(id: impl Into<String>, kind: ElementKind) -> Self {
        Self {
            id: id.into(),
            kind,
            text: None,
            shape: None,
            path: None,
            asset: None,
            fit: None,
            alt: None,
            children: Vec::new(),
            from: None,
            to: None,
            relation: None,
            routing: None,
            arrow: None,
            style: Style::default(),
            data: None,
        }
    }
}

/// Where a connector attaches: an element id, or an id and a side.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Endpoint {
    Id(String),
    Anchored {
        element: String,
        #[serde(default)]
        side: Side,
    },
}

impl Endpoint {
    #[must_use]
    pub fn element(&self) -> &str {
        match self {
            Self::Id(id) => id,
            Self::Anchored { element, .. } => element,
        }
    }

    #[must_use]
    pub fn side(&self) -> Side {
        match self {
            Self::Id(_) => Side::Auto,
            Self::Anchored { side, .. } => *side,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    /// The side facing the other end.
    #[default]
    Auto,
    Top,
    Right,
    Bottom,
    Left,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Routing {
    #[default]
    Straight,
    /// Horizontal and vertical segments only.
    Elbow,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Arrow {
    None,
    Start,
    #[default]
    End,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontWeight {
    Normal,
    Bold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VerticalAlign {
    Top,
    Middle,
    Bottom,
}

/// What happens to text that does not fit its frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Overflow {
    /// Make the text smaller, down to 60 % of its size, then let it run over.
    Shrink,
    /// Cut it at the frame.
    Clip,
    /// Let it run over.
    Visible,
}

/// How an element looks. Colours are `#RRGGBB`, `#RGB`, a theme colour
/// name, or `none`; unset fields come from the theme.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Style {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_width: Option<f64>,
    /// Dash and gap lengths; empty or absent for a solid line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_dash: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_weight: Option<FontWeight>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<Align>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valign: Option<VerticalAlign>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overflow: Option<Overflow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corner_radius: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
}

impl Style {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// Lays `other` over this style: every field `other` sets wins.
    pub fn merge(&mut self, other: &Style) {
        macro_rules! take {
            ($($field:ident),*) => {
                $(if other.$field.is_some() {
                    self.$field.clone_from(&other.$field);
                })*
            };
        }
        take!(
            fill,
            stroke,
            stroke_width,
            stroke_dash,
            text_color,
            font_size,
            font_weight,
            italic,
            align,
            valign,
            overflow,
            corner_radius,
            padding,
            opacity
        );
    }
}

/// What a link between two elements means, apart from how it is drawn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relation {
    pub id: String,
    pub from: String,
    pub to: String,
    /// A word for the kind of link, such as `calls`, `reads` or `contains`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// Where an element sits and how big it is. `x` and `y` are relative to the
/// parent group's top-left corner, or to the canvas at the top level.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    /// For groups: lay out the children that have no `x` and `y`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<GroupLayout>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupLayout {
    pub direction: Direction,
    /// Space between children.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<f64>,
    /// Space between the group's edge and its children.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<f64>,
    /// For `grid`: children per row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Row,
    Column,
    Grid,
}

impl VisualSpec {
    /// Reads a spec from JSON text. Structural problems (a missing field, a
    /// field of the wrong type, an unknown field) come back as the parser's
    /// message with its line and column; [`super::validate`] explains the rest.
    pub fn from_json(text: &str) -> crate::Result<Self> {
        Ok(serde_json::from_str(text)?)
    }

    /// The spec as pretty-printed JSON, the form `docsvg compose` writes.
    pub fn to_json(&self) -> crate::Result<String> {
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    /// Every element, depth first in paint order, with its parent's id.
    #[must_use]
    pub fn walk(&self) -> Vec<(&Element, Option<&str>)> {
        fn visit<'a>(
            elements: &'a [Element],
            parent: Option<&'a str>,
            out: &mut Vec<(&'a Element, Option<&'a str>)>,
        ) {
            for element in elements {
                out.push((element, parent));
                visit(&element.children, Some(&element.id), out);
            }
        }
        let mut out = Vec::new();
        visit(&self.elements, None, &mut out);
        out
    }

    /// The element with `id`, wherever it is in the tree.
    #[must_use]
    pub fn find(&self, id: &str) -> Option<&Element> {
        self.walk()
            .into_iter()
            .find(|(element, _)| element.id == id)
            .map(|(element, _)| element)
    }

    /// The element with `id`, to change it.
    pub fn find_mut(&mut self, id: &str) -> Option<&mut Element> {
        fn visit<'a>(elements: &'a mut [Element], id: &str) -> Option<&'a mut Element> {
            for element in elements {
                if element.id == id {
                    return Some(element);
                }
                if let Some(found) = visit(&mut element.children, id) {
                    return Some(found);
                }
            }
            None
        }
        visit(&mut self.elements, id)
    }
}
