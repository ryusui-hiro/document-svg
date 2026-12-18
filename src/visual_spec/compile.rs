//! Turning a laid-out spec into the page model every writer reads, and the
//! sidecar that keeps what the drawing cannot say.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::assets::LoadedAsset;
use super::layout::{Frame, Layout, TextLayout};
use super::model::{
    Align, Element, ElementKind, ImageFit, Relation, SPEC_VERSION, ShapeKind, VisualSpec,
};
use super::theme::ResolvedTheme;
use crate::ir::{
    ClipPath, IDENTITY, LineCap, LineJoin, Node, Page, Paint, SourceMeta, Stroke, TextAnchor,
    TextRun,
};

/// The `source_format` of pages made from a visual spec.
pub const SOURCE_FORMAT: &str = "visual-spec";
/// What a sidecar file says it is.
pub const SIDECAR_FORMAT: &str = "document-svg.visual-spec.sidecar";

/// What the drawing cannot carry: every element with its id, frame, text
/// and data, the relations, the connectors' ends and routes, the assets, and
/// the input data. It is written beside every output so nothing has to be
/// read back out of path data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sidecar {
    pub format: String,
    pub spec_version: String,
    pub generator: String,
    pub units: String,
    pub canvas: SidecarCanvas,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    /// Every element, depth first in paint order.
    pub elements: Vec<SidecarElement>,
    pub relations: Vec<Relation>,
    pub assets: Vec<SidecarAsset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SidecarCanvas {
    /// In the spec's units.
    pub width: f64,
    pub height: f64,
    pub width_pt: f64,
    pub height_pt: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SidecarElement {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The `id` of the element's group in the SVG, and the shape name in
    /// PPTX; its parts are `ID.shape`, `ID.text.N`, `ID.line` and so on.
    pub svg_id: String,
    /// In the spec's units, relative to the canvas.
    pub frame: Frame,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The lines the text was broken into, and its size in points after
    /// any shrinking.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size_pt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    /// A connector's route in the spec's units, end to end.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SidecarAsset {
    pub id: String,
    /// The path the spec gave; `None` for an inline `data:` URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
    pub resolved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    pub bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_px: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_px: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Elements that show it.
    pub used_by: Vec<String>,
}

/// One drawn line of text, for checks after rendering.
#[derive(Clone, Debug)]
pub(crate) struct DrawnText {
    pub node_id: String,
    pub element: String,
    pub text: String,
    pub area: Frame,
    pub clip: bool,
}

pub(crate) struct Compiled {
    pub page: Page,
    pub sidecar: Sidecar,
    pub texts: Vec<DrawnText>,
    pub placeholders: Vec<String>,
}

pub(crate) fn compile(
    spec: &VisualSpec,
    theme: &ResolvedTheme,
    layout: &Layout,
    assets: &BTreeMap<String, LoadedAsset>,
) -> Compiled {
    let unit = spec.units.points();
    let width = spec.canvas.width * unit;
    let height = spec.canvas.height * unit;
    let mut page = Page::new(1, width, height, SOURCE_FORMAT);
    page.title = spec.meta.title.clone().unwrap_or_default();
    page.description = spec.meta.description.clone().unwrap_or_default();
    let mut compiler = Compiler {
        unit,
        theme,
        layout,
        assets,
        clips: Vec::new(),
        texts: Vec::new(),
        placeholders: Vec::new(),
    };
    if let Some(background) = theme.color(spec.canvas.background.as_deref(), "background") {
        page.nodes.push(Node::Path {
            id: "canvas".into(),
            d: rectangle(&Frame {
                x: 0.0,
                y: 0.0,
                width,
                height,
            }),
            fill_rule: String::new(),
            fill: Paint::solid(background),
            stroke: Stroke::default(),
            transform: IDENTITY,
            clip_id: None,
            meta: meta("canvas", "canvas", None),
        });
    }
    for element in &spec.elements {
        if let Some(node) = compiler.element(element) {
            page.nodes.push(node);
        }
    }
    page.clips = std::mem::take(&mut compiler.clips);
    page.drop_undrawable();
    let sidecar = sidecar(spec, layout, assets);
    Compiled {
        page,
        sidecar,
        texts: compiler.texts,
        placeholders: compiler.placeholders,
    }
}

struct Compiler<'a> {
    unit: f64,
    theme: &'a ResolvedTheme,
    layout: &'a Layout,
    assets: &'a BTreeMap<String, LoadedAsset>,
    clips: Vec<ClipPath>,
    texts: Vec<DrawnText>,
    placeholders: Vec<String>,
}

