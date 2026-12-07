//! Read one SVG page into the scene the editable writers rebuild.
//!
//! A scene is the page's shapes, text, images and groups in page points, with
//! the origin at the top-left corner and y pointing down. It is what lets the
//! PPTX, DOCX and draw.io writers turn a drawing back into objects a person
//! can select and edit instead of one picture.
//!
//! The reader covers the subset of SVG that converters and drawing tools
//! write: basic shapes and paths, solid and gradient paint, strokes, simple
//! CSS, transforms, `<use>`, text and raster images. Anything it cannot
//! represent faithfully — filters, masks, clipping that is not a plain
//! rectangle, patterns, text on a path, nested viewports — becomes a picture of
//! just that element, rendered by resvg, so the page still looks right. Every
//! such element is counted by reason, so the report can say what stayed a
//! picture instead of implying the page became fully editable.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::str::FromStr;

use base64::Engine;
use resvg::usvg::{self, roxmltree};

use crate::error::{Error, Result};

const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";
/// Groups nested deeper than this are kept as one picture rather than walked.
const MAX_GROUP_DEPTH: usize = 64;
/// `<use>` chains longer than this are cut, which also stops a cycle.
const MAX_USE_DEPTH: usize = 16;
/// Elements visited, counting each `<use>` expansion again; past this the
/// whole page stays a picture.
const MAX_VISITED_ELEMENTS: usize = 200_000;
/// Elements turned into pictures on one page; past this the whole page stays
/// one picture, which is both smaller and closer to the original.
const MAX_ELEMENT_PICTURES: usize = 64;
/// Combined size of the per-element picture documents of one page.
const MAX_PICTURE_BYTES: usize = 64 * 1024 * 1024;
/// Coordinates beyond this many points from the page are clamped, so no
/// writer has to cope with values its format cannot store.
const MAX_COORDINATE: f64 = 1.0e7;
const KAPPA: f64 = 0.552_284_749_830_793_4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Point {
    pub x: f64,
    pub y: f64,
}

/// An axis-aligned box in page points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bounds {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Bounds {
    pub(crate) const EMPTY: Self = Self {
        x0: f64::INFINITY,
        y0: f64::INFINITY,
        x1: f64::NEG_INFINITY,
        y1: f64::NEG_INFINITY,
    };

    fn include(&mut self, point: Point) {
        self.x0 = self.x0.min(point.x);
        self.y0 = self.y0.min(point.y);
        self.x1 = self.x1.max(point.x);
        self.y1 = self.y1.max(point.y);
    }

    pub(crate) fn union(&mut self, other: &Bounds) {
        if other.is_valid() {
            self.x0 = self.x0.min(other.x0);
            self.y0 = self.y0.min(other.y0);
            self.x1 = self.x1.max(other.x1);
            self.y1 = self.y1.max(other.y1);
        }
    }

    pub(crate) fn is_valid(&self) -> bool {
        self.x0.is_finite()
            && self.y0.is_finite()
            && self.x1.is_finite()
            && self.y1.is_finite()
            && self.x1 >= self.x0
            && self.y1 >= self.y0
    }

    pub(crate) fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    pub(crate) fn height(&self) -> f64 {
        self.y1 - self.y0
    }

    fn contains(&self, other: &Bounds, tolerance: f64) -> bool {
        other.x0 >= self.x0 - tolerance
            && other.y0 >= self.y0 - tolerance
            && other.x1 <= self.x1 + tolerance
            && other.y1 <= self.y1 + tolerance
    }
}

/// A 2D affine transform, `x' = a·x + c·y + e`, `y' = b·x + d·y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Affine {
    pub(crate) const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    fn translate(x: f64, y: f64) -> Self {
        Self {
            e: x,
            f: y,
            ..Self::IDENTITY
        }
    }

    fn scale(x: f64, y: f64) -> Self {
        Self {
            a: x,
            d: y,
            ..Self::IDENTITY
        }
    }

    /// `self ∘ inner`: apply `inner` first, then `self`.
    pub(crate) fn then(&self, inner: &Affine) -> Affine {
        Affine {
            a: self.a * inner.a + self.c * inner.b,
            b: self.b * inner.a + self.d * inner.b,
            c: self.a * inner.c + self.c * inner.d,
            d: self.b * inner.c + self.d * inner.d,
            e: self.a * inner.e + self.c * inner.f + self.e,
            f: self.b * inner.e + self.d * inner.f + self.f,
        }
    }

    pub(crate) fn apply(&self, x: f64, y: f64) -> Point {
        Point {
            x: self.a * x + self.c * y + self.e,
            y: self.b * x + self.d * y + self.f,
        }
    }

    fn determinant(&self) -> f64 {
        self.a * self.d - self.b * self.c
    }

    /// The factor lengths are scaled by, averaged over both axes.
    pub(crate) fn scale_factor(&self) -> f64 {
        self.determinant().abs().sqrt()
    }

    /// Clockwise rotation in degrees, page y pointing down.
    pub(crate) fn rotation_degrees(&self) -> f64 {
        self.b.atan2(self.a).to_degrees()
    }

    fn is_finite(&self) -> bool {
        [self.a, self.b, self.c, self.d, self.e, self.f]
            .iter()
            .all(|value| value.is_finite())
    }

    /// Rotation and per-axis scale only, nothing mirrored or sheared.
    fn is_orthogonal(&self) -> bool {
        let x_length = self.a.hypot(self.b);
        let y_length = self.c.hypot(self.d);
        let dot = self.a * self.c + self.b * self.d;
        self.determinant() > 0.0 && dot.abs() <= 1e-6 * x_length * y_length
    }

    /// Rotation and one uniform scale.
    fn is_similarity(&self) -> bool {
        let x_length = self.a.hypot(self.b);
        let y_length = self.c.hypot(self.d);
        self.is_orthogonal() && (x_length - y_length).abs() <= 1e-3 * x_length.max(y_length)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// Opacity from 0 to 1, already multiplied by every opacity that applies.
    pub a: f64,
}