fn meta(id: &str, role: &str, alt: Option<&str>) -> SourceMeta {
    SourceMeta {
        kind: SOURCE_FORMAT.into(),
        source_id: id.into(),
        semantic_role: role.into(),
        alt_text: alt.unwrap_or_default().into(),
        ..SourceMeta::default()
    }
}

fn stroke(color: Option<String>, width: f64, dash: &[f64]) -> Stroke {
    match color {
        Some(color) if width > 0.0 => Stroke {
            paint: Paint::solid(color),
            width,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Miter,
            miter_limit: 4.0,
            dash_array: dash.to_vec(),
            dash_offset: 0.0,
        },
        _ => Stroke::default(),
    }
}

fn paint(color: Option<String>) -> Paint {
    color.map_or(Paint::None, Paint::solid)
}

impl Compiler<'_> {
    fn group(&self, element: &Element, nodes: Vec<Node>) -> Node {
        Node::Group {
            id: element.id.clone(),
            nodes,
            transform: IDENTITY,
            opacity: element.style.opacity.unwrap_or(1.0),
            clip_id: None,
            meta: meta(&element.id, element.kind.name(), element.alt.as_deref()),
        }
    }

    fn element(&mut self, element: &Element) -> Option<Node> {
        let frame = self.layout.frames.get(&element.id).copied()?;
        let style = &element.style;
        let unit_stroke =
            |value: Option<f64>, default: f64| value.map_or(default, |v| v * self.unit());
        let dash = style
            .stroke_dash
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|value| value * self.unit())
            .collect::<Vec<_>>();
        let mut nodes = Vec::new();
        match element.kind {
            ElementKind::Text => {
                if let Some(fill) = self.theme.color(style.fill.as_deref(), "none") {
                    nodes.push(self.shape_path(
                        element,
                        &rectangle(&frame),
                        Paint::solid(fill),
                        Stroke::default(),
                    ));
                }
                self.text(element, "text", &mut nodes);
            }
            ElementKind::Shape => {
                let kind = element.shape.unwrap_or_default();
                let radius = style
                    .corner_radius
                    .map_or(self.theme.corner_radius, |value| value * self.unit());
                let (d, transform) = match kind {
                    ShapeKind::Rect => (rectangle(&frame), IDENTITY),
                    ShapeKind::RoundedRect => (rounded_rectangle(&frame, radius), IDENTITY),
                    ShapeKind::Ellipse => (ellipse(&frame), IDENTITY),
                    ShapeKind::Diamond => (diamond(&frame), IDENTITY),
                    ShapeKind::Path => (
                        element.path.clone().unwrap_or_default(),
                        [self.unit(), 0.0, 0.0, self.unit(), frame.x, frame.y],
                    ),
                };
                let fill = self.theme.color(style.fill.as_deref(), "surface");
                let outline = stroke(
                    self.theme.color(style.stroke.as_deref(), "border"),
                    unit_stroke(style.stroke_width, self.theme.stroke_width),
                    &dash,
                );
                let mut path = self.shape_path(element, &d, paint(fill), outline);
                if let Node::Path { transform: t, .. } = &mut path {
                    *t = transform;
                }
                nodes.push(path);
                self.text(element, "text", &mut nodes);
            }
            ElementKind::Image => self.image(element, frame, &mut nodes),
            ElementKind::Group => {
                let fill = self.theme.color(style.fill.as_deref(), "group");
                let outline = stroke(
                    self.theme.color(style.stroke.as_deref(), "border"),
                    unit_stroke(style.stroke_width, self.theme.stroke_width * 0.8),
                    &dash,
                );
                if fill.is_some() || !matches!(outline.paint, Paint::None) {
                    let radius = style
                        .corner_radius
                        .map_or(self.theme.corner_radius, |value| value * self.unit());
                    nodes.push(self.shape_path(
                        element,
                        &rounded_rectangle(&frame, radius),
                        paint(fill),
                        outline,
                    ));
                }
                self.text(element, "text", &mut nodes);
                for child in &element.children {
                    if let Some(node) = self.element(child) {
                        nodes.push(node);
                    }
                }
            }
            ElementKind::Connector => self.connector(element, &dash, &mut nodes),
        }
        Some(self.group(element, nodes))
    }

    /// Points per spec unit: lengths in styles are in the spec's units.
    fn unit(&self) -> f64 {
        self.unit
    }

    fn shape_path(&self, element: &Element, d: &str, fill: Paint, outline: Stroke) -> Node {
        Node::Path {
            id: format!("{}.shape", element.id),
            d: d.to_owned(),
            fill_rule: String::new(),
            fill,
            stroke: outline,
            transform: IDENTITY,
            clip_id: None,
            meta: meta(&element.id, "shape", None),
        }
    }

    fn text_color(&self, element: &Element) -> String {
        let fallback = match element.kind {
            ElementKind::Shape if element.style.fill.as_deref() == Some("primary") => "on_primary",
            _ => "text",
        };
        self.theme
            .color(element.style.text_color.as_deref(), fallback)
            .unwrap_or_else(|| "#000000".into())
    }

    fn text(&mut self, element: &Element, part: &str, nodes: &mut Vec<Node>) {
        let Some(layout) = self.layout.texts.get(&element.id) else {
            return;
        };
        let clip_id = if layout.clip {
            let id = format!("{}.clip", element.id);
            self.clips.push(ClipPath {
                id: id.clone(),
                d: rectangle(&layout.area),
                transform: IDENTITY,
                fill_rule: "nonzero".into(),
                parent_id: None,
                additional_paths: Vec::new(),
            });
            Some(id)
        } else {
            None
        };
        let color = self.text_color(element);
        for (index, line) in layout.lines.iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let node_id = format!("{}.{part}.{index}", element.id);
            nodes.push(text_node(
                &node_id,
                &element.id,
                line,
                layout,
                index,
                &self.theme.font_family,
                &color,
                clip_id.clone(),
            ));
            self.texts.push(DrawnText {
                node_id,
                element: element.id.clone(),
                text: line.clone(),
                area: layout.area,
                clip: layout.clip,
            });
        }
    }

    fn image(&mut self, element: &Element, frame: Frame, nodes: &mut Vec<Node>) {
        let asset = element
            .asset
            .as_deref()
            .and_then(|asset| self.assets.get(asset));
        let Some(asset) = asset else {
            // A marked placeholder, so a missing picture is seen, not
            // silently left out.
            self.placeholders.push(element.id.clone());
            nodes.push(self.shape_path(
                element,
                &rectangle(&frame),
                Paint::solid("#FDECEC"),
                stroke(Some("#C62828".into()), 1.0, &[4.0, 3.0]),
            ));
            let label = format!(
                "missing picture: {}",
                element.asset.as_deref().unwrap_or("?")
            );
            let size = (frame.height / 4.0)
                .min(frame.width * 0.9 / super::layout::text_width(&label, 1.0, false).max(1.0))
                .clamp(4.0, 10.0);
            let layout = TextLayout {
                lines: vec![label.clone()],
                font_size: size,
                line_gap: size * 1.2,
                bold: false,
                italic: false,
                align: Align::Center,
                x: frame.x + frame.width / 2.0,
                first_baseline: frame.y + frame.height / 2.0 + size * 0.35,
                area: frame,
                clip: false,
            };
            nodes.push(text_node(
                &format!("{}.placeholder", element.id),
                &element.id,
                &label,
                &layout,
                0,
                &self.theme.font_family,
                "#C62828",
                None,
            ));
            return;
        };
        let fit = element.fit.unwrap_or_default();
        let (natural_width, natural_height) = (asset.width, asset.height);
        let scale = match fit {
            ImageFit::Contain => (frame.width / natural_width).min(frame.height / natural_height),
            ImageFit::Cover => (frame.width / natural_width).max(frame.height / natural_height),
            ImageFit::Fill => 1.0,
        };
        let (width, height) = if fit == ImageFit::Fill {
            (frame.width, frame.height)
        } else {
            (natural_width * scale, natural_height * scale)
        };
        let clip_id = if fit == ImageFit::Cover {
            let id = format!("{}.clip", element.id);
            self.clips.push(ClipPath {
                id: id.clone(),
                d: rectangle(&frame),
                transform: IDENTITY,
                fill_rule: "nonzero".into(),
                parent_id: None,
                additional_paths: Vec::new(),
            });
            Some(id)
        } else {
            None
        };
        nodes.push(Node::Image {
            id: format!("{}.image", element.id),
            href: asset.data_uri(),
            x: frame.x + (frame.width - width) / 2.0,
            y: frame.y + (frame.height - height) / 2.0,
            width,
            height,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id,
            meta: meta(
                &element.id,
                "image",
                element.alt.as_deref().or(element.asset.as_deref()),
            ),
        });
    }

    fn connector(&mut self, element: &Element, dash: &[f64], nodes: &mut Vec<Node>) {
        let Some(route) = self.layout.routes.get(&element.id) else {
            return;
        };
        let color = self
            .theme
            .color(element.style.stroke.as_deref(), "connector");
        let width = element
            .style
            .stroke_width
            .map_or(self.theme.stroke_width, |value| value * self.unit());
        let mut d = String::new();
        for (index, (x, y)) in route.line.iter().enumerate() {
            d.push_str(if index == 0 { "M" } else { " L" });
            d.push_str(&format!("{} {}", number(*x), number(*y)));
        }
        nodes.push(Node::Path {
            id: format!("{}.line", element.id),
            d,
            fill_rule: String::new(),
            fill: Paint::None,
            stroke: stroke(color.clone(), width, dash),
            transform: IDENTITY,
            clip_id: None,
            meta: meta(&element.id, "connector", None),
        });
        for (index, head) in route.heads.iter().enumerate() {
            let d = format!(
                "M{} {} L{} {} L{} {} Z",
                number(head[0].0),
                number(head[0].1),
                number(head[1].0),
                number(head[1].1),
                number(head[2].0),
                number(head[2].1)
            );
            nodes.push(Node::Path {
                id: format!("{}.arrow.{index}", element.id),
                d,
                fill_rule: String::new(),
                fill: paint(color.clone()),
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: None,
                meta: meta(&element.id, "arrowhead", None),
            });
        }
        if self.layout.texts.contains_key(&element.id)
            && let Some(frame) = self.layout.frames.get(&element.id)
        {
            let background = self
                .theme
                .color(element.style.fill.as_deref(), "background");
            if let Some(background) = background {
                nodes.push(self.shape_path(
                    element,
                    &rectangle(frame),
                    Paint::solid(background),
                    Stroke::default(),
                ));
            }
            self.text(element, "text", nodes);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn text_node(
    id: &str,
    element: &str,
    line: &str,
    layout: &TextLayout,
    index: usize,
    family: &str,
    color: &str,
    clip_id: Option<String>,
) -> Node {
    Node::Text {
        id: id.into(),
        x: layout.x,
        y: layout.first_baseline + layout.line_gap * index as f64,
        runs: vec![TextRun {
            text: line.into(),
            font_family: family.into(),
            font_size: layout.font_size,
            bold: layout.bold,
            italic: layout.italic,
            fill: Paint::solid(color),
            ..TextRun::default()
        }],
        anchor: match layout.align {
            Align::Start => TextAnchor::Start,
            Align::Center => TextAnchor::Middle,
            Align::End => TextAnchor::End,
        },
        transform: IDENTITY,
        opacity: 1.0,
        stroke: Stroke::default(),
        clip_id,
        meta: meta(element, "text", None),
    }
}

/// `value` with at most three decimals and no trailing zeros, written the
/// way every SVG writer here does (`crate::svg::number`).
pub(crate) fn number(value: f64) -> String {
    crate::svg::number(value, 3)
}

fn rectangle(frame: &Frame) -> String {
    format!(
        "M{} {} H{} V{} H{} Z",
        number(frame.x),
        number(frame.y),
        number(frame.x + frame.width),
        number(frame.y + frame.height),
        number(frame.x)
    )
}

const KAPPA: f64 = 0.552_284_749_830_793_4;

fn rounded_rectangle(frame: &Frame, radius: f64) -> String {
    let r = radius
        .min(frame.width / 2.0)
        .min(frame.height / 2.0)
        .max(0.0);
    if r <= 0.0 {
        return rectangle(frame);
    }
    let (x0, y0) = (frame.x, frame.y);
    let (x1, y1) = (frame.x + frame.width, frame.y + frame.height);
    let k = r * (1.0 - KAPPA);
    let n = number;
    format!(
        "M{} {} H{} C{} {} {} {} {} {} V{} C{} {} {} {} {} {} H{} C{} {} {} {} {} {} V{} C{} {} {} {} {} {} Z",
        n(x0 + r),
        n(y0),
        n(x1 - r),
        n(x1 - k),
        n(y0),
        n(x1),
        n(y0 + k),
        n(x1),
        n(y0 + r),
        n(y1 - r),
        n(x1),
        n(y1 - k),
        n(x1 - k),
        n(y1),
        n(x1 - r),
        n(y1),
        n(x0 + r),
        n(x0 + k),
        n(y1),
        n(x0),
        n(y1 - k),
        n(x0),
        n(y1 - r),
        n(y0 + r),
        n(x0),
        n(y0 + k),
        n(x0 + k),
        n(y0),
        n(x0 + r),
        n(y0),
    )
}

fn ellipse(frame: &Frame) -> String {
    let (rx, ry) = (frame.width / 2.0, frame.height / 2.0);
    let (cx, cy) = (frame.x + rx, frame.y + ry);
    let (kx, ky) = (rx * KAPPA, ry * KAPPA);
    let n = number;
    format!(
        "M{} {} C{} {} {} {} {} {} C{} {} {} {} {} {} C{} {} {} {} {} {} C{} {} {} {} {} {} Z",
        n(cx + rx),
        n(cy),
        n(cx + rx),
        n(cy + ky),
        n(cx + kx),
        n(cy + ry),
        n(cx),
        n(cy + ry),
        n(cx - kx),
        n(cy + ry),
        n(cx - rx),
        n(cy + ky),
        n(cx - rx),
        n(cy),
        n(cx - rx),
        n(cy - ky),
        n(cx - kx),
        n(cy - ry),
        n(cx),
        n(cy - ry),
        n(cx + kx),
        n(cy - ry),
        n(cx + rx),
        n(cy - ky),
        n(cx + rx),
        n(cy),
    )
}

fn diamond(frame: &Frame) -> String {
    let (cx, cy) = (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0);
    format!(
        "M{} {} L{} {} L{} {} L{} {} Z",
        number(cx),
        number(frame.y),
        number(frame.x + frame.width),
        number(cy),
        number(cx),
        number(frame.y + frame.height),
        number(frame.x),
        number(cy)
    )
}

fn sidecar(spec: &VisualSpec, layout: &Layout, assets: &BTreeMap<String, LoadedAsset>) -> Sidecar {
    let unit = spec.units.points();
    let round = |value: f64| (value / unit * 1000.0).round() / 1000.0;
    let mut elements = Vec::new();
    let mut used: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (element, parent) in spec.walk() {
        let frame = layout.frames.get(&element.id).map_or(
            Frame {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
            |frame| frame.in_units(unit),
        );
        let text = layout.texts.get(&element.id);
        let route = layout.routes.get(&element.id);
        if let Some(asset) = &element.asset
            && element.kind == ElementKind::Image
        {
            used.entry(asset.clone())
                .or_default()
                .push(element.id.clone());
        }
        elements.push(SidecarElement {
            id: element.id.clone(),
            kind: element.kind.name().into(),
            parent: parent.map(str::to_owned),
            svg_id: element.id.clone(),
            frame,
            text: element.text.clone(),
            lines: text.map(|text| text.lines.clone()).unwrap_or_default(),
            font_size_pt: text.map(|text| (text.font_size * 1000.0).round() / 1000.0),
            asset: element
                .asset
                .clone()
                .filter(|_| element.kind == ElementKind::Image),
            alt: element.alt.clone(),
            from: route.map(|route| route.from.clone()),
            to: route.map(|route| route.to.clone()),
            relation: route.and_then(|route| route.relation.clone()),
            points: route
                .map(|route| {
                    route
                        .full
                        .iter()
                        .map(|(x, y)| [round(*x), round(*y)])
                        .collect()
                })
                .unwrap_or_default(),
            data: element.data.clone(),
        });
    }
    let mut seen = HashSet::new();
    let assets = spec
        .assets
        .iter()
        .filter(|(id, _)| seen.insert((*id).clone()))
        .map(|(id, asset)| {
            let loaded = assets.get(id);
            SidecarAsset {
                id: id.clone(),
                src: (!asset.src.trim_start().starts_with("data:")).then(|| asset.src.clone()),
                resolved: loaded.is_some(),
                media_type: loaded
                    .map(|loaded| loaded.media_type.to_owned())
                    .or_else(|| asset.media_type.clone()),
                bytes: loaded.map_or(0, |loaded| loaded.bytes.len()),
                width_px: loaded.map(|loaded| loaded.width),
                height_px: loaded.map(|loaded| loaded.height),
                source: asset.source.clone(),
                used_by: used.remove(id).unwrap_or_default(),
            }
        })
        .collect();
    Sidecar {
        format: SIDECAR_FORMAT.into(),
        spec_version: SPEC_VERSION.into(),
        generator: format!("document-svg {}", env!("CARGO_PKG_VERSION")),
        units: spec.units.name().into(),
        canvas: SidecarCanvas {
            width: spec.canvas.width,
            height: spec.canvas.height,
            width_pt: spec.canvas.width * unit,
            height_pt: spec.canvas.height * unit,
        },
        title: spec.meta.title.clone(),
        lang: spec.meta.lang.clone(),
        elements,
        relations: spec.relations.clone(),
        assets,
        data: spec.data.clone(),
        extensions: spec.extensions.clone(),
    }
}

#[cfg(test)]
mod number_tests {
    use super::number;

    #[test]
    fn spec_numbers_keep_three_decimals_and_stay_readable_svg() {
        assert_eq!(number(12.3456), "12.346");
        assert_eq!(number(0.0625), "0.063");
        assert_eq!(number(2.5), "2.5");
        assert_eq!(number(3.0), "3");
        assert_eq!(number(-0.0), "0");
        assert_eq!(number(-0.0004), "0");
        // These were written as `NaN` and `inf`, which no SVG reader accepts.
        assert_eq!(number(f64::NAN), "0");
        assert_eq!(number(f64::INFINITY), "0");
        assert_eq!(number(f64::NEG_INFINITY), "0");
    }
}