impl Rgba {
    const BLACK: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 1.0,
    };

    pub(crate) fn hex(&self) -> String {
        format!("{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    fn with_alpha(self, alpha: f64) -> Self {
        Self {
            a: (self.a * alpha).clamp(0.0, 1.0),
            ..self
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Gradient {
    pub radial: bool,
    /// Direction of a linear gradient, clockwise from +x in page space.
    pub angle: f64,
    pub stops: Vec<(f64, Rgba)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Paint {
    Solid(Rgba),
    Gradient(Gradient),
}

impl Paint {
    /// One colour standing for the paint, for targets without gradients.
    pub(crate) fn representative(&self) -> Rgba {
        match self {
            Self::Solid(color) => *color,
            Self::Gradient(gradient) => gradient
                .stops
                .first()
                .map(|(_, color)| *color)
                .unwrap_or(Rgba::BLACK),
        }
    }

    fn with_alpha(self, alpha: f64) -> Self {
        match self {
            Self::Solid(color) => Self::Solid(color.with_alpha(alpha)),
            Self::Gradient(mut gradient) => {
                for (_, color) in &mut gradient.stops {
                    *color = color.with_alpha(alpha);
                }
                Self::Gradient(gradient)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineCap {
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineJoin {
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stroke {
    pub paint: Paint,
    /// Width in page points.
    pub width: f64,
    /// Dash and gap lengths in page points; empty for a solid line.
    pub dash: Vec<f64>,
    pub cap: LineCap,
    pub join: LineJoin,
    pub arrow_start: bool,
    pub arrow_end: bool,
    /// What the marker at each end looks like, when there is one.
    pub start_marker: Marker,
    pub end_marker: Marker,
}

/// The shape of a line marker, as far as targets with a fixed set of line
/// ends can draw it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MarkerKind {
    /// A filled triangle, or a marker of any shape read as one.
    #[default]
    Triangle,
    /// An open "V" drawn with strokes.
    Open,
    /// A dot or other ellipse.
    Oval,
    /// A diamond centred on the end of the line.
    Diamond,
}

/// A line marker: its shape, and its length along the line and width across
/// it, in multiples of the line's width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Marker {
    pub kind: MarkerKind,
    pub length: f64,
    pub width: f64,
    /// Whether the marker's shape was recognised rather than assumed.
    pub recognised: bool,
}

impl Default for Marker {
    fn default() -> Self {
        Self {
            kind: MarkerKind::Triangle,
            length: 3.0,
            width: 3.0,
            recognised: false,
        }
    }
}

/// A drop shadow read from an SVG filter that only draws a shadow under the
/// element: an offset, a Gaussian blur and one colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shadow {
    /// Offset in page points.
    pub dx: f64,
    pub dy: f64,
    /// The blur's standard deviation in page points.
    pub blur: f64,
    pub color: Rgba,
}

/// The outline an image is cut to, from the shape a pattern image fill
/// filled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ImageGeometry {
    Rect,
    /// Corner radius in page points.
    RoundRect(f64),
    Ellipse,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Segment {
    Move(Point),
    Line(Point),
    Cubic(Point, Point, Point),
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ShapeKind {
    Rect,
    /// A rounded rectangle; the corner radius is in page points.
    RoundRect(f64),
    Ellipse,
    Line,
    Path,
}

#[derive(Clone, Debug)]
pub(crate) struct Shape {
    pub id: Option<String>,
    pub kind: ShapeKind,
    /// Geometry in page points.
    pub segments: Vec<Segment>,
    pub bounds: Bounds,
    pub fill: Option<Paint>,
    pub stroke: Option<Stroke>,
    pub shadow: Option<Shadow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Anchor {
    Start,
    Middle,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shift {
    Baseline,
    Super,
    Sub,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextRun {
    pub text: String,
    pub family: String,
    /// Font size in page points.
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Rgba,
    pub shift: Shift,
}

#[derive(Clone, Debug)]
pub(crate) struct TextLine {
    /// The anchor point on the baseline, in page points.
    pub origin: Point,
    pub anchor: Anchor,
    pub runs: Vec<TextRun>,
}

impl TextLine {
    #[cfg(test)]
    pub(crate) fn text(&self) -> String {
        self.runs.iter().map(|run| run.text.as_str()).collect()
    }

    pub(crate) fn max_size(&self) -> f64 {
        self.runs.iter().map(|run| run.size).fold(0.0, f64::max)
    }

    /// An estimate of the line's advance width in points. The real width needs
    /// the font, which the target application picks; this is only used to
    /// size and align the box the text sits in.
    pub(crate) fn estimated_width(&self) -> f64 {
        self.runs
            .iter()
            .map(|run| {
                let monospace = run.family.to_ascii_lowercase().contains("mono")
                    || run.family.to_ascii_lowercase().contains("courier");
                let factor = if run.bold { 1.06 } else { 1.0 };
                run.text
                    .chars()
                    .map(|character| {
                        if monospace {
                            0.6
                        } else {
                            character_width(character)
                        }
                    })
                    .sum::<f64>()
                    * run.size
                    * factor
            })
            .sum()
    }
}

fn character_width(character: char) -> f64 {
    match character {
        ' ' => 0.28,
        'i' | 'j' | 'l' | 'I' | '.' | ',' | ':' | ';' | '\'' | '!' | '|' => 0.26,
        'f' | 't' | 'r' | '(' | ')' | '[' | ']' | '-' => 0.36,
        'm' | 'w' => 0.82,
        'M' | 'W' => 0.88,
        '0'..='9' => 0.556,
        'A'..='Z' => 0.67,
        'a'..='z' => 0.52,
        _ if is_wide(character) => 1.0,
        _ => 0.58,
    }
}

fn is_wide(character: char) -> bool {
    matches!(u32::from(character),
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF | 0xA000..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD)
}

#[derive(Clone, Debug)]
pub(crate) struct TextBlock {
    pub id: Option<String>,
    pub lines: Vec<TextLine>,
    /// Clockwise rotation in degrees around each line's origin.
    pub rotation: f64,
    pub source: Range<usize>,
}

impl TextBlock {
    /// Where the text roughly sits, from estimated widths.
    pub(crate) fn bounds(&self) -> Bounds {
        let mut bounds = Bounds::EMPTY;
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        for line in &self.lines {
            let size = line.max_size();
            let width = line.estimated_width();
            let left = match line.anchor {
                Anchor::Start => 0.0,
                Anchor::Middle => -width / 2.0,
                Anchor::End => -width,
            };
            for (dx, dy) in [
                (left, -size * 0.92),
                (left + width, -size * 0.92),
                (left, size * 0.28),
                (left + width, size * 0.28),
            ] {
                bounds.include(Point {
                    x: line.origin.x + dx * cos - dy * sin,
                    y: line.origin.y + dx * sin + dy * cos,
                });
            }
        }
        bounds
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImageFormat {
    Png,
    Jpeg,
    Gif,
}

impl ImageFormat {
    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Gif => "gif",
        }
    }

    pub(crate) fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ImageItem {
    pub data: Vec<u8>,
    pub format: ImageFormat,
    /// Centre of the placed image in page points.
    pub center: Point,
    /// Unrotated size in page points.
    pub width: f64,
    pub height: f64,
    pub rotation: f64,
    pub opacity: f64,
    /// Fractions cut from the left, top, right and bottom edges, for
    /// `preserveAspectRatio="… slice"`.
    pub crop: Option<[f64; 4]>,
    /// The outline the image is cut to: a rectangle, unless the image came
    /// from a pattern fill of a rounded rectangle or an ellipse.
    pub geometry: ImageGeometry,
    /// The outline drawn around the image, from that shape's stroke.
    pub outline: Option<Box<Stroke>>,
    pub shadow: Option<Shadow>,
    pub source: Range<usize>,
}

impl ImageItem {
    pub(crate) fn bounds(&self) -> Bounds {
        rotated_box_bounds(self.center, self.width, self.height, self.rotation)
    }
}

pub(crate) fn rotated_box_bounds(center: Point, width: f64, height: f64, rotation: f64) -> Bounds {
    let (sin, cos) = rotation.to_radians().sin_cos();
    let mut bounds = Bounds::EMPTY;
    for (dx, dy) in [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)] {
        let x = dx * width;
        let y = dy * height;
        bounds.include(Point {
            x: center.x + x * cos - y * sin,
            y: center.y + x * sin + y * cos,
        });
    }
    bounds
}

/// One element kept as a picture, with the reason it could not be rebuilt.
#[derive(Clone, Debug)]
pub(crate) struct Picture {
    /// A standalone SVG document showing only this element.
    pub svg: Vec<u8>,
    pub bounds: Bounds,
    pub reason: &'static str,
}

#[derive(Clone, Debug)]
pub(crate) struct Group {
    pub id: Option<String>,
    pub children: Vec<Item>,
}

#[derive(Clone, Debug)]
pub(crate) enum Item {
    Shape(Shape),
    Text(TextBlock),
    Image(ImageItem),
    Group(Group),
    Picture(Picture),
}

impl Item {
    pub(crate) fn bounds(&self) -> Bounds {
        match self {
            Self::Shape(shape) => shape.bounds,
            Self::Text(text) => text.bounds(),
            Self::Image(image) => image.bounds(),
            Self::Picture(picture) => picture.bounds,
            Self::Group(group) => {
                let mut bounds = Bounds::EMPTY;
                for child in &group.children {
                    bounds.union(&child.bounds());
                }
                bounds
            }
        }
    }
}

/// Counts of what a scene holds.
#[cfg(test)]
#[derive(Clone, Debug, Default)]
pub(crate) struct SceneCounts {
    pub shapes: usize,
    pub texts: usize,
    pub images: usize,
    pub groups: usize,
    pub pictures: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Scene {
    pub width: f64,
    pub height: f64,
    pub items: Vec<Item>,
    /// Elements kept as pictures, by reason.
    pub picture_reasons: BTreeMap<&'static str, usize>,
    /// Approximations and skipped content, by description.
    pub notes: BTreeMap<&'static str, usize>,
    /// Set when the whole page stayed one picture, with the reason.
    pub whole_page: Option<&'static str>,
}

impl Scene {
    #[cfg(test)]
    pub(crate) fn counts(&self) -> SceneCounts {
        fn walk(items: &[Item], counts: &mut SceneCounts) {
            for item in items {
                match item {
                    Item::Shape(_) => counts.shapes += 1,
                    Item::Text(_) => counts.texts += 1,
                    Item::Image(_) => counts.images += 1,
                    Item::Picture(_) => counts.pictures += 1,
                    Item::Group(group) => {
                        counts.groups += 1;
                        walk(&group.children, counts);
                    }
                }
            }
        }
        let mut counts = SceneCounts::default();
        walk(&self.items, &mut counts);
        counts
    }

    /// Every item, groups expanded, in paint order.
    pub(crate) fn flatten(&self) -> Vec<&Item> {
        fn walk<'a>(items: &'a [Item], out: &mut Vec<&'a Item>) {
            for item in items {
                if let Item::Group(group) = item {
                    walk(&group.children, out);
                } else {
                    out.push(item);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.items, &mut out);
        out
    }
}

/// Read `source` into a scene laid out on a `width` × `height` point page.
///
/// The page size may differ from the SVG's own, when a target format cannot
/// hold a page that large; everything is scaled to fit it.
pub(crate) fn build_scene(
    source: &[u8],
    width: f64,
    height: f64,
    render: &usvg::Options<'_>,
) -> Result<Scene> {
    let text = std::str::from_utf8(source)
        .map_err(|error| Error::InvalidInput(format!("SVG is not valid UTF-8: {error}")))?;
    let document = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            nodes_limit: 4_000_000,
            ..Default::default()
        },
    )
    .map_err(|error| Error::InvalidInput(format!("SVG could not be parsed: {error}")))?;
    let root = document.root_element();
    let (natural_width, natural_height) = super::svg_dimensions(source)?;
    let (root_transform, view) = root_mapping(root, natural_width, natural_height, width, height);
    let mut builder = Builder {
        text,
        root: root_transform,
        view,
        ids: HashMap::new(),
        css: Vec::new(),
        render,
        picture_reasons: BTreeMap::new(),
        notes: BTreeMap::new(),
        use_stack: Vec::new(),
        visited: 0,
        pictures: 0,
        picture_bytes: 0,
        overflow: None,
        resources: None,
        namespaces: root_namespaces(root),
    };
    for node in document.descendants().filter(roxmltree::Node::is_element) {
        if let Some(id) = node.attribute("id") {
            builder.ids.entry(id).or_insert(node);
        }
        if node.tag_name().name() == "style" {
            let css = node
                .children()
                .filter_map(|child| child.text())
                .collect::<String>();
            parse_css(&css, &mut builder.css, &mut builder.notes);
        }
    }
    let page = |reason| Scene {
        width,
        height,
        items: vec![Item::Picture(Picture {
            svg: source.to_vec(),
            bounds: Bounds {
                x0: 0.0,
                y0: 0.0,
                x1: width,
                y1: height,
            },
            reason,
        })],
        picture_reasons: BTreeMap::from([(reason, 1)]),
        notes: BTreeMap::new(),
        whole_page: Some(reason),
    };
    if !builder.root.is_finite() || builder.root.scale_factor() == 0.0 {
        return Ok(page("the page's viewBox cannot be mapped to the page"));
    }
    let root_style = builder.computed(root, &Style::initial());
    if builder
        .property(root, "filter")
        .is_some_and(|value| value != "none")
        || builder
            .property(root, "mask")
            .is_some_and(|value| value != "none")
        || builder
            .property(root, "clip-path")
            .is_some_and(|value| value != "none")
    {
        return Ok(page("a filter, mask or clip on the whole page"));
    }
    let mut items = Vec::new();
    for child in root.children() {
        builder.visit(child, Affine::IDENTITY, &root_style, 0, &mut items);
    }
    if let Some(reason) = builder.overflow {
        let mut scene = page(reason);
        scene.notes = builder.notes;
        return Ok(scene);
    }
    unwrap_page_group(&mut items, width, height);
    Ok(Scene {
        width,
        height,
        items,
        picture_reasons: builder.picture_reasons,
        notes: builder.notes,
        whole_page: None,
    })
}

/// A group that holds everything drawn on the page, other than a backdrop
/// under it, is how a converter places its content on the page (draw.io's
/// page, a worksheet's print region), not a group of the drawing. Written as
/// a group, one click in the application would select the whole page, so its
/// members take its place.
fn unwrap_page_group(items: &mut Vec<Item>, width: f64, height: f64) {
    for _ in 0..MAX_PAGE_WRAPPERS {
        let backdrop = matches!(
            items.first(),
            Some(Item::Shape(shape)) if shape.kind == ShapeKind::Rect
                && shape.bounds.x0 <= 0.5
                && shape.bounds.y0 <= 0.5
                && shape.bounds.x1 >= width - 0.5
                && shape.bounds.y1 >= height - 0.5
        );
        let start = usize::from(backdrop);
        if items.len() != start + 1 {
            return;
        }
        let Some(Item::Group(_)) = items.get(start) else {
            return;
        };
        let Some(Item::Group(group)) = items.pop() else {
            return;
        };
        items.extend(group.children);
    }
}

/// How many nested page-wide groups are taken apart.
const MAX_PAGE_WRAPPERS: usize = 8;

/// The transform from root user space to page points, and the root viewport
/// in user units for the pictures that keep an element as drawn.
fn root_mapping(
    root: roxmltree::Node<'_, '_>,
    natural_width: f64,
    natural_height: f64,
    width: f64,
    height: f64,
) -> (Affine, [f64; 4]) {
    let viewport_width = natural_width / 0.75;
    let viewport_height = natural_height / 0.75;
    let to_page = Affine::scale(width / viewport_width, height / viewport_height);
    let Some(view_box) = root
        .attribute("viewBox")
        .and_then(|value| svgtypes::ViewBox::from_str(value).ok())
        .filter(|view_box| {
            [view_box.x, view_box.y, view_box.w, view_box.h]
                .iter()
                .all(|value| value.is_finite())
                && view_box.w > 0.0
                && view_box.h > 0.0
        })
    else {
        return (to_page, [0.0, 0.0, viewport_width, viewport_height]);
    };
    let aspect = root
        .attribute("preserveAspectRatio")
        .and_then(|value| svgtypes::AspectRatio::from_str(value).ok())
        .unwrap_or_default();
    let (scale_x, scale_y) = if aspect.align == svgtypes::Align::None {
        (viewport_width / view_box.w, viewport_height / view_box.h)
    } else {
        let scale = if aspect.slice {
            (viewport_width / view_box.w).max(viewport_height / view_box.h)
        } else {
            (viewport_width / view_box.w).min(viewport_height / view_box.h)
        };
        (scale, scale)
    };
    let (align_x, align_y) = alignment_fractions(aspect.align);
    let offset_x = (viewport_width - view_box.w * scale_x) * align_x - view_box.x * scale_x;
    let offset_y = (viewport_height - view_box.h * scale_y) * align_y - view_box.y * scale_y;
    let view = Affine {
        a: scale_x,
        d: scale_y,
        e: offset_x,
        f: offset_y,
        ..Affine::IDENTITY
    };
    (
        to_page.then(&view),
        [view_box.x, view_box.y, view_box.w, view_box.h],
    )
}

fn alignment_fractions(align: svgtypes::Align) -> (f64, f64) {
    use svgtypes::Align;
    match align {
        Align::None | Align::XMinYMin => (0.0, 0.0),
        Align::XMidYMin => (0.5, 0.0),
        Align::XMaxYMin => (1.0, 0.0),
        Align::XMinYMid => (0.0, 0.5),
        Align::XMidYMid => (0.5, 0.5),
        Align::XMaxYMid => (1.0, 0.5),
        Align::XMinYMax => (0.0, 1.0),
        Align::XMidYMax => (0.5, 1.0),
        Align::XMaxYMax => (1.0, 1.0),
    }
}

fn root_namespaces(root: roxmltree::Node<'_, '_>) -> String {
    let mut declarations = String::new();
    let mut saw_xlink = false;
    for namespace in root.namespaces() {
        let Some(prefix) = namespace.name() else {
            continue;
        };
        saw_xlink |= prefix == "xlink";
        declarations.push_str(&format!(
            " xmlns:{prefix}=\"{}\"",
            escape_attribute(namespace.uri())
        ));
    }
    if !saw_xlink {
        declarations.push_str(&format!(" xmlns:xlink=\"{XLINK_NAMESPACE}\""));
    }
    declarations
}

#[derive(Clone, Debug)]
enum PaintSpec {
    None,
    Color(Rgba),
    CurrentColor,
    Url(String, Option<Box<PaintSpec>>),
}

#[derive(Clone, Debug)]
struct Style {
    fill: PaintSpec,
    fill_opacity: f64,
    even_odd: bool,
    stroke: PaintSpec,
    stroke_opacity: f64,
    stroke_width: f64,
    dash: Vec<f64>,
    cap: LineCap,
    join: LineJoin,
    /// The `marker-start` and `marker-end` values, when not `none`.
    marker_start: Option<String>,
    marker_end: Option<String>,
    family: String,
    font_size: f64,
    bold: bool,
    italic: bool,
    anchor: Anchor,
    underline: bool,
    strike: bool,
    color: Rgba,
    visible: bool,
    preserve_space: bool,
    shift: Shift,
    /// The product of this element's and its ancestors' `opacity`.
    opacity: f64,
}

impl Style {
    fn initial() -> Self {
        Self {
            fill: PaintSpec::Color(Rgba::BLACK),
            fill_opacity: 1.0,
            even_odd: false,
            stroke: PaintSpec::None,
            stroke_opacity: 1.0,
            stroke_width: 1.0,
            dash: Vec::new(),
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            marker_start: None,
            marker_end: None,
            family: "Times New Roman".into(),
            font_size: 16.0,
            bold: false,
            italic: false,
            anchor: Anchor::Start,
            underline: false,
            strike: false,
            color: Rgba::BLACK,
            visible: true,
            preserve_space: false,
            shift: Shift::Baseline,
            opacity: 1.0,
        }
    }
}

#[derive(Clone, Debug)]
struct CssRule {
    selector: SimpleSelector,
    specificity: u32,
    order: usize,
    declarations: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default)]
struct SimpleSelector {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
}

impl SimpleSelector {
    fn matches(&self, node: roxmltree::Node<'_, '_>) -> bool {
        if self
            .tag
            .as_deref()
            .is_some_and(|tag| tag != node.tag_name().name())
        {
            return false;
        }
        if self
            .id
            .as_deref()
            .is_some_and(|id| Some(id) != node.attribute("id"))
        {
            return false;
        }
        let classes = node.attribute("class").unwrap_or("");
        self.classes
            .iter()
            .all(|class| classes.split_ascii_whitespace().any(|value| value == class))
    }
}

fn parse_css(css: &str, rules: &mut Vec<CssRule>, notes: &mut BTreeMap<&'static str, usize>) {
    let mut rest = css;
    while let Some(open) = rest.find('{') {
        let selectors = rest[..open].trim();
        let Some(close) = rest[open..].find('}') else {
            break;
        };
        let body = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        if selectors.starts_with('@') {
            *notes
                .entry("CSS at-rules (such as @media) were not applied")
                .or_default() += 1;
            // A nested block ends at the next closing brace on its own.
            if let Some(end) = rest.find('}') {
                rest = &rest[end + 1..];
            }
            continue;
        }
        let declarations = parse_declarations(body);
        for selector in selectors.split(',') {
            match parse_selector(selector.trim()) {
                Some((selector, specificity)) => rules.push(CssRule {
                    selector,
                    specificity,
                    order: rules.len(),
                    declarations: declarations.clone(),
                }),
                None => {
                    *notes
                        .entry("CSS rules with combinators, attributes or pseudo-classes were not applied")
                        .or_default() += 1;
                }
            }
        }
    }
}

fn parse_selector(selector: &str) -> Option<(SimpleSelector, u32)> {
    if selector.is_empty()
        || selector
            .chars()
            .any(|character| character.is_whitespace() || "[]:>+~()".contains(character))
    {
        return None;
    }
    let mut result = SimpleSelector::default();
    let mut specificity = 0;
    let mut rest = selector;
    let tag_end = rest.find(['.', '#']).unwrap_or(rest.len());
    let tag = &rest[..tag_end];
    if !tag.is_empty() && tag != "*" {
        result.tag = Some(tag.to_owned());
        specificity += 1;
    }
    rest = &rest[tag_end..];
    while !rest.is_empty() {
        let marker = rest.as_bytes()[0];
        let end = rest[1..]
            .find(['.', '#'])
            .map_or(rest.len(), |index| index + 1);
        let name = &rest[1..end];
        if name.is_empty() {
            return None;
        }
        if marker == b'.' {
            result.classes.push(name.to_owned());
            specificity += 10;
        } else {
            result.id = Some(name.to_owned());
            specificity += 100;
        }
        rest = &rest[end..];
    }
    Some((result, specificity))
}

fn parse_declarations(body: &str) -> Vec<(String, String)> {
    body.split(';')
        .filter_map(|declaration| {
            let (name, value) = declaration.split_once(':')?;
            let value = value.trim();
            let value = value
                .strip_suffix("!important")
                .map(str::trim_end)
                .unwrap_or(value);
            Some((name.trim().to_ascii_lowercase(), value.to_owned()))
        })
        .filter(|(name, value)| !name.is_empty() && !value.is_empty())
        .collect()
}

const PATTERN_FILL: &str = "pattern fill";

/// The note for a filter read as a drop shadow.
pub(crate) const SHADOW_NOTE: &str =
    "drop shadows were rebuilt as shape shadows; their blur is approximate";

// One value on its way back from reading one element, never stored, so the
// size of an item is not worth a box here.
#[allow(clippy::large_enum_variant)]
enum Outcome {
    Item(Item),
    Skip,
    Unsupported(&'static str),
}

/// Why an element yields no item: nothing to draw, or something only a
/// picture can show.
enum Refusal {
    Skip,
    Unsupported(&'static str),
}

impl From<Refusal> for Outcome {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Skip => Self::Skip,
            Refusal::Unsupported(reason) => Self::Unsupported(reason),
        }
    }
}

/// An embedded raster: its bytes, format and natural size in pixels.
type Raster = (Vec<u8>, ImageFormat, (f64, f64));

struct Builder<'a, 'input> {
    text: &'input str,
    root: Affine,
    view: [f64; 4],
    ids: HashMap<&'input str, roxmltree::Node<'a, 'input>>,
    css: Vec<CssRule>,
    render: &'a usvg::Options<'a>,
    picture_reasons: BTreeMap<&'static str, usize>,
    notes: BTreeMap<&'static str, usize>,
    use_stack: Vec<roxmltree::NodeId>,
    visited: usize,
    pictures: usize,
    picture_bytes: usize,
    overflow: Option<&'static str>,
    resources: Option<String>,
    namespaces: String,
}

const RESOURCE_TAGS: &[&str] = &[
    "defs",
    "style",
    "clipPath",
    "mask",
    "filter",
    "linearGradient",
    "radialGradient",
    "pattern",
    "marker",
    "symbol",
];

const NON_RENDERING_TAGS: &[&str] = &[
    "title",
    "desc",
    "metadata",
    "font",
    "font-face",
    "cursor",
    "view",
    "script",
    "animate",
    "set",
];

impl<'a, 'input> Builder<'a, 'input> {
    fn note(&mut self, note: &'static str) {
        *self.notes.entry(note).or_default() += 1;
    }

    /// A property's specified value: the `style` attribute, then CSS rules,
    /// then the presentation attribute.
    fn property(&self, node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
        if let Some(style) = node.attribute("style")
            && let Some((_, value)) = parse_declarations(style)
                .into_iter()
                .rev()
                .find(|(property, _)| property == name)
        {
            return Some(value);
        }
        let mut best: Option<(u32, usize, &str)> = None;
        for rule in &self.css {
            if !rule.selector.matches(node) {
                continue;
            }
            if let Some((_, value)) = rule
                .declarations
                .iter()
                .rev()
                .find(|(property, _)| property == name)
                && best.is_none_or(|(specificity, order, _)| {
                    (rule.specificity, rule.order) >= (specificity, order)
                })
            {
                best = Some((rule.specificity, rule.order, value));
            }
        }
        if let Some((_, _, value)) = best {
            return Some(value.to_owned());
        }
        node.attribute(name).map(|value| value.trim().to_owned())
    }

    fn computed(&mut self, node: roxmltree::Node<'_, '_>, parent: &Style) -> Style {
        let mut style = parent.clone();
        let get = |name: &str| {
            self.property(node, name)
                .filter(|value| value != "inherit" && !value.is_empty())
        };
        if let Some(value) = get("color")
            && let Some(color) = parse_color(&value)
        {
            style.color = color;
        }
        if let Some(value) = get("fill")
            && let Some(paint) = parse_paint(&value)
        {
            style.fill = paint;
        }
        if let Some(value) = get("stroke")
            && let Some(paint) = parse_paint(&value)
        {
            style.stroke = paint;
        }
        if let Some(value) = get("fill-opacity").and_then(|value| parse_opacity(&value)) {
            style.fill_opacity = value;
        }
        if let Some(value) = get("stroke-opacity").and_then(|value| parse_opacity(&value)) {
            style.stroke_opacity = value;
        }
        if let Some(value) = get("fill-rule") {
            style.even_odd = value == "evenodd";
        }
        if let Some(value) = get("stroke-width")
            && let Some(width) = self.length(&value, parent.font_size, self.view[2])
            && width >= 0.0
        {
            style.stroke_width = width;
        }
        if let Some(value) = get("stroke-dasharray") {
            style.dash = if value == "none" {
                Vec::new()
            } else {
                let values = value
                    .split([',', ' '])
                    .filter(|part| !part.is_empty())
                    .filter_map(|part| self.length(part, parent.font_size, self.view[2]))
                    .collect::<Vec<_>>();
                if values.iter().all(|value| *value >= 0.0) && values.iter().any(|v| *v > 0.0) {
                    if values.len() % 2 == 1 {
                        values.repeat(2)
                    } else {
                        values
                    }
                } else {
                    Vec::new()
                }
            };
        }
        if let Some(value) = get("stroke-linecap") {
            style.cap = match value.as_str() {
                "round" => LineCap::Round,
                "square" => LineCap::Square,
                _ => LineCap::Butt,
            };
        }
        if let Some(value) = get("stroke-linejoin") {
            style.join = match value.as_str() {
                "round" => LineJoin::Round,
                "bevel" => LineJoin::Bevel,
                _ => LineJoin::Miter,
            };
        }
        let marker = get("marker");
        if let Some(value) = get("marker-start").or_else(|| marker.clone()) {
            style.marker_start = (value != "none").then_some(value);
        }
        if let Some(value) = get("marker-end").or(marker) {
            style.marker_end = (value != "none").then_some(value);
        }
        if let Some(value) = get("font-family") {
            // A face name such as "Helvetica Bold" says the weight; an
            // explicit font-weight read below still wins.
            let (family, bold, italic) = font_family(&value);
            style.family = family;
            style.bold |= bold;
            style.italic |= italic;
        }
        if let Some(value) = get("font-size") {
            let size = match value.as_str() {
                "xx-small" => Some(9.0),
                "x-small" => Some(10.0),
                "small" => Some(13.0),
                "medium" => Some(16.0),
                "large" => Some(18.0),
                "x-large" => Some(24.0),
                "xx-large" => Some(32.0),
                "larger" => Some(parent.font_size * 1.2),
                "smaller" => Some(parent.font_size / 1.2),
                _ => self.length(&value, parent.font_size, parent.font_size),
            };
            if let Some(size) = size.filter(|size| size.is_finite() && *size > 0.0) {
                style.font_size = size;
            }
        }
        if let Some(value) = get("font-weight") {
            style.bold = match value.as_str() {
                "bold" | "bolder" => true,
                "normal" | "lighter" => false,
                number => number
                    .parse::<f64>()
                    .map_or(style.bold, |weight| weight >= 600.0),
            };
        }
        if let Some(value) = get("font-style") {
            style.italic = value == "italic" || value == "oblique";
        }
        if let Some(value) = get("text-anchor") {
            style.anchor = match value.as_str() {
                "middle" => Anchor::Middle,
                "end" => Anchor::End,
                _ => Anchor::Start,
            };
        }
        if let Some(value) = get("text-decoration").or_else(|| get("text-decoration-line")) {
            style.underline |= value.contains("underline");
            style.strike |= value.contains("line-through");
        }
        if let Some(value) = get("visibility") {
            style.visible = value == "visible";
        }
        if let Some(value) = node.attribute(("http://www.w3.org/XML/1998/namespace", "space")) {
            style.preserve_space = value == "preserve";
        }
        if let Some(value) = get("baseline-shift") {
            style.shift = match value.as_str() {
                "super" => Shift::Super,
                "sub" => Shift::Sub,
                "baseline" => Shift::Baseline,
                number => match self.length(number, parent.font_size, parent.font_size) {
                    Some(shift) if shift > 0.0 => Shift::Super,
                    Some(shift) if shift < 0.0 => Shift::Sub,
                    _ => Shift::Baseline,
                },
            };
        } else {
            style.shift = Shift::Baseline;
        }
        let own_opacity = self
            .property(node, "opacity")
            .and_then(|value| parse_opacity(&value))
            .unwrap_or(1.0);
        style.opacity = parent.opacity * own_opacity;
        style
    }

    /// The shape and size of the marker `value` (`url(#id)`) names, for a
    /// line `stroke_width` user units wide.
    fn marker(&self, value: &str, stroke_width: f64) -> Marker {
        let mut marker = Marker::default();
        let Some(node) = url_reference(value).and_then(|id| self.ids.get(id.as_str()).copied())
        else {
            return marker;
        };
        if node.tag_name().name() != "marker" {
            return marker;
        }
        let number = |name: &str, default: f64| {
            node.attribute(name)
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value > 0.0)
                .unwrap_or(default)
        };
        let (marker_width, marker_height) =
            (number("markerWidth", 3.0), number("markerHeight", 3.0));
        // The content's units: the viewBox scaled into the marker's box.
        let view = node.attribute("viewBox").and_then(|value| {
            let values = value
                .split([' ', ','])
                .filter(|part| !part.is_empty())
                .map(|part| part.parse::<f64>().ok())
                .collect::<Option<Vec<_>>>()?;
            (values.len() == 4 && values[2] > 0.0 && values[3] > 0.0)
                .then(|| (values[2], values[3]))
        });
        let (scale_x, scale_y) = view.map_or((1.0, 1.0), |(width, height)| {
            (marker_width / width, marker_height / height)
        });
        // Marker units are stroke widths unless the marker says otherwise.
        let unit = if node.attribute("markerUnits") == Some("userSpaceOnUse") {
            1.0 / stroke_width.max(1e-6)
        } else {
            1.0
        };
        let Some(content) = node.descendants().find(|child| {
            child.is_element()
                && [
                    "path", "polygon", "polyline", "circle", "ellipse", "rect", "line",
                ]
                .iter()
                .any(|name| child.tag_name().name() == *name)
        }) else {
            return marker;
        };
        let mut points = Vec::new();
        let mut curved = false;
        match content.tag_name().name() {
            "circle" | "ellipse" => {
                let get = |name: &str| {
                    content
                        .attribute(name)
                        .and_then(|value| value.trim().parse::<f64>().ok())
                        .unwrap_or(0.0)
                };
                let (rx, ry) = if content.tag_name().name() == "circle" {
                    (get("r"), get("r"))
                } else {
                    (get("rx"), get("ry"))
                };
                marker.kind = MarkerKind::Oval;
                marker.length = 2.0 * rx * scale_x * unit;
                marker.width = 2.0 * ry * scale_y * unit;
                marker.recognised = rx > 0.0 && ry > 0.0;
                return marker;
            }
            "polygon" | "polyline" => {
                for (x, y) in
                    svgtypes::PointsParser::from(content.attribute("points").unwrap_or(""))
                {
                    points.push((x, y));
                }
            }
            "path" => {
                for segment in
                    svgtypes::SimplifyingPathParser::from(content.attribute("d").unwrap_or(""))
                {
                    match segment {
                        Ok(svgtypes::SimplePathSegment::MoveTo { x, y })
                        | Ok(svgtypes::SimplePathSegment::LineTo { x, y }) => points.push((x, y)),
                        Ok(svgtypes::SimplePathSegment::ClosePath) => {}
                        Ok(_) => curved = true,
                        Err(_) => return marker,
                    }
                }
            }
            _ => return marker,
        }
        if let (Some(first), Some(last)) = (points.first().copied(), points.last().copied())
            && points.len() > 1
            && (first.0 - last.0).abs() < 1e-9
            && (first.1 - last.1).abs() < 1e-9
        {
            points.pop();
        }
        if points.len() < 3 {
            return marker;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for (x, y) in &points {
            x0 = x0.min(*x);
            y0 = y0.min(*y);
            x1 = x1.max(*x);
            y1 = y1.max(*y);
        }
        marker.length = (x1 - x0) * scale_x * unit;
        marker.width = (y1 - y0) * scale_y * unit;
        let unfilled = self
            .property(content, "fill")
            .or_else(|| content.attribute("fill").map(str::to_owned))
            .is_some_and(|fill| fill.trim() == "none");
        let reference = (number("refX", 0.0), number("refY", 0.0));
        let centred = (reference.0 - (x0 + x1) / 2.0).abs() <= (x1 - x0) * 0.25;
        marker.kind = if unfilled {
            MarkerKind::Open
        } else if points.len() == 4 && centred {
            MarkerKind::Diamond
        } else {
            MarkerKind::Triangle
        };
        marker.recognised = !curved && marker.length > 0.0 && marker.width > 0.0;
        marker
    }

    /// A length in user units; `percent_base` is what 100% means for it.
    fn length(&self, value: &str, font_size: f64, percent_base: f64) -> Option<f64> {
        let length = svgtypes::Length::from_str(value.trim()).ok()?;
        use svgtypes::LengthUnit;
        let number = length.number;
        let result = match length.unit {
            LengthUnit::None | LengthUnit::Px => number,
            LengthUnit::Em => number * font_size,
            LengthUnit::Ex => number * font_size / 2.0,
            LengthUnit::In => number * 96.0,
            LengthUnit::Cm => number * 96.0 / 2.54,
            LengthUnit::Mm => number * 96.0 / 25.4,
            LengthUnit::Pt => number * 4.0 / 3.0,
            LengthUnit::Pc => number * 16.0,
            LengthUnit::Percent => number * percent_base / 100.0,
        };
        result.is_finite().then_some(result)
    }

    fn attribute_length(
        &mut self,
        node: roxmltree::Node<'_, '_>,
        name: &str,
        font_size: f64,
        percent_base: f64,
    ) -> Option<f64> {
        let value = node.attribute(name)?;
        let parsed = self.length(value, font_size, percent_base);
        if parsed.is_none() {
            self.note("elements with invalid or non-finite geometry were skipped");
        }
        parsed
    }

    fn visit(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        ctm: Affine,
        parent: &Style,
        depth: usize,
        out: &mut Vec<Item>,
    ) {
        if !node.is_element() || self.overflow.is_some() {
            return;
        }
        self.visited += 1;
        if self.visited > MAX_VISITED_ELEMENTS {
            self.overflow = Some("too many elements to rebuild one by one");
            return;
        }
        let tag = node.tag_name();
        if tag
            .namespace()
            .is_some_and(|namespace| namespace != SVG_NAMESPACE)
        {
            return;
        }
        let name = tag.name();
        if RESOURCE_TAGS.contains(&name) || NON_RENDERING_TAGS.contains(&name) {
            return;
        }
        if self
            .property(node, "display")
            .is_some_and(|value| value == "none")
        {
            return;
        }
        if depth > MAX_GROUP_DEPTH {
            self.keep_as_picture(node, ctm, parent, "nesting deeper than 64 levels", out);
            return;
        }
        let local = match node.attribute("transform") {
            Some(value) => match svgtypes::Transform::from_str(value) {
                Ok(transform) => Affine {
                    a: transform.a,
                    b: transform.b,
                    c: transform.c,
                    d: transform.d,
                    e: transform.e,
                    f: transform.f,
                },
                Err(_) => {
                    self.note("elements with an invalid transform were skipped");
                    return;
                }
            },
            None => Affine::IDENTITY,
        };
        let node_ctm = ctm.then(&local);
        if !node_ctm.is_finite() || node_ctm.determinant() == 0.0 {
            self.note("elements with a degenerate or non-finite transform were skipped");
            return;
        }
        let style = self.computed(node, parent);
        if style.opacity <= 0.0 {
            return;
        }
        let mut shadow = None;
        if let Some(value) = self
            .property(node, "filter")
            .filter(|value| value != "none")
        {
            match self.drop_shadow(&value, &self.root.then(&node_ctm)) {
                Some(found) => shadow = Some(found),
                None => {
                    self.keep_as_picture(node, ctm, parent, "filter effect", out);
                    return;
                }
            }
        }
        for (property, reason) in [("mask", "mask"), ("mix-blend-mode", "blend mode")] {
            if self
                .property(node, property)
                .is_some_and(|value| value != "none" && value != "normal")
            {
                self.keep_as_picture(node, ctm, parent, reason, out);
                return;
            }
        }
        let clip = match self.property(node, "clip-path") {
            Some(value) if value != "none" => match self.clip_rectangle(&value, &node_ctm) {
                Some(bounds) => Some(bounds),
                None => {
                    self.keep_as_picture(
                        node,
                        ctm,
                        parent,
                        "clip path that is not a rectangle",
                        out,
                    );
                    return;
                }
            },
            _ => None,
        };
        let outcome = match name {
            "g" | "a" | "switch" => {
                let mut children = Vec::new();
                for child in node.children().filter(roxmltree::Node::is_element) {
                    self.visit(child, node_ctm, &style, depth + 1, &mut children);
                    if name == "switch" && !children.is_empty() {
                        break;
                    }
                }
                match children.len() {
                    0 => Outcome::Skip,
                    1 => Outcome::Item(children.pop().expect("one child")),
                    _ => Outcome::Item(Item::Group(Group {
                        id: element_id(node),
                        children,
                    })),
                }
            }
            "use" => self.use_element(node, node_ctm, &style, depth),
            "svg" => Outcome::Unsupported("nested SVG viewport"),
            "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "path" => {
                self.shape(node, name, &node_ctm, &style)
            }
            "text" => self.text_element(node, &node_ctm, &style),
            "image" => self.image(node, &node_ctm, &style),
            "foreignObject" => Outcome::Unsupported("foreign content"),
            _ => Outcome::Skip,
        };
        match outcome {
            Outcome::Skip => {}
            Outcome::Unsupported(reason) => self.keep_as_picture(node, ctm, parent, reason, out),
            Outcome::Item(mut item) => {
                if let Some(clip) = clip
                    && !self.fits_clip(&item, &clip)
                {
                    self.keep_as_picture(node, ctm, parent, "content cut by a clip path", out);
                    return;
                }
                if let Some(shadow) = shadow {
                    if !cast_shadow(&mut item, shadow) {
                        self.keep_as_picture(node, ctm, parent, "filter effect", out);
                        return;
                    }
                    self.note(SHADOW_NOTE);
                }
                out.push(item);
            }
        }
    }

    /// Whether an item drawn inside `clip` would look the same without it.
    /// Text is let through: its width is only estimated, and a clip on a text
    /// run is nearly always the cell or box it already sits in.
    fn fits_clip(&mut self, item: &Item, clip: &Bounds) -> bool {
        match item {
            Item::Text(text) => {
                if !clip.contains(&text.bounds(), 0.75) {
                    self.note(
                        "clip rectangles on text were dropped; long text may run past its box",
                    );
                }
                true
            }
            Item::Group(group) => group
                .children
                .iter()
                .all(|child| self.fits_clip(child, clip)),
            other => clip.contains(&other.bounds(), 0.75),
        }
    }

    /// The page-space rectangle a `clip-path` reference stands for, when it is
    /// one axis-aligned rectangle; `None` for anything more complex.
    fn clip_rectangle(&mut self, value: &str, ctm: &Affine) -> Option<Bounds> {
        let id = url_reference(value)?;
        let clip = *self.ids.get(id.as_str())?;
        if clip.tag_name().name() != "clipPath"
            || clip.attribute("clipPathUnits") == Some("objectBoundingBox")
            || self
                .property(clip, "clip-path")
                .is_some_and(|value| value != "none")
        {
            return None;
        }
        let mut children = clip.children().filter(roxmltree::Node::is_element);
        let child = children.next()?;
        if children.next().is_some() {
            return None;
        }
        let parse_transform = |node: roxmltree::Node<'_, '_>| match node.attribute("transform") {
            Some(value) => svgtypes::Transform::from_str(value).ok().map(|t| Affine {
                a: t.a,
                b: t.b,
                c: t.c,
                d: t.d,
                e: t.e,
                f: t.f,
            }),
            None => Some(Affine::IDENTITY),
        };
        let transform = self
            .root
            .then(ctm)
            .then(&parse_transform(clip)?)
            .then(&parse_transform(child)?);
        let segments = match child.tag_name().name() {
            "rect" => {
                let style = Style::initial();
                let x = self
                    .attribute_length(child, "x", style.font_size, self.view[2])
                    .unwrap_or(0.0);
                let y = self
                    .attribute_length(child, "y", style.font_size, self.view[3])
                    .unwrap_or(0.0);
                let width = self.attribute_length(child, "width", style.font_size, self.view[2])?;
                let height =
                    self.attribute_length(child, "height", style.font_size, self.view[3])?;
                rectangle(x, y, width, height)
            }
            "path" => path_segments(child.attribute("d")?).0,
            _ => return None,
        };
        let points = segments
            .iter()
            .filter_map(|segment| match segment {
                Segment::Move(point) | Segment::Line(point) => {
                    Some(transform.apply(point.x, point.y))
                }
                Segment::Cubic(..) => Some(Point {
                    x: f64::NAN,
                    y: f64::NAN,
                }),
                Segment::Close => None,
            })
            .collect::<Vec<_>>();
        axis_aligned_rectangle(&points)
    }

    fn use_element(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        ctm: Affine,
        style: &Style,
        depth: usize,
    ) -> Outcome {
        let Some(href) = href(node) else {
            return Outcome::Skip;
        };
        let Some(id) = href.strip_prefix('#') else {
            self.note("references to other documents were not followed");
            return Outcome::Skip;
        };
        let Some(target) = self.ids.get(id).copied() else {
            self.note("references to missing elements were skipped");
            return Outcome::Skip;
        };
        if self.use_stack.contains(&target.id())
            || target.ancestors().any(|ancestor| ancestor == node)
        {
            self.note("recursive <use> references were skipped");
            return Outcome::Skip;
        }
        if self.use_stack.len() >= MAX_USE_DEPTH {
            self.note("<use> chains deeper than 16 were cut");
            return Outcome::Skip;
        }
        let x = self
            .attribute_length(node, "x", style.font_size, self.view[2])
            .unwrap_or(0.0);
        let y = self
            .attribute_length(node, "y", style.font_size, self.view[3])
            .unwrap_or(0.0);
        let ctm = ctm.then(&Affine::translate(x, y));
        self.use_stack.push(target.id());
        let mut children = Vec::new();
        if target.tag_name().name() == "symbol" {
            if target.attribute("viewBox").is_some() {
                self.use_stack.pop();
                return Outcome::Unsupported("symbol with its own viewport");
            }
            let symbol_style = self.computed(target, style);
            for child in target.children() {
                self.visit(child, ctm, &symbol_style, depth + 1, &mut children);
            }
        } else {
            self.visit(target, ctm, style, depth + 1, &mut children);
        }
        self.use_stack.pop();
        match children.len() {
            0 => Outcome::Skip,
            1 => Outcome::Item(children.pop().expect("one child")),
            _ => Outcome::Item(Item::Group(Group {
                id: element_id(node),
                children,
            })),
        }
    }

    fn resolve_paint(
        &mut self,
        spec: &PaintSpec,
        opacity: f64,
        style: &Style,
        bounds: &Bounds,
        page: &Affine,
    ) -> std::result::Result<Option<Paint>, &'static str> {
        match spec {
            PaintSpec::None => Ok(None),
            PaintSpec::Color(color) => Ok(Some(Paint::Solid(color.with_alpha(opacity)))),
            PaintSpec::CurrentColor => Ok(Some(Paint::Solid(style.color.with_alpha(opacity)))),
            PaintSpec::Url(id, fallback) => {
                let Some(node) = self.ids.get(id.as_str()).copied() else {
                    return match fallback.as_deref() {
                        Some(fallback) => {
                            self.resolve_paint(fallback, opacity, style, bounds, page)
                        }
                        None => Ok(None),
                    };
                };
                match node.tag_name().name() {
                    "linearGradient" | "radialGradient" => Ok(self
                        .gradient(node, bounds, page)
                        .map(|paint| paint.with_alpha(opacity))),
                    "pattern" => Err(PATTERN_FILL),
                    _ => Ok(None),
                }
            }
        }
    }

    fn gradient(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        bounds: &Bounds,
        page: &Affine,
    ) -> Option<Paint> {
        let radial = node.tag_name().name() == "radialGradient";
        // Stops and coordinates may come from the gradients it references.
        let mut chain = vec![node];
        while chain.len() < 8 {
            let Some(next) = href(*chain.last().expect("chain"))
                .and_then(|href| href.strip_prefix('#').map(str::to_owned))
                .and_then(|id| self.ids.get(id.as_str()).copied())
            else {
                break;
            };
            if chain.contains(&next) {
                break;
            }
            chain.push(next);
        }
        let attribute = |name: &str| chain.iter().find_map(|node| node.attribute(name));
        let stop_source = chain.iter().find(|node| {
            node.children()
                .any(|child| child.tag_name().name() == "stop")
        })?;
        let mut stops = Vec::new();
        let mut last = 0.0f64;
        for stop in stop_source
            .children()
            .filter(|child| child.tag_name().name() == "stop")
        {
            let offset = stop
                .attribute("offset")
                .and_then(|value| {
                    let value = value.trim();
                    match value.strip_suffix('%') {
                        Some(percent) => percent.parse::<f64>().ok().map(|v| v / 100.0),
                        None => value.parse::<f64>().ok(),
                    }
                })
                .unwrap_or(0.0)
                .clamp(0.0, 1.0)
                .max(last);
            last = offset;
            let color = self
                .property(stop, "stop-color")
                .and_then(|value| parse_color(&value))
                .unwrap_or(Rgba::BLACK);
            let alpha = self
                .property(stop, "stop-opacity")
                .and_then(|value| parse_opacity(&value))
                .unwrap_or(1.0);
            stops.push((offset, color.with_alpha(alpha)));
        }
        if stops.is_empty() {
            return None;
        }
        if stops.len() == 1 {
            return Some(Paint::Solid(stops[0].1));
        }
        self.note("gradients were approximated");
        let number = |name: &str, default: f64| {
            attribute(name)
                .and_then(|value| {
                    let value = value.trim();
                    match value.strip_suffix('%') {
                        Some(percent) => percent.parse::<f64>().ok().map(|v| v / 100.0),
                        None => value.parse::<f64>().ok(),
                    }
                })
                .filter(|value| value.is_finite())
                .unwrap_or(default)
        };
        let angle = if radial {
            0.0
        } else {
            let (x1, y1, x2, y2) = (
                number("x1", 0.0),
                number("y1", 0.0),
                number("x2", 1.0),
                number("y2", 0.0),
            );
            let (dx, dy) = if attribute("gradientUnits") == Some("userSpaceOnUse") {
                (
                    page.a * (x2 - x1) + page.c * (y2 - y1),
                    page.b * (x2 - x1) + page.d * (y2 - y1),
                )
            } else {
                ((x2 - x1) * bounds.width(), (y2 - y1) * bounds.height())
            };
            if dx == 0.0 && dy == 0.0 {
                0.0
            } else {
                dy.atan2(dx).to_degrees()
            }
        };
        Some(Paint::Gradient(Gradient {
            radial,
            angle,
            stops,
        }))
    }

    fn shape(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        name: &str,
        ctm: &Affine,
        style: &Style,
    ) -> Outcome {
        if !style.visible {
            return Outcome::Skip;
        }
        let size = style.font_size;
        let (width_base, height_base) = (self.view[2], self.view[3]);
        let diagonal = (width_base.powi(2) + height_base.powi(2)).sqrt() / std::f64::consts::SQRT_2;
        let length = |builder: &mut Self, attribute: &str, base: f64| {
            if node.attribute(attribute).is_none() {
                return Some(0.0);
            }
            builder.attribute_length(node, attribute, size, base)
        };
        let (segments, mut kind) = match name {
            "rect" => {
                let (Some(x), Some(y), Some(width), Some(height)) = (
                    length(self, "x", width_base),
                    length(self, "y", height_base),
                    length(self, "width", width_base),
                    length(self, "height", height_base),
                ) else {
                    return Outcome::Skip;
                };
                if width <= 0.0 || height <= 0.0 {
                    return Outcome::Skip;
                }
                let rx = node
                    .attribute("rx")
                    .and_then(|_| length(self, "rx", width_base))
                    .filter(|value| *value > 0.0);
                let ry = node
                    .attribute("ry")
                    .and_then(|_| length(self, "ry", height_base))
                    .filter(|value| *value > 0.0);
                match (rx.or(ry), ry.or(rx)) {
                    (Some(rx), Some(ry)) => {
                        let rx = rx.min(width / 2.0);
                        let ry = ry.min(height / 2.0);
                        (
                            rounded_rectangle(x, y, width, height, rx, ry),
                            ShapeKind::RoundRect(rx.min(ry)),
                        )
                    }
                    _ => (rectangle(x, y, width, height), ShapeKind::Rect),
                }
            }
            "circle" | "ellipse" => {
                let (Some(cx), Some(cy)) = (
                    length(self, "cx", width_base),
                    length(self, "cy", height_base),
                ) else {
                    return Outcome::Skip;
                };
                let (rx, ry) = if name == "circle" {
                    let radius = length(self, "r", diagonal).unwrap_or(0.0);
                    (radius, radius)
                } else {
                    (
                        length(self, "rx", width_base).unwrap_or(0.0),
                        length(self, "ry", height_base).unwrap_or(0.0),
                    )
                };
                if rx <= 0.0 || ry <= 0.0 {
                    return Outcome::Skip;
                }
                (ellipse(cx, cy, rx, ry), ShapeKind::Ellipse)
            }
            "line" => {
                let (Some(x1), Some(y1), Some(x2), Some(y2)) = (
                    length(self, "x1", width_base),
                    length(self, "y1", height_base),
                    length(self, "x2", width_base),
                    length(self, "y2", height_base),
                ) else {
                    return Outcome::Skip;
                };
                (
                    vec![
                        Segment::Move(Point { x: x1, y: y1 }),
                        Segment::Line(Point { x: x2, y: y2 }),
                    ],
                    ShapeKind::Line,
                )
            }
            "polyline" | "polygon" => {
                let mut segments = Vec::new();
                for (x, y) in svgtypes::PointsParser::from(node.attribute("points").unwrap_or("")) {
                    let point = Point { x, y };
                    segments.push(if segments.is_empty() {
                        Segment::Move(point)
                    } else {
                        Segment::Line(point)
                    });
                }
                if segments.len() < 2 {
                    return Outcome::Skip;
                }
                if name == "polygon" {
                    segments.push(Segment::Close);
                }
                (segments, ShapeKind::Path)
            }
            _ => {
                let (segments, complete) = path_segments(node.attribute("d").unwrap_or(""));
                if !complete {
                    self.note("path data with errors was drawn up to the first error");
                }
                (segments, ShapeKind::Path)
            }
        };
        let page = self.root.then(ctm);
        let mut bounds = Bounds::EMPTY;
        let mut transformed = Vec::with_capacity(segments.len());
        let map = |point: &Point, bounds: &mut Bounds| -> Option<Point> {
            let mapped = page.apply(point.x, point.y);
            if !mapped.x.is_finite() || !mapped.y.is_finite() {
                return None;
            }
            let clamped = Point {
                x: mapped.x.clamp(-MAX_COORDINATE, MAX_COORDINATE),
                y: mapped.y.clamp(-MAX_COORDINATE, MAX_COORDINATE),
            };
            bounds.include(clamped);
            Some(clamped)
        };
        for segment in &segments {
            let mapped = match segment {
                Segment::Move(point) => map(point, &mut bounds).map(Segment::Move),
                Segment::Line(point) => map(point, &mut bounds).map(Segment::Line),
                Segment::Cubic(first, second, end) => {
                    match (
                        map(first, &mut bounds),
                        map(second, &mut bounds),
                        map(end, &mut bounds),
                    ) {
                        (Some(first), Some(second), Some(end)) => {
                            Some(Segment::Cubic(first, second, end))
                        }
                        _ => None,
                    }
                }
                Segment::Close => Some(Segment::Close),
            };
            match mapped {
                Some(segment) => transformed.push(segment),
                None => {
                    self.note("elements with invalid or non-finite geometry were skipped");
                    return Outcome::Skip;
                }
            }
        }
        if !bounds.is_valid() {
            return Outcome::Skip;
        }
        let scale = page.scale_factor();
        let mut pattern = None;
        let fill = if kind == ShapeKind::Line {
            None
        } else {
            match self.resolve_paint(
                &style.fill.clone(),
                style.fill_opacity * style.opacity,
                style,
                &bounds,
                &page,
            ) {
                Ok(paint) => paint,
                Err(reason) => match &style.fill {
                    PaintSpec::Url(id, _) if reason == PATTERN_FILL => {
                        pattern = Some(id.clone());
                        None
                    }
                    _ => return Outcome::Unsupported(reason),
                },
            }
        };
        let stroke_paint = match self.resolve_paint(
            &style.stroke.clone(),
            style.stroke_opacity * style.opacity,
            style,
            &bounds,
            &page,
        ) {
            Ok(paint) => paint,
            Err(reason) => return Outcome::Unsupported(reason),
        };
        let stroke = stroke_paint
            .filter(|_| style.stroke_width > 0.0)
            .map(|paint| {
                let start_marker = style
                    .marker_start
                    .as_deref()
                    .map(|value| self.marker(value, style.stroke_width))
                    .unwrap_or_default();
                let end_marker = style
                    .marker_end
                    .as_deref()
                    .map(|value| self.marker(value, style.stroke_width))
                    .unwrap_or_default();
                for (present, marker) in [
                    (style.marker_start.is_some(), start_marker),
                    (style.marker_end.is_some(), end_marker),
                ] {
                    if present {
                        self.note(if marker.recognised {
                            "line markers were drawn as the standard line end of their shape and nearest size"
                        } else {
                            "line markers of a shape no target has were drawn as triangles"
                        });
                    }
                }
                Stroke {
                    paint,
                    width: (style.stroke_width * scale).min(MAX_COORDINATE),
                    dash: style.dash.iter().map(|value| value * scale).collect(),
                    cap: style.cap,
                    join: style.join,
                    arrow_start: style.marker_start.is_some(),
                    arrow_end: style.marker_end.is_some(),
                    start_marker,
                    end_marker,
                }
            });
        if fill.is_none() && stroke.is_none() && pattern.is_none() {
            return Outcome::Skip;
        }
        if kind == ShapeKind::Path {
            let points = transformed
                .iter()
                .filter_map(|segment| match segment {
                    Segment::Move(point) | Segment::Line(point) => Some(*point),
                    Segment::Cubic(..) => Some(Point {
                        x: f64::NAN,
                        y: f64::NAN,
                    }),
                    Segment::Close => None,
                })
                .collect::<Vec<_>>();
            let moves = transformed
                .iter()
                .filter(|segment| matches!(segment, Segment::Move(_)))
                .count();
            if matches!(transformed.as_slice(), [Segment::Move(_), Segment::Line(_)]) {
                kind = ShapeKind::Line;
            } else if moves == 1 && axis_aligned_rectangle(&points).is_some() {
                kind = ShapeKind::Rect;
            }
        } else if matches!(
            kind,
            ShapeKind::Rect | ShapeKind::RoundRect(_) | ShapeKind::Ellipse
        ) && !(page.b.abs() < 1e-9 && page.c.abs() < 1e-9)
        {
            // Rotated or sheared: only the outline still describes it.
            kind = ShapeKind::Path;
        }
        if let ShapeKind::RoundRect(radius) = kind {
            kind = ShapeKind::RoundRect(radius * scale);
        }
        if let Some(pattern) = pattern {
            let geometry = match kind {
                ShapeKind::Rect => ImageGeometry::Rect,
                ShapeKind::RoundRect(radius) => ImageGeometry::RoundRect(radius),
                ShapeKind::Ellipse => ImageGeometry::Ellipse,
                _ => return Outcome::Unsupported(PATTERN_FILL),
            };
            if page.a <= 0.0 || page.d <= 0.0 {
                return Outcome::Unsupported(PATTERN_FILL);
            }
            return match self.pattern_image(&pattern) {
                Some((data, format, crop)) => Outcome::Item(Item::Image(ImageItem {
                    data,
                    format,
                    center: Point {
                        x: (bounds.x0 + bounds.x1) / 2.0,
                        y: (bounds.y0 + bounds.y1) / 2.0,
                    },
                    width: bounds.width(),
                    height: bounds.height(),
                    rotation: 0.0,
                    opacity: (style.fill_opacity * style.opacity).clamp(0.0, 1.0),
                    crop,
                    geometry,
                    outline: stroke.map(Box::new),
                    shadow: None,
                    source: node.range(),
                })),
                None => Outcome::Unsupported(PATTERN_FILL),
            };
        }
        Outcome::Item(Item::Shape(Shape {
            id: element_id(node),
            kind,
            segments: transformed,
            bounds,
            fill,
            stroke,
            shadow: None,
        }))
    }

    fn text_element(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        ctm: &Affine,
        style: &Style,
    ) -> Outcome {
        let page = self.root.then(ctm);
        if !page.is_similarity() {
            return Outcome::Unsupported("skewed, stretched or mirrored text");
        }
        for descendant in node.descendants().filter(roxmltree::Node::is_element) {
            match descendant.tag_name().name() {
                "textPath" => return Outcome::Unsupported("text on a path"),
                _ if descendant.attribute("rotate").is_some() => {
                    return Outcome::Unsupported("individually rotated glyphs");
                }
                _ => {}
            }
            if self
                .property(descendant, "writing-mode")
                .is_some_and(|value| value.starts_with("tb") || value.starts_with("vertical"))
            {
                return Outcome::Unsupported("vertical text");
            }
        }
        let mut state = TextState {
            lines: Vec::new(),
            x: 0.0,
            y: 0.0,
            pending_space: false,
        };
        let first = |builder: &mut Self, node: roxmltree::Node<'_, '_>, name: &str, size: f64| {
            let value = node.attribute(name)?;
            let first = value
                .split([',', ' ', '\t', '\n'])
                .find(|part| !part.is_empty())?;
            builder.length(first, size, builder.view[2])
        };
        state.x = first(self, node, "x", style.font_size).unwrap_or(0.0)
            + first(self, node, "dx", style.font_size).unwrap_or(0.0);
        state.y = first(self, node, "y", style.font_size).unwrap_or(0.0)
            + first(self, node, "dy", style.font_size).unwrap_or(0.0);
        self.collect_text(node, style, &mut state, &first, 0);
        let scale = page.scale_factor();
        let mut lines = Vec::new();
        for line in state.lines {
            let mut runs = line
                .runs
                .into_iter()
                .filter(|run| !run.text.is_empty())
                .collect::<Vec<_>>();
            if let Some(last) = runs.last_mut()
                && !last.preserve
            {
                let trimmed = last.text.trim_end().len();
                last.text.truncate(trimmed);
            }
            let runs = runs
                .into_iter()
                .filter(|run| !run.text.is_empty())
                .map(|run| TextRun {
                    text: run.text,
                    family: run.style.family.clone(),
                    size: (run.style.font_size * scale).clamp(0.5, 4000.0),
                    bold: run.style.bold,
                    italic: run.style.italic,
                    underline: run.style.underline,
                    strike: run.style.strike,
                    color: run.color,
                    shift: run.style.shift,
                })
                .collect::<Vec<_>>();
            if runs.iter().all(|run| run.text.trim().is_empty()) {
                continue;
            }
            let origin = page.apply(line.x, line.y);
            if !origin.x.is_finite() || !origin.y.is_finite() {
                self.note("elements with invalid or non-finite geometry were skipped");
                continue;
            }
            lines.push(TextLine {
                origin: Point {
                    x: origin.x.clamp(-MAX_COORDINATE, MAX_COORDINATE),
                    y: origin.y.clamp(-MAX_COORDINATE, MAX_COORDINATE),
                },
                anchor: line.anchor,
                runs,
            });
        }
        if lines.is_empty() {
            return Outcome::Skip;
        }
        Outcome::Item(Item::Text(TextBlock {
            id: element_id(node),
            lines,
            rotation: page.rotation_degrees(),
            source: node.range(),
        }))
    }

    fn collect_text(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        style: &Style,
        state: &mut TextState,
        first: &dyn Fn(&mut Self, roxmltree::Node<'_, '_>, &str, f64) -> Option<f64>,
        depth: usize,
    ) {
        if depth > MAX_GROUP_DEPTH {
            self.note("text nested deeper than 64 levels was cut");
            return;
        }
        for child in node.children() {
            if child.is_text() {
                let raw = child.text().unwrap_or("");
                self.push_text(raw, style, state);
                continue;
            }
            if !child.is_element() {
                continue;
            }
            let name = child.tag_name().name();
            if name != "tspan" && name != "a" {
                continue;
            }
            if self
                .property(child, "display")
                .is_some_and(|value| value == "none")
            {
                continue;
            }
            let child_style = self.computed(child, style);
            let x = first(self, child, "x", child_style.font_size);
            let y = first(self, child, "y", child_style.font_size);
            let dx = first(self, child, "dx", child_style.font_size).unwrap_or(0.0);
            let dy = first(self, child, "dy", child_style.font_size).unwrap_or(0.0);
            let new_y = y.unwrap_or(state.y) + dy;
            if (new_y - state.y).abs() > 1e-6 && !state.lines.is_empty() {
                state.y = new_y;
                state.x = x.map_or(state.lines.last().map_or(state.x, |line| line.x), |x| {
                    x + dx
                });
                state.lines.push(LineBuild {
                    x: state.x,
                    y: state.y,
                    anchor: child_style.anchor,
                    runs: Vec::new(),
                });
                state.pending_space = false;
            } else {
                state.y = new_y;
                if let Some(x) = x {
                    state.x = x + dx;
                    if state.lines.last().is_some_and(|line| line.runs.is_empty())
                        && let Some(line) = state.lines.last_mut()
                    {
                        line.x = state.x;
                        line.anchor = child_style.anchor;
                    }
                }
            }
            self.collect_text(child, &child_style, state, first, depth + 1);
        }
    }

    fn push_text(&mut self, raw: &str, style: &Style, state: &mut TextState) {
        let text = if style.preserve_space {
            raw.replace(['\n', '\r', '\t'], " ")
        } else {
            let mut collapsed = String::with_capacity(raw.len());
            for character in raw.chars() {
                match character {
                    '\n' | '\r' => {}
                    '\t' | ' ' => {
                        if !collapsed.ends_with(' ') {
                            collapsed.push(' ');
                        }
                    }
                    other => collapsed.push(other),
                }
            }
            collapsed
        };
        if text.is_empty() {
            return;
        }
        let visible = style.visible;
        let color = if !visible {
            None
        } else {
            match &style.fill {
                PaintSpec::None => match &style.stroke {
                    PaintSpec::Color(color) => Some(*color),
                    PaintSpec::CurrentColor => Some(style.color),
                    _ => None,
                },
                PaintSpec::Color(color) => Some(*color),
                PaintSpec::CurrentColor => Some(style.color),
                PaintSpec::Url(..) => {
                    let bounds = Bounds {
                        x0: 0.0,
                        y0: 0.0,
                        x1: 1.0,
                        y1: 1.0,
                    };
                    match self.resolve_paint(
                        &style.fill.clone(),
                        1.0,
                        style,
                        &bounds,
                        &self.root.clone(),
                    ) {
                        Ok(Some(paint)) => {
                            self.note("gradient text was given one colour");
                            Some(paint.representative())
                        }
                        _ => Some(Rgba::BLACK),
                    }
                }
            }
        };
        if state.lines.is_empty() {
            state.lines.push(LineBuild {
                x: state.x,
                y: state.y,
                anchor: style.anchor,
                runs: Vec::new(),
            });
        }
        let line = state.lines.last_mut().expect("a line");
        let mut text = text;
        if !style.preserve_space {
            let at_start = line.runs.iter().all(|run| run.text.is_empty());
            let after_space = line.runs.last().is_some_and(|run| run.text.ends_with(' '));
            if at_start || after_space || state.pending_space {
                text = text.trim_start().to_owned();
            }
        }
        state.pending_space = false;
        let Some(color) = color else {
            // Invisible text still takes up room.
            if !text.is_empty() {
                state.pending_space = text.ends_with(' ');
            }
            return;
        };
        let color = color.with_alpha(style.fill_opacity * style.opacity);
        if let Some(last) = line.runs.last_mut()
            && last.style_matches(style, color)
        {
            last.text.push_str(&text);
            return;
        }
        line.runs.push(RunBuild {
            text,
            style: style.clone(),
            color,
            preserve: style.preserve_space,
        });
    }

    /// The image a pattern fill shows, when the pattern is the kind design
    /// tools write for an image fill: one embedded raster stretched over the
    /// shape's bounding box, covering all of it. Returns the image and the
    /// fractions cut from its left, top, right and bottom edges.
    fn pattern_image(&mut self, id: &str) -> Option<(Vec<u8>, ImageFormat, Option<[f64; 4]>)> {
        let pattern = self.ids.get(id).copied()?;
        let number = |name: &str, default: f64| {
            pattern
                .attribute(name)
                .map_or(Some(default), |value| value.trim().parse::<f64>().ok())
        };
        let unit_box = number("x", 0.0).is_some_and(|value| value.abs() < 1e-6)
            && number("y", 0.0).is_some_and(|value| value.abs() < 1e-6)
            && number("width", 0.0).is_some_and(|value| (value - 1.0).abs() < 1e-6)
            && number("height", 0.0).is_some_and(|value| (value - 1.0).abs() < 1e-6);
        if !unit_box
            || href(pattern).is_some()
            || pattern.attribute("patternTransform").is_some()
            || pattern.attribute("viewBox").is_some()
            || pattern.attribute("patternContentUnits") != Some("objectBoundingBox")
            || pattern
                .attribute("patternUnits")
                .is_some_and(|units| units != "objectBoundingBox")
        {
            return None;
        }
        let mut children = pattern.children().filter(roxmltree::Node::is_element);
        let (Some(child), None) = (children.next(), children.next()) else {
            return None;
        };
        let placement = transform_of(child)?;
        let image = match child.tag_name().name() {
            "image" => child,
            "use" => {
                let offset = |name| {
                    child
                        .attribute(name)
                        .is_some_and(|value| value.trim().parse::<f64>() != Ok(0.0))
                };
                if offset("x") || offset("y") {
                    return None;
                }
                let target = href(child)
                    .and_then(|value| value.trim().strip_prefix('#'))
                    .and_then(|target| self.ids.get(target).copied())?;
                if target.tag_name().name() != "image" || target.attribute("transform").is_some() {
                    return None;
                }
                target
            }
            _ => return None,
        };
        if placement.b.abs() > 1e-9
            || placement.c.abs() > 1e-9
            || placement.a <= 0.0
            || placement.d <= 0.0
        {
            return None;
        }
        let (data, format, (natural_width, natural_height)) = self.embedded_image(image).ok()?;
        let length = |name: &str, default: f64| {
            image
                .attribute(name)
                .map_or(Some(default), |value| value.trim().parse::<f64>().ok())
                .filter(|value| value.is_finite())
        };
        let (Some(x), Some(y), Some(width), Some(height)) = (
            length("x", 0.0),
            length("y", 0.0),
            length("width", natural_width),
            length("height", natural_height),
        ) else {
            return None;
        };
        if !(width > 0.0 && height > 0.0) {
            return None;
        }
        let stretched = image
            .attribute("preserveAspectRatio")
            .is_some_and(|value| value.trim() == "none");
        if !stretched
            && ((width / height) - (natural_width / natural_height)).abs()
                > 0.01 * (natural_width / natural_height)
        {
            return None;
        }
        let top_left = placement.apply(x, y);
        let bottom_right = placement.apply(x + width, y + height);
        let span_x = bottom_right.x - top_left.x;
        let span_y = bottom_right.y - top_left.y;
        let covers = top_left.x <= 1e-3
            && top_left.y <= 1e-3
            && bottom_right.x >= 1.0 - 1e-3
            && bottom_right.y >= 1.0 - 1e-3;
        if !(covers && span_x > 0.0 && span_y > 0.0) {
            return None;
        }
        let crop = [
            (-top_left.x / span_x).max(0.0),
            (-top_left.y / span_y).max(0.0),
            ((bottom_right.x - 1.0) / span_x).max(0.0),
            ((bottom_right.y - 1.0) / span_y).max(0.0),
        ];
        let crop = (crop.iter().any(|part| *part > 1e-4)).then_some(crop);
        Some((data, format, crop))
    }

    /// The shadow a filter draws, when that is all it draws: the element on
    /// top of one offset, blurred copy of its silhouette in one colour, as
    /// Figma, Inkscape, Illustrator and `feDropShadow` write it. `None` for
    /// any other filter, which then stays a picture.
    fn drop_shadow(&self, value: &str, page: &Affine) -> Option<Shadow> {
        let value = value.trim();
        let id = url_reference(value)?;
        if !value.ends_with(')') || value.matches("url(").count() != 1 {
            return None;
        }
        let filter = *self.ids.get(id.as_str())?;
        if filter.tag_name().name() != "filter"
            || href(filter).is_some()
            || filter.attribute("primitiveUnits") == Some("objectBoundingBox")
        {
            return None;
        }
        let primitives = filter
            .children()
            .filter(roxmltree::Node::is_element)
            .collect::<Vec<_>>();
        let last = *primitives.last()?;
        let mut transparent = Vec::<&str>::new();
        let mut offset = None::<(f64, f64)>;
        let mut blur = None::<f64>;
        let mut matrix_color = None::<Rgba>;
        let mut flood_color = None::<Rgba>;
        let numbers = |value: Option<&str>| -> Vec<f64> {
            value
                .unwrap_or("")
                .split(|c: char| c.is_ascii_whitespace() || c == ',')
                .filter(|part| !part.is_empty())
                .map_while(|part| part.parse::<f64>().ok().filter(|n| n.is_finite()))
                .collect()
        };
        let flood = |node: roxmltree::Node<'_, '_>| {
            let color = self
                .property(node, "flood-color")
                .and_then(|value| parse_color(&value))
                .unwrap_or(Rgba::BLACK);
            let opacity = self
                .property(node, "flood-opacity")
                .and_then(|value| parse_opacity(&value))
                .unwrap_or(1.0);
            color.with_alpha(opacity)
        };
        for primitive in &primitives {
            let input = primitive.attribute("in");
            let reads_transparent = input.is_some_and(|input| transparent.contains(&input));
            match primitive.tag_name().name() {
                "feFlood" => {
                    let color = flood(*primitive);
                    if color.a <= 0.0 {
                        if let Some(result) = primitive.attribute("result") {
                            transparent.push(result);
                        }
                    } else if flood_color.replace(color).is_some() {
                        return None;
                    }
                }
                "feOffset" => {
                    if reads_transparent || offset.is_some() {
                        return None;
                    }
                    let dx = numbers(primitive.attribute("dx"))
                        .first()
                        .copied()
                        .unwrap_or(0.0);
                    let dy = numbers(primitive.attribute("dy"))
                        .first()
                        .copied()
                        .unwrap_or(0.0);
                    offset = Some((dx, dy));
                }
                "feGaussianBlur" => {
                    if reads_transparent || blur.is_some() {
                        return None;
                    }
                    let deviation = numbers(primitive.attribute("stdDeviation"));
                    blur = Some(deviation.iter().copied().fold(0.0, f64::max).max(0.0));
                }
                "feColorMatrix" => {
                    let kind = primitive.attribute("type").unwrap_or("matrix");
                    if input == Some("SourceAlpha") {
                        continue;
                    }
                    if kind != "matrix" {
                        return None;
                    }
                    let values = numbers(primitive.attribute("values"));
                    if values.len() != 20 {
                        return None;
                    }
                    // A flat colour: no channel depends on the source colour.
                    let flat = [0, 1, 2, 3, 5, 6, 7, 8, 10, 11, 12, 13]
                        .iter()
                        .all(|index| values[*index].abs() < 1e-9);
                    if !flat {
                        return None;
                    }
                    let channel = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
                    matrix_color = Some(Rgba {
                        r: channel(values[4]),
                        g: channel(values[9]),
                        b: channel(values[14]),
                        a: (values[18] + values[19]).clamp(0.0, 1.0),
                    });
                }
                "feComposite" => {
                    if primitive.attribute("operator") == Some("arithmetic") {
                        return None;
                    }
                }
                "feBlend" => {
                    if primitive
                        .attribute("mode")
                        .is_some_and(|mode| mode != "normal")
                    {
                        return None;
                    }
                }
                "feMerge" => {
                    if primitive
                        .children()
                        .filter(roxmltree::Node::is_element)
                        .any(|node| node.tag_name().name() != "feMergeNode")
                    {
                        return None;
                    }
                }
                "feDropShadow" => {
                    if offset.is_some() || blur.is_some() || primitives.len() != 1 {
                        return None;
                    }
                    let number = |name, default| {
                        numbers(primitive.attribute(name))
                            .first()
                            .copied()
                            .unwrap_or(default)
                    };
                    offset = Some((number("dx", 2.0), number("dy", 2.0)));
                    blur = Some(number("stdDeviation", 2.0).max(0.0));
                    flood_color = Some(flood(*primitive));
                }
                _ => return None,
            }
        }
        let source_on_top = match last.tag_name().name() {
            "feBlend" => last.attribute("in") == Some("SourceGraphic"),
            "feComposite" => {
                last.attribute("in") == Some("SourceGraphic")
                    && last.attribute("operator").unwrap_or("over") == "over"
            }
            "feMerge" => last
                .children()
                .rfind(roxmltree::Node::is_element)
                .is_some_and(|node| node.attribute("in") == Some("SourceGraphic")),
            "feDropShadow" => last
                .attribute("in")
                .is_none_or(|input| input == "SourceGraphic"),
            _ => false,
        };
        if !source_on_top || (offset.is_none() && blur.is_none()) {
            return None;
        }
        let color = matrix_color.or(flood_color).unwrap_or(Rgba::BLACK);
        if color.a <= 0.0 {
            return None;
        }
        let (dx, dy) = offset.unwrap_or((0.0, 0.0));
        let shadow = Shadow {
            dx: page.a * dx + page.c * dy,
            dy: page.b * dx + page.d * dy,
            blur: blur.unwrap_or(0.0) * page.scale_factor(),
            color,
        };
        (shadow.dx.is_finite()
            && shadow.dy.is_finite()
            && shadow.blur.is_finite()
            && shadow.dx.abs().max(shadow.dy.abs()).max(shadow.blur) < MAX_COORDINATE)
            .then_some(shadow)
    }

    /// The raster an `<image>` embeds as a data URI, with its natural size in
    /// pixels; the outcome to report instead when it cannot be used.
    fn embedded_image(
        &mut self,
        node: roxmltree::Node<'_, '_>,
    ) -> std::result::Result<Raster, Refusal> {
        let Some(href) = href(node) else {
            return Err(Refusal::Skip);
        };
        let Some(rest) = href.trim().strip_prefix("data:") else {
            self.note("images that are not embedded were skipped");
            return Err(Refusal::Skip);
        };
        let Some((header, data)) = rest.split_once(',') else {
            self.note("invalid embedded images were skipped");
            return Err(Refusal::Skip);
        };
        let header = header.to_ascii_lowercase();
        if header.starts_with("image/svg+xml") {
            return Err(Refusal::Unsupported("SVG image"));
        }
        if !header.ends_with(";base64") {
            return Err(Refusal::Unsupported("image that is not base64 encoded"));
        }
        let compact = data
            .bytes()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect::<Vec<_>>();
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(compact) else {
            self.note("invalid embedded images were skipped");
            return Err(Refusal::Skip);
        };
        let decoded = if header.starts_with("image/png") {
            image_size_png_jpeg(&bytes).map(|size| (bytes, ImageFormat::Png, size))
        } else if header.starts_with("image/jpeg") || header.starts_with("image/jpg") {
            image_size_png_jpeg(&bytes).map(|size| (bytes, ImageFormat::Jpeg, size))
        } else if header.starts_with("image/gif") {
            gif_size(&bytes).map(|size| (bytes, ImageFormat::Gif, size))
        } else if header.starts_with("image/webp") {
            webp_to_png(&bytes).map(|(png, size)| (png, ImageFormat::Png, size))
        } else {
            None
        };
        decoded.ok_or(Refusal::Unsupported("image that could not be decoded"))
    }

    fn image(&mut self, node: roxmltree::Node<'a, 'input>, ctm: &Affine, style: &Style) -> Outcome {
        if !style.visible {
            return Outcome::Skip;
        }
        let (data, format, (natural_width, natural_height)) = match self.embedded_image(node) {
            Ok(decoded) => decoded,
            Err(refusal) => return refusal.into(),
        };
        let size = style.font_size;
        let x = self
            .attribute_length(node, "x", size, self.view[2])
            .unwrap_or(0.0);
        let y = self
            .attribute_length(node, "y", size, self.view[3])
            .unwrap_or(0.0);
        let explicit_width = node
            .attribute("width")
            .filter(|value| *value != "auto")
            .and_then(|_| self.attribute_length(node, "width", size, self.view[2]));
        let explicit_height = node
            .attribute("height")
            .filter(|value| *value != "auto")
            .and_then(|_| self.attribute_length(node, "height", size, self.view[3]));
        let ratio = natural_width / natural_height;
        let (width, height) = match (explicit_width, explicit_height) {
            (Some(width), Some(height)) => (width, height),
            (Some(width), None) => (width, width / ratio),
            (None, Some(height)) => (height * ratio, height),
            (None, None) => (natural_width, natural_height),
        };
        if !(width > 0.0 && height > 0.0) {
            return Outcome::Skip;
        }
        let aspect = node
            .attribute("preserveAspectRatio")
            .and_then(|value| svgtypes::AspectRatio::from_str(value).ok())
            .unwrap_or_default();
        let (view_x, view_y, view_width, view_height, crop) =
            if aspect.align == svgtypes::Align::None {
                (x, y, width, height, None)
            } else {
                let (align_x, align_y) = alignment_fractions(aspect.align);
                if aspect.slice {
                    let scale = (width / natural_width).max(height / natural_height);
                    let shown_width = width / (natural_width * scale);
                    let shown_height = height / (natural_height * scale);
                    let left = (1.0 - shown_width) * align_x;
                    let top = (1.0 - shown_height) * align_y;
                    (
                        x,
                        y,
                        width,
                        height,
                        Some([
                            left,
                            top,
                            1.0 - shown_width - left,
                            1.0 - shown_height - top,
                        ]),
                    )
                } else {
                    let scale = (width / natural_width).min(height / natural_height);
                    let drawn_width = natural_width * scale;
                    let drawn_height = natural_height * scale;
                    (
                        x + (width - drawn_width) * align_x,
                        y + (height - drawn_height) * align_y,
                        drawn_width,
                        drawn_height,
                        None,
                    )
                }
            };
        let page = self.root.then(ctm);
        if !page.is_orthogonal() {
            return Outcome::Unsupported("skewed or mirrored image");
        }
        let center = page.apply(view_x + view_width / 2.0, view_y + view_height / 2.0);
        if !center.x.is_finite() || !center.y.is_finite() {
            self.note("elements with invalid or non-finite geometry were skipped");
            return Outcome::Skip;
        }
        Outcome::Item(Item::Image(ImageItem {
            data,
            format,
            center: Point {
                x: center.x.clamp(-MAX_COORDINATE, MAX_COORDINATE),
                y: center.y.clamp(-MAX_COORDINATE, MAX_COORDINATE),
            },
            width: (view_width * page.a.hypot(page.b)).min(MAX_COORDINATE),
            height: (view_height * page.c.hypot(page.d)).min(MAX_COORDINATE),
            rotation: page.rotation_degrees(),
            opacity: style.opacity,
            crop,
            geometry: ImageGeometry::Rect,
            outline: None,
            shadow: None,
            source: node.range(),
        }))
    }

    /// Keep `node` as a picture showing only it, drawn as in the page.
    fn keep_as_picture(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        ctm: Affine,
        parent: &Style,
        reason: &'static str,
        out: &mut Vec<Item>,
    ) {
        self.pictures += 1;
        if self.pictures > MAX_ELEMENT_PICTURES {
            self.overflow = Some("more than 64 elements that can only be pictures");
            return;
        }
        let Some(document) = self.picture_document(node, ctm, parent, None) else {
            return;
        };
        let tree = match usvg::Tree::from_data(document.as_bytes(), self.render) {
            Ok(tree) => tree,
            Err(_) => {
                self.note("elements that could not be drawn were skipped");
                return;
            }
        };
        if !tree.root().has_children() {
            return;
        }
        let layer = tree.root().abs_layer_bounding_box();
        let pad = 0.5;
        let crop = [
            f64::from(layer.x()) + self.view[0] - pad,
            f64::from(layer.y()) + self.view[1] - pad,
            f64::from(layer.width()) + 2.0 * pad,
            f64::from(layer.height()) + 2.0 * pad,
        ];
        if !crop.iter().all(|value| value.is_finite()) || crop[2] <= 0.0 || crop[3] <= 0.0 {
            return;
        }
        let Some(document) = self.picture_document(node, ctm, parent, Some(crop)) else {
            return;
        };
        let top_left = self.root.apply(crop[0], crop[1]);
        let bottom_right = self.root.apply(crop[0] + crop[2], crop[1] + crop[3]);
        let bounds = Bounds {
            x0: top_left.x.min(bottom_right.x),
            y0: top_left.y.min(bottom_right.y),
            x1: top_left.x.max(bottom_right.x),
            y1: top_left.y.max(bottom_right.y),
        };
        if !bounds.is_valid() {
            return;
        }
        self.picture_bytes = self.picture_bytes.saturating_add(document.len());
        if self.picture_bytes > MAX_PICTURE_BYTES {
            self.overflow = Some("the element pictures would exceed 64 MiB");
            return;
        }
        *self.picture_reasons.entry(reason).or_default() += 1;
        out.push(Item::Picture(Picture {
            svg: document.into_bytes(),
            bounds,
            reason,
        }));
    }

    /// A standalone SVG document drawing only `node`, in the page's user
    /// space, with what it inherits written out and every resource it may
    /// reference copied in.
    fn picture_document(
        &mut self,
        node: roxmltree::Node<'a, 'input>,
        ctm: Affine,
        parent: &Style,
        crop: Option<[f64; 4]>,
    ) -> Option<String> {
        let resources = self.resources(node).to_owned();
        let view = crop.unwrap_or(self.view);
        let mut inherited = String::new();
        let paint = |spec: &PaintSpec| match spec {
            PaintSpec::None => "none".to_owned(),
            PaintSpec::Color(color) => format!("#{}", color.hex()),
            PaintSpec::CurrentColor => "currentColor".to_owned(),
            PaintSpec::Url(id, _) => format!("url(#{})", escape_attribute(id)),
        };
        let fill = paint(&parent.fill);
        let stroke = paint(&parent.stroke);
        let fill_alpha = match &parent.fill {
            PaintSpec::Color(color) => color.a,
            _ => 1.0,
        } * parent.fill_opacity;
        let stroke_alpha = match &parent.stroke {
            PaintSpec::Color(color) => color.a,
            _ => 1.0,
        } * parent.stroke_opacity;
        inherited.push_str(&format!(
            r##" fill="{fill}" fill-opacity="{fill_alpha}" stroke="{stroke}" stroke-opacity="{stroke_alpha}" stroke-width="{}" fill-rule="{}" color="#{}" font-family="{}" font-size="{}" font-weight="{}" font-style="{}" text-anchor="{}" opacity="{}""##,
            parent.stroke_width,
            if parent.even_odd { "evenodd" } else { "nonzero" },
            parent.color.hex(),
            escape_attribute(&parent.family),
            parent.font_size,
            if parent.bold { "bold" } else { "normal" },
            if parent.italic { "italic" } else { "normal" },
            match parent.anchor {
                Anchor::Start => "start",
                Anchor::Middle => "middle",
                Anchor::End => "end",
            },
            parent.opacity,
        ));
        if !parent.visible {
            inherited.push_str(r#" visibility="hidden""#);
        }
        let element = &self.text[node.range()];
        Some(format!(
            r#"<svg xmlns="{SVG_NAMESPACE}"{namespaces} width="{w}" height="{h}" viewBox="{x} {y} {w} {h}"><defs>{resources}</defs><g transform="matrix({a} {b} {c} {d} {e} {f})"{inherited}>{element}</g></svg>"#,
            namespaces = self.namespaces,
            x = view[0],
            y = view[1],
            w = view[2],
            h = view[3],
            a = ctm.a,
            b = ctm.b,
            c = ctm.c,
            d = ctm.d,
            e = ctm.e,
            f = ctm.f,
        ))
    }

    /// The page's resource elements, plus elements `node` references through
    /// `<use>` that sit outside them.
    fn resources(&mut self, node: roxmltree::Node<'a, 'input>) -> String {
        let shared = self
            .resources
            .get_or_insert_with(|| {
                let mut copied = String::new();
                let document = node.document();
                for candidate in document.descendants().filter(roxmltree::Node::is_element) {
                    let name = candidate.tag_name().name();
                    if !RESOURCE_TAGS.contains(&name) {
                        continue;
                    }
                    let nested = candidate
                        .ancestors()
                        .skip(1)
                        .any(|ancestor| RESOURCE_TAGS.contains(&ancestor.tag_name().name()));
                    if nested {
                        continue;
                    }
                    if name == "defs" {
                        for child in candidate.children() {
                            copied.push_str(&self.text[child.range()]);
                        }
                    } else {
                        copied.push_str(&self.text[candidate.range()]);
                    }
                }
                copied
            })
            .clone();
        let mut extra = String::new();
        let mut seen = HashSet::new();
        let mut pending = node
            .descendants()
            .filter_map(href)
            .filter_map(|value| value.strip_prefix('#').map(str::to_owned))
            .collect::<Vec<_>>();
        while let Some(id) = pending.pop() {
            if seen.len() >= 32 || !seen.insert(id.clone()) {
                continue;
            }
            let Some(target) = self.ids.get(id.as_str()).copied() else {
                continue;
            };
            let inside_resource = target
                .ancestors()
                .any(|ancestor| RESOURCE_TAGS.contains(&ancestor.tag_name().name()));
            let inside_node = target.ancestors().any(|ancestor| ancestor == node);
            if inside_resource || inside_node {
                continue;
            }
            extra.push_str(&self.text[target.range()]);
            pending.extend(
                target
                    .descendants()
                    .filter_map(href)
                    .filter_map(|value| value.strip_prefix('#').map(str::to_owned)),
            );
        }
        shared + &extra
    }
}

struct TextState {
    lines: Vec<LineBuild>,
    x: f64,
    y: f64,
    pending_space: bool,
}

struct LineBuild {
    x: f64,
    y: f64,
    anchor: Anchor,
    runs: Vec<RunBuild>,
}

struct RunBuild {
    text: String,
    style: Style,
    color: Rgba,
    preserve: bool,
}

impl RunBuild {
    fn style_matches(&self, style: &Style, color: Rgba) -> bool {
        self.color == color
            && self.preserve == style.preserve_space
            && self.style.family == style.family
            && self.style.font_size == style.font_size
            && self.style.bold == style.bold
            && self.style.italic == style.italic
            && self.style.underline == style.underline
            && self.style.strike == style.strike
            && self.style.shift == style.shift
    }
}

/// The element's own `transform`: identity when it has none, `None` when it
/// cannot be read.
fn transform_of(node: roxmltree::Node<'_, '_>) -> Option<Affine> {
    match node.attribute("transform") {
        None => Some(Affine::IDENTITY),
        Some(value) => svgtypes::Transform::from_str(value).ok().map(|t| Affine {
            a: t.a,
            b: t.b,
            c: t.c,
            d: t.d,
            e: t.e,
            f: t.f,
        }),
    }
}

/// Give `item` the shadow a filter drew under it. A group casts it from its
/// first member when that member is an opaque backdrop that every other
/// member sits on, such as a card with its text; anything else is refused.
fn cast_shadow(item: &mut Item, shadow: Shadow) -> bool {
    match item {
        Item::Shape(shape) if shape.shadow.is_none() => {
            shape.shadow = Some(shadow);
            true
        }
        Item::Image(image) if image.shadow.is_none() => {
            image.shadow = Some(shadow);
            true
        }
        Item::Group(group) => {
            let Some((first, rest)) = group.children.split_first_mut() else {
                return false;
            };
            let opaque = match &*first {
                Item::Shape(shape) => match &shape.fill {
                    Some(Paint::Solid(color)) => color.a >= 0.999,
                    Some(Paint::Gradient(gradient)) => {
                        gradient.stops.iter().all(|(_, color)| color.a >= 0.999)
                    }
                    None => false,
                },
                _ => false,
            };
            let backdrop = first.bounds();
            opaque
                && rest
                    .iter()
                    .all(|member| backdrop.contains(&member.bounds(), 0.75))
                && cast_shadow(first, shadow)
        }
        _ => false,
    }
}

fn element_id(node: roxmltree::Node<'_, '_>) -> Option<String> {
    node.attribute("id")
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

fn href<'a>(node: roxmltree::Node<'a, '_>) -> Option<&'a str> {
    node.attribute("href")
        .or_else(|| node.attribute((XLINK_NAMESPACE, "href")))
}

pub(crate) fn url_reference(value: &str) -> Option<String> {
    let inner = value.trim().strip_prefix("url(")?;
    let end = inner.find(')')?;
    let target = inner[..end].trim().trim_matches(['\'', '"']);
    target.strip_prefix('#').map(str::to_owned)
}

fn parse_paint(value: &str) -> Option<PaintSpec> {
    let value = value.trim();
    if value == "none" {
        return Some(PaintSpec::None);
    }
    if value == "currentColor" {
        return Some(PaintSpec::CurrentColor);
    }
    if value.starts_with("url(") {
        let id = url_reference(value)?;
        let end = value.find(')')?;
        let fallback = parse_paint(&value[end + 1..]).map(Box::new);
        return Some(PaintSpec::Url(id, fallback));
    }
    if value.is_empty() {
        return None;
    }
    parse_color(value).map(PaintSpec::Color)
}

pub(crate) fn parse_color(value: &str) -> Option<Rgba> {
    let color = svgtypes::Color::from_str(value.trim()).ok()?;
    Some(Rgba {
        r: color.red,
        g: color.green,
        b: color.blue,
        a: f64::from(color.alpha) / 255.0,
    })
}

fn parse_opacity(value: &str) -> Option<f64> {
    let value = value.trim();
    let number = match value.strip_suffix('%') {
        Some(percent) => percent.trim().parse::<f64>().ok()? / 100.0,
        None => value.parse::<f64>().ok()?,
    };
    number.is_finite().then(|| number.clamp(0.0, 1.0))
}

/// The first family of a `font-family` list, with generic names mapped to
/// the faces Office and draw.io substitute for them.
/// The family an Office application can match for a CSS font-family list,
/// and whether the name itself says bold or italic. PDF-derived names carry
/// a subset prefix and the face in the name ("ABCDEF+Arial-BoldMT",
/// "Helvetica Bold"), which no font menu lists.
fn font_family(value: &str) -> (String, bool, bool) {
    let first = value
        .split(',')
        .map(|family| family.trim().trim_matches(['\'', '"']).trim())
        .find(|family| !family.is_empty())
        .unwrap_or("Arial");
    let generic = match first.to_ascii_lowercase().as_str() {
        "sans-serif" | "system-ui" | "ui-sans-serif" | "-apple-system" => Some("Arial"),
        "serif" | "ui-serif" => Some("Times New Roman"),
        "monospace" | "ui-monospace" => Some("Courier New"),
        "cursive" => Some("Comic Sans MS"),
        "fantasy" => Some("Impact"),
        _ => None,
    };
    if let Some(generic) = generic {
        return (generic.into(), false, false);
    }
    let mut name = first;
    if let Some((prefix, rest)) = name.split_once('+')
        && prefix.len() == 6
        && prefix.bytes().all(|byte| byte.is_ascii_uppercase())
        && !rest.is_empty()
    {
        name = rest;
    }
    let (mut bold, mut italic) = (false, false);
    let mut words = name
        .split([' ', '-', ','])
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    while words.len() > 1 {
        let last = words[words.len() - 1].to_ascii_lowercase();
        let face = last.trim_end_matches("psmt").trim_end_matches("mt");
        let known = match face {
            "bold" | "semibold" | "demibold" | "black" | "heavy" | "extrabold" => {
                bold = true;
                true
            }
            "italic" | "oblique" => {
                italic = true;
                true
            }
            "bolditalic" | "boldoblique" => {
                bold = true;
                italic = true;
                true
            }
            "regular" | "roman" | "book" | "medium" | "normal" | "" => true,
            _ => false,
        };
        if !known {
            break;
        }
        words.pop();
    }
    let mut family = words.join(" ");
    if family.is_empty() {
        family = name.to_owned();
    }
    // "ArialMT" and "TimesNewRomanPSMT" are the PostScript names of the
    // fonts Office lists as "Arial" and "Times New Roman".
    for (postscript, office) in [
        ("ArialMT", "Arial"),
        ("TimesNewRomanPSMT", "Times New Roman"),
        ("TimesNewRoman", "Times New Roman"),
        ("CourierNewPSMT", "Courier New"),
        ("CourierNew", "Courier New"),
    ] {
        if family == postscript {
            family = office.to_owned();
        }
    }
    (family, bold, italic)
}

/// Path data as segments, and whether all of it parsed.
pub(crate) fn path_segments(data: &str) -> (Vec<Segment>, bool) {
    let mut segments = Vec::new();
    let mut current = Point { x: 0.0, y: 0.0 };
    let mut complete = true;
    for segment in svgtypes::SimplifyingPathParser::from(data) {
        let Ok(segment) = segment else {
            complete = false;
            break;
        };
        use svgtypes::SimplePathSegment as S;
        match segment {
            S::MoveTo { x, y } => {
                current = Point { x, y };
                segments.push(Segment::Move(current));
            }
            S::LineTo { x, y } => {
                current = Point { x, y };
                segments.push(Segment::Line(current));
            }
            S::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                current = Point { x, y };
                segments.push(Segment::Cubic(
                    Point { x: x1, y: y1 },
                    Point { x: x2, y: y2 },
                    current,
                ));
            }
            S::Quadratic { x1, y1, x, y } => {
                let start = current;
                current = Point { x, y };
                segments.push(Segment::Cubic(
                    Point {
                        x: start.x + 2.0 / 3.0 * (x1 - start.x),
                        y: start.y + 2.0 / 3.0 * (y1 - start.y),
                    },
                    Point {
                        x: x + 2.0 / 3.0 * (x1 - x),
                        y: y + 2.0 / 3.0 * (y1 - y),
                    },
                    current,
                ));
            }
            S::ClosePath => segments.push(Segment::Close),
        }
    }
    // A path that never draws anything after its last move adds nothing.
    while matches!(segments.last(), Some(Segment::Move(_))) {
        segments.pop();
    }
    (segments, complete)
}

fn rectangle(x: f64, y: f64, width: f64, height: f64) -> Vec<Segment> {
    vec![
        Segment::Move(Point { x, y }),
        Segment::Line(Point { x: x + width, y }),
        Segment::Line(Point {
            x: x + width,
            y: y + height,
        }),
        Segment::Line(Point { x, y: y + height }),
        Segment::Close,
    ]
}

fn rounded_rectangle(x: f64, y: f64, width: f64, height: f64, rx: f64, ry: f64) -> Vec<Segment> {
    let (kx, ky) = (rx * KAPPA, ry * KAPPA);
    let (right, bottom) = (x + width, y + height);
    let p = |x, y| Point { x, y };
    vec![
        Segment::Move(p(x + rx, y)),
        Segment::Line(p(right - rx, y)),
        Segment::Cubic(
            p(right - rx + kx, y),
            p(right, y + ry - ky),
            p(right, y + ry),
        ),
        Segment::Line(p(right, bottom - ry)),
        Segment::Cubic(
            p(right, bottom - ry + ky),
            p(right - rx + kx, bottom),
            p(right - rx, bottom),
        ),
        Segment::Line(p(x + rx, bottom)),
        Segment::Cubic(
            p(x + rx - kx, bottom),
            p(x, bottom - ry + ky),
            p(x, bottom - ry),
        ),
        Segment::Line(p(x, y + ry)),
        Segment::Cubic(p(x, y + ry - ky), p(x + rx - kx, y), p(x + rx, y)),
        Segment::Close,
    ]
}

fn ellipse(cx: f64, cy: f64, rx: f64, ry: f64) -> Vec<Segment> {
    let (kx, ky) = (rx * KAPPA, ry * KAPPA);
    let p = |x, y| Point { x, y };
    vec![
        Segment::Move(p(cx + rx, cy)),
        Segment::Cubic(p(cx + rx, cy + ky), p(cx + kx, cy + ry), p(cx, cy + ry)),
        Segment::Cubic(p(cx - kx, cy + ry), p(cx - rx, cy + ky), p(cx - rx, cy)),
        Segment::Cubic(p(cx - rx, cy - ky), p(cx - kx, cy - ry), p(cx, cy - ry)),
        Segment::Cubic(p(cx + kx, cy - ry), p(cx + rx, cy - ky), p(cx + rx, cy)),
        Segment::Close,
    ]
}

/// The box `points` outline when they trace an axis-aligned rectangle, with
/// or without repeating the first corner.
fn axis_aligned_rectangle(points: &[Point]) -> Option<Bounds> {
    let mut corners = points.to_vec();
    if corners.len() == 5 && near(corners[0], corners[4]) {
        corners.pop();
    }
    if corners.len() != 4 || corners.iter().any(|point| !point.x.is_finite()) {
        return None;
    }
    for index in 0..4 {
        let from = corners[index];
        let to = corners[(index + 1) % 4];
        let horizontal = (from.y - to.y).abs() < 1e-6;
        let vertical = (from.x - to.x).abs() < 1e-6;
        if horizontal == vertical {
            return None;
        }
    }
    let mut bounds = Bounds::EMPTY;
    for point in &corners {
        bounds.include(*point);
    }
    (bounds.width() > 0.0 && bounds.height() > 0.0).then_some(bounds)
}

fn near(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6
}

fn image_size_png_jpeg(bytes: &[u8]) -> Option<(f64, f64)> {
    let (width, height) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    (width > 0 && height > 0).then(|| (f64::from(width), f64::from(height)))
}

fn gif_size(bytes: &[u8]) -> Option<(f64, f64)> {
    let decoder = gif::DecodeOptions::new()
        .read_info(std::io::Cursor::new(bytes))
        .ok()?;
    let (width, height) = (decoder.width(), decoder.height());
    (width > 0 && height > 0).then(|| (f64::from(width), f64::from(height)))
}

/// Office reads WebP only in recent releases, so a WebP image is stored as
/// PNG.
fn webp_to_png(bytes: &[u8]) -> Option<(Vec<u8>, (f64, f64))> {
    let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 64 * 1024 * 1024 {
        return None;
    }
    let has_alpha = decoder.has_alpha();
    let mut buffer = vec![0; decoder.output_buffer_size()?];
    decoder.read_image(&mut buffer).ok()?;
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, width, height);
        encoder.set_color(if has_alpha {
            png::ColorType::Rgba
        } else {
            png::ColorType::Rgb
        });
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&buffer).ok()?;
    }
    Some((png, (f64::from(width), f64::from(height))))
}

/// The page with every element in `ranges` cut out.
pub(crate) fn remove_ranges(source: &[u8], mut ranges: Vec<Range<usize>>) -> Vec<u8> {
    ranges.sort_by_key(|range| (range.start, std::cmp::Reverse(range.end)));
    let mut kept = Vec::with_capacity(source.len());
    let mut position = 0usize;
    for range in ranges {
        if range.start < position || range.end > source.len() {
            continue;
        }
        kept.extend_from_slice(&source[position..range.start]);
        position = range.end;
    }
    kept.extend_from_slice(&source[position..]);
    kept
}

pub(crate) fn escape_attribute(value: &str) -> String {
    escape_text(value).replace('"', "&quot;")
}

pub(crate) fn escape_text(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            // Characters XML 1.0 cannot carry at all.
            '\u{0}'..='\u{8}'
            | '\u{b}'
            | '\u{c}'
            | '\u{e}'..='\u{1f}'
            | '\u{fffe}'
            | '\u{ffff}' => {}
            other => escaped.push(other),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_face_names_that_pdf_fonts_carry() {
        assert_eq!(
            font_family("Helvetica Bold"),
            ("Helvetica".into(), true, false)
        );
        assert_eq!(
            font_family("ABCDEF+Arial-BoldMT"),
            ("Arial".into(), true, false)
        );
        assert_eq!(
            font_family("TimesNewRomanPSMT"),
            ("Times New Roman".into(), false, false)
        );
        assert_eq!(
            font_family("'Noto Sans JP', sans-serif"),
            ("Noto Sans JP".into(), false, false)
        );
        assert_eq!(font_family("sans-serif"), ("Arial".into(), false, false));
        assert_eq!(font_family("Bold"), ("Bold".into(), false, false));
    }

    use super::*;

    fn options() -> usvg::Options<'static> {
        usvg::Options::default()
    }

    fn scene(svg: &str) -> Scene {
        let (width, height) = super::super::svg_dimensions(svg.as_bytes()).unwrap();
        build_scene(svg.as_bytes(), width, height, &options()).unwrap()
    }

    #[test]
    fn scales_a_drop_shadow_with_the_element_and_keeps_clipped_text_quiet() {
        let page = scene(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200pt" height="200pt" viewBox="0 0 100 100">
<defs><filter id="shadow"><feDropShadow dx="1" dy="2" stdDeviation="0.5"/></filter>
<clipPath id="cell"><rect x="0" y="40" width="90" height="20"/></clipPath></defs>
<g transform="translate(10 10) scale(2)"><rect width="20" height="10" fill="#ff0000" filter="url(#shadow)"/></g>
<text x="2" y="55" font-size="8" clip-path="url(#cell)">fits</text>
</svg>"##,
        );
        let Item::Shape(shape) = &page.items[0] else {
            panic!("{:?}", page.items);
        };
        let shadow = shape.shadow.expect("shadow");
        // viewBox units are 2 page points, and the group doubles them again.
        assert!((shadow.dx - 4.0).abs() < 1e-9, "{shadow:?}");
        assert!((shadow.dy - 8.0).abs() < 1e-9, "{shadow:?}");
        assert!((shadow.blur - 2.0).abs() < 1e-9, "{shadow:?}");
        assert_eq!(shadow.color, Rgba::BLACK);
        assert!(page.notes.contains_key(SHADOW_NOTE));
        // Text well inside its clip is not reported as possibly running out.
        assert!(
            !page
                .notes
                .keys()
                .any(|note| note.contains("clip rectangles on text")),
            "{:?}",
            page.notes
        );
    }

    #[test]
    fn reads_shapes_in_page_points() {
        let scene = scene(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100">
            <rect x="10" y="20" width="30" height="40" fill="#ff0000" stroke="blue" stroke-width="2"/>
            <circle cx="100" cy="50" r="10" fill="green" fill-opacity="0.5"/>
            <line x1="0" y1="0" x2="200" y2="100" stroke="black"/>
            <path d="M 0 0 Q 10 10 20 0 A 5 5 0 0 1 30 0" fill="none" stroke="black"/>
            </svg>"##,
        );
        assert_eq!(scene.items.len(), 4);
        let Item::Shape(rect) = &scene.items[0] else {
            panic!("{:?}", scene.items[0]);
        };
        assert_eq!(rect.kind, ShapeKind::Rect);
        assert!((rect.bounds.x0 - 7.5).abs() < 1e-9, "{:?}", rect.bounds);
        assert_eq!(
            rect.fill,
            Some(Paint::Solid(Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 1.0
            }))
        );
        assert!((rect.stroke.as_ref().unwrap().width - 1.5).abs() < 1e-9);
        let Item::Shape(circle) = &scene.items[1] else {
            panic!()
        };
        assert_eq!(circle.kind, ShapeKind::Ellipse);
        assert_eq!(circle.fill.as_ref().unwrap().representative().a, 0.5);
        let Item::Shape(line) = &scene.items[2] else {
            panic!()
        };
        assert_eq!(line.kind, ShapeKind::Line);
        let Item::Shape(path) = &scene.items[3] else {
            panic!()
        };
        assert_eq!(path.kind, ShapeKind::Path);
        assert!(
            path.segments
                .iter()
                .all(|segment| !matches!(segment, Segment::Line(_)))
        );
    }

    #[test]
    fn reads_text_lines_runs_and_css() {
        let scene = scene(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
            <style>.title { font-weight: bold; fill: #336699 } text { font-family: 'Helvetica', sans-serif }</style>
            <text class="title" x="10" y="20" font-size="12">Hello <tspan font-style="italic">world</tspan>
              <tspan x="10" dy="15">Second line</tspan></text>
            </svg>"##,
        );
        let Item::Text(text) = &scene.items[0] else {
            panic!("{:?}", scene.items);
        };
        assert_eq!(text.lines.len(), 2);
        assert_eq!(text.lines[0].text(), "Hello world");
        assert_eq!(text.lines[1].text(), "Second line");
        let first = &text.lines[0].runs[0];
        assert!(first.bold);
        assert_eq!(first.family, "Helvetica");
        assert_eq!(first.color.hex(), "336699");
        assert!((first.size - 9.0).abs() < 1e-9);
        assert!(text.lines[0].runs[1].italic);
        assert!((text.lines[1].origin.y - 26.25).abs() < 1e-9);
    }

    #[test]
    fn keeps_unsupported_elements_as_pictures() {
        let scene = scene(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <defs><filter id="blur"><feGaussianBlur stdDeviation="2"/></filter>
            <clipPath id="round"><circle cx="50" cy="50" r="20"/></clipPath></defs>
            <rect x="10" y="10" width="20" height="20" filter="url(#blur)"/>
            <rect x="40" y="40" width="40" height="40" clip-path="url(#round)"/>
            <rect x="0" y="90" width="10" height="10"/>
            </svg>"##,
        );
        assert_eq!(scene.counts().pictures, 2);
        assert_eq!(scene.counts().shapes, 1);
        assert_eq!(scene.picture_reasons.get("filter effect"), Some(&1));
        assert_eq!(
            scene
                .picture_reasons
                .get("clip path that is not a rectangle"),
            Some(&1)
        );
        let Item::Picture(picture) = &scene.items[0] else {
            panic!()
        };
        assert!(
            picture.bounds.x0 > 0.0 && picture.bounds.x1 < 40.0,
            "{:?}",
            picture.bounds
        );
        let document = String::from_utf8(picture.svg.clone()).unwrap();
        assert!(document.contains("feGaussianBlur"), "{document}");
    }

    #[test]
    fn survives_recursive_use_invalid_numbers_and_deep_groups() {
        let mut deep =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">"#);
        deep.push_str(&"<g>".repeat(100));
        deep.push_str(r#"<rect width="5" height="5"/>"#);
        deep.push_str(&"</g>".repeat(100));
        deep.push_str("</svg>");
        let nested = scene(&deep);
        assert_eq!(nested.counts().pictures, 1);

        let broken = scene(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10">
            <g id="a"><rect width="1" height="1"/><use href="#b"/></g><g id="b"><use xlink:href="#a"/></g>
            <rect x="NaN" width="1" height="1"/><path d="M 0 0 L 1e999 0"/><rect width="1e308" height="1e308" transform="scale(1e308)"/>
            </svg>"##,
        );
        assert!(
            broken
                .notes
                .contains_key("recursive <use> references were skipped"),
            "{:?}",
            broken.notes
        );
        assert!(
            broken.notes.keys().any(|note| note.contains("invalid")),
            "{:?}",
            broken.notes
        );
    }

    #[test]
    fn exponential_use_stays_one_page_picture() {
        let mut svg = String::from(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><rect id="l0" width="1" height="1"/>"#,
        );
        for level in 1..12 {
            svg.push_str(&format!(r#"<g id="l{level}">"#));
            for _ in 0..10 {
                svg.push_str(&format!(r##"<use href="#l{}"/>"##, level - 1));
            }
            svg.push_str("</g>");
        }
        svg.push_str(r##"</defs><use href="#l11"/></svg>"##);
        let scene = scene(&svg);
        assert_eq!(
            scene.whole_page,
            Some("too many elements to rebuild one by one")
        );
    }

    #[test]
    fn parses_simple_selectors_only() {
        assert!(parse_selector("rect.a.b#c").is_some());
        assert!(parse_selector("g > rect").is_none());
        assert!(parse_selector("a:hover").is_none());
        assert_eq!(parse_selector("#x").unwrap().1, 100);
    }
}
