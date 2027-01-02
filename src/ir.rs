//! Output-independent page model used by all input converters.
//!
//! Coordinates are expressed in points with the origin at the page's top-left.
//! [`Page::nodes`] is paint-ordered: later nodes are drawn above earlier nodes.
//! Matrix values use SVG's `[a, b, c, d, e, f]` affine convention.

use serde::Serialize;

pub type Matrix = [f64; 6];
pub const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OuterShadow {
    pub color: String,
    pub opacity: f64,
    pub blur_radius: f64,
    pub distance: f64,
    pub direction_degrees: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GlowEffect {
    pub color: String,
    pub opacity: f64,
    pub radius: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImageColorEffect {
    Duotone {
        dark: String,
        light: String,
    },
    Grayscale,
    /// Black below this share of light, and white above it.
    Threshold {
        level: f64,
    },
    Luminance {
        brightness: f64,
        contrast: f64,
    },
    ColorChange {
        from: String,
        to: String,
        to_opacity: f64,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SourceMeta {
    pub kind: String,
    pub source_id: String,
    pub semantic_role: String,
    pub alt_text: String,
    pub blend_mode: String,
    pub mask_id: String,
    pub image_rendering: String,
    pub isolation: bool,
    pub alpha_is_shape: bool,
    pub shape_rendering: String,
    /// The text to extract in place of the one drawn, as PDF `/ActualText`
    /// gives it. It belongs to a run of nodes: the first one carries it and
    /// the others an empty string. The drawing is not affected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outer_shadow: Option<OuterShadow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glow: Option<GlowEffect>,
    /// How far into the object its edges fade, `<a:softEdge>`, in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_edge: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub image_effects: Vec<ImageColorEffect>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Paint {
    #[default]
    None,
    Solid {
        color: String,
        opacity: f64,
    },
    LinearGradient(Box<LinearGradient>),
    RadialGradient(Box<RadialGradient>),
    PatternRef {
        id: String,
        opacity: f64,
    },
}

impl Paint {
    #[must_use]
    pub fn solid(color: impl Into<String>) -> Self {
        Self::Solid {
            color: color.into(),
            opacity: 1.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GradientStop {
    pub offset: f64,
    pub color: String,
    pub opacity: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LinearGradient {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub stops: Vec<GradientStop>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RadialGradient {
    pub fx: f64,
    pub fy: f64,
    pub fr: f64,
    pub cx: f64,
    pub cy: f64,
    pub radius: f64,
    pub transform: Matrix,
    pub stops: Vec<GradientStop>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Stroke {
    pub paint: Paint,
    pub width: f64,
    pub line_cap: LineCap,
    pub line_join: LineJoin,
    pub miter_limit: f64,
    pub dash_array: Vec<f64>,
    pub dash_offset: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LineCap {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LineJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextRun {
    pub text: String,
    pub font_family: String,
    pub font_size: f64,
    pub bold: bool,
    pub italic: bool,
    pub fill: Paint,
    pub baseline_shift: f64,
    /// Optional glyph origins in the text node's local coordinate space.
    ///
    /// PDF text frequently carries exact per-glyph advances that cannot be
    /// reproduced by a substitute font. When this has one entry per Unicode
    /// scalar in `text`, the SVG writer emits positioned child tspans.
    pub glyph_x_offsets: Vec<f64>,
    /// Optional expected advance in the text node's local coordinate space.
    ///
    /// PDF fonts frequently use widths that differ materially from the
    /// browser fallback font. SVG `textLength` keeps the editable text aligned
    /// to the source document without forcing all text to outlines.
    pub target_advance: Option<f64>,
    /// What each space is wider by (`word-spacing`), as in a line whose words
    /// are spread to fill it. `target_advance` counts it.
    #[serde(skip_serializing_if = "is_zero")]
    pub word_spacing: f64,
    /// Draws a line under the run (`text-decoration: underline`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub underline: bool,
    /// Draws a line through the run (`text-decoration: line-through`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub line_through: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

impl Default for TextRun {
    fn default() -> Self {
        Self {
            text: String::new(),
            font_family: "Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif".into(),
            font_size: 12.0,
            bold: false,
            italic: false,
            fill: Paint::solid("#000000"),
            baseline_shift: 0.0,
            glyph_x_offsets: Vec::new(),
            target_advance: None,
            word_spacing: 0.0,
            underline: false,
            line_through: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAnchor {
    #[default]
    Start,
    Middle,
    End,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Node {
    Path {
        id: String,
        d: String,
        fill_rule: String,
        fill: Paint,
        stroke: Stroke,
        transform: Matrix,
        clip_id: Option<String>,
        meta: SourceMeta,
    },
    Text {
        id: String,
        x: f64,
        y: f64,
        runs: Vec<TextRun>,
        anchor: TextAnchor,
        transform: Matrix,
        opacity: f64,
        stroke: Stroke,
        clip_id: Option<String>,
        meta: SourceMeta,
    },
    Image {
        id: String,
        href: String,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        transform: Matrix,
        opacity: f64,
        clip_id: Option<String>,
        meta: SourceMeta,
    },
    Group {
        id: String,
        nodes: Vec<Node>,
        transform: Matrix,
        opacity: f64,
        clip_id: Option<String>,
        meta: SourceMeta,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ClipPath {
    pub id: String,
    pub d: String,
    pub transform: Matrix,
    pub fill_rule: String,
    pub parent_id: Option<String>,
    pub additional_paths: Vec<ClipMember>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ClipMember {
    pub d: String,
    pub transform: Matrix,
    pub fill_rule: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MaskDefinition {
    pub id: String,
    pub mask_type: String,
    pub nodes: Vec<Node>,
    pub transfer_values: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TilingPatternDefinition {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub transform: Matrix,
    pub nodes: Vec<Node>,
}

/// A hyperlink the source document attaches to text, a picture or a shape.
///
/// Readers record the target as the document writes it and never follow it.
/// `text` is the linked text, empty for a linked picture or a shape without
/// text; `source_id` names the source shape, as in [`SourceMeta::source_id`]
/// of the nodes drawn from it; `rect` is the clickable area as
/// `[x, y, width, height]` in page coordinates when the source gives one, as
/// a PDF link annotation does.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Hyperlink {
    pub href: String,
    pub text: String,
    pub source_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rect: Option<[f64; 4]>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Page {
    pub number: usize,
    pub width: f64,
    pub height: f64,
    pub source_format: String,
    pub title: String,
    pub description: String,
    /// The source document this page was drawn from, kept verbatim so a
    /// reverse conversion can restore it instead of packaging a picture.
    ///
    /// draw.io writes the same thing into its own SVG exports, as the `content`
    /// attribute on the root element, and reads it back when the SVG is opened
    /// as a diagram.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embedded_source: Option<String>,
    pub nodes: Vec<Node>,
    pub clips: Vec<ClipPath>,
    pub masks: Vec<MaskDefinition>,
    pub patterns: Vec<TilingPatternDefinition>,
    pub warnings: Vec<String>,
    /// Hyperlinks the source attaches to this page's text and shapes. They
    /// are not drawn into the SVG; `docsvg web` turns them into links.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Hyperlink>,
    /// How the source's own coordinates map onto this page, when the reader
    /// knows: PDF user space (with the CropBox, /Rotate and /UserUnit
    /// applied), DXF model space, or the user space of an SVG input. Used by
    /// [`crate::sdk`] to turn source coordinates into page points and back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_space: Option<SourceSpace>,
    /// Facts a reader records about the source page beyond what is drawn,
    /// such as an SXF sheet's paper size, views, layers and the items it
    /// could not draw. Copied into the page's entry in `conversion.json`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_report: Option<serde_json::Value>,
    /// Text nodes that one text-showing operator of the source drew one
    /// after the other, by node id in drawing order: the strings of a PDF
    /// `TJ` array, which the reader draws as separate text nodes. Nothing
    /// of it is drawn; [`crate::sdk::manifest`] uses it to mark text
    /// elements that continue the one before them. Only sequences of two
    /// or more nodes are recorded.
    #[serde(skip)]
    pub text_sequences: Vec<Vec<String>>,
}

/// A coordinate space of the source document and the matrix that takes a
/// point in it to page points (top-left origin, y down).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SourceSpace {
    /// A stable name such as `pdf-user-space`, `dxf-model-space` or
    /// `svg-user-space`.
    pub name: String,
    /// The unit the source space is nominally measured in, such as `pt` or
    /// `drawing-unit`: a label, not a conversion factor. For
    /// `pdf-user-space` it is always `pt`, the size of a user space unit
    /// before the page's `/UserUnit`; on a page with `/UserUnit` 72 one
    /// source coordinate is 72 pt and the label is still `pt`. Lengths in
    /// points come from [`Self::to_page`], never from this label.
    pub unit: String,
    /// Source point to page point, in SVG's `[a, b, c, d, e, f]` order. The
    /// whole mapping: for a PDF the `/UserUnit` scale, the `/Rotate` turn,
    /// the flip to y down and the visible box's origin.
    pub to_page: Matrix,
    /// The part of the source space the page shows, `[x0, y0, x1, y1]` in
    /// raw source coordinates, when there is one (a PDF's visible CropBox,
    /// as the file gives it: not scaled by `/UserUnit`, not rotated).
    /// [`Self::to_page`] takes its corners to the corners of the page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible_box: Option<[f64; 4]>,
    /// Page rotation the reader applied, in degrees clockwise (PDF /Rotate).
    pub rotation: i32,
}

impl Page {
    #[must_use]
    pub fn new(number: usize, width: f64, height: f64, source_format: &str) -> Self {
        Self {
            number,
            width,
            height,
            source_format: source_format.into(),
            title: String::new(),
            description: String::new(),
            embedded_source: None,
            nodes: Vec::new(),
            clips: Vec::new(),
            masks: Vec::new(),
            patterns: Vec::new(),
            warnings: Vec::new(),
            links: Vec::new(),
            source_space: None,
            source_report: None,
            text_sequences: Vec::new(),
        }
    }

    pub fn warn(&mut self, warning: impl Into<String>) {
        let warning = warning.into();
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    /// Removes what no SVG renderer can draw, whatever reader produced it:
    /// a page size that is not a finite positive number, and paths whose
    /// data carries `inf` or `NaN`. Numeric fields are already written as
    /// finite numbers; path data is preformatted by each reader, so a
    /// non-finite coordinate survives into it as text.
    pub(crate) fn drop_undrawable(&mut self) {
        let drawable = |length: f64| length.is_finite() && length > 0.0;
        if !(drawable(self.width) && drawable(self.height)) {
            self.warn(format!(
                "page size {} x {} is not drawable; the page is {UNDRAWABLE_PAGE_WIDTH} x {UNDRAWABLE_PAGE_HEIGHT} points instead",
                self.width, self.height
            ));
            self.width = UNDRAWABLE_PAGE_WIDTH;
            self.height = UNDRAWABLE_PAGE_HEIGHT;
        }
        let longest = self.width.max(self.height);
        if longest > MAX_DRAWABLE_PAGE_POINTS {
            // Renderers keep lengths in 32-bit floats or fixed point, so a
            // page this large is refused outright. Scaling the content keeps
            // every shape; clip paths and masks follow the group transform.
            let scale = MAX_DRAWABLE_PAGE_POINTS / longest;
            self.warn(format!(
                "page is {} x {} points, larger than renderers draw; it is scaled by {scale:e} to fit within {MAX_DRAWABLE_PAGE_POINTS} points",
                self.width, self.height
            ));
            self.width = (self.width * scale).max(1.0);
            self.height = (self.height * scale).max(1.0);
            let nodes = std::mem::take(&mut self.nodes);
            self.nodes.push(Node::Group {
                id: "docsvg-page-scale".into(),
                nodes,
                transform: [scale, 0.0, 0.0, scale, 0.0, 0.0],
                opacity: 1.0,
                clip_id: None,
                meta: SourceMeta::default(),
            });
        }
        let mut dropped = drop_non_finite_paths(&mut self.nodes);
        for mask in &mut self.masks {
            dropped += drop_non_finite_paths(&mut mask.nodes);
        }
        for pattern in &mut self.patterns {
            dropped += drop_non_finite_paths(&mut pattern.nodes);
        }
        if dropped > 0 {
            self.warn(format!(
                "{dropped} path(s) had non-finite coordinates and were omitted"
            ));
        }
        shrink_svg_images(&mut self.nodes);
        drop_empty_images(&mut self.nodes);
        if let Some(source) = &self.embedded_source {
            let length = escaped_attribute_length(source);
            if length > MAX_EMBEDDED_SOURCE_BYTES {
                self.embedded_source = None;
                self.warn(format!(
                    "the source document is {length} bytes once escaped, more than the {MAX_EMBEDDED_SOURCE_BYTES} bytes XML parsers such as libxml2 read in one attribute; it is not embedded in the SVG, so a reverse conversion restores a picture rather than the source"
                ));
            }
        }
    }
}

/// libxml2, which rsvg uses, refuses an attribute value longer than
/// 10,000,000 bytes unless the caller asks for huge documents, and then
/// refuses the whole SVG. The embedded source is the one attribute that
/// grows with the input rather than with what is drawn.
const MAX_EMBEDDED_SOURCE_BYTES: usize = 10_000_000;

/// The length of `value` as the SVG writer escapes it inside an attribute.
fn escaped_attribute_length(value: &str) -> usize {
    value
        .chars()
        .map(|character| match character {
            '&' => 5,
            '<' | '>' => 4,
            '"' | '\'' => 6,
            '\t' | '\n' | '\r' => 5,
            character if character < ' ' => 0,
            '\u{fffe}' | '\u{ffff}' => 0,
            character => character.len_utf8(),
        })
        .sum()
}

/// Smallest picture side kept. The writer's default precision prints
/// anything under 5e-6 as `0`, and a picture this small is invisible unless
/// a transform scales it up a hundred thousand times.
const MIN_IMAGE_EXTENT: f64 = 1e-5;

/// Removes pictures with no area. SVG draws nothing for an `<image>` of zero
/// width or height, but rsvg fails the whole page with "InvalidSize" when
/// the picture is itself an SVG: a draw.io image 1e-320 high was written
/// with `height="0"`.
fn drop_empty_images(nodes: &mut Vec<Node>) {
    let drawable = |length: f64| length.is_finite() && length >= MIN_IMAGE_EXTENT;
    nodes.retain(|node| {
        !matches!(node, Node::Image { width, height, .. }
            if !(drawable(*width) && drawable(*height)))
    });
    for node in nodes {
        if let Node::Group { nodes, .. } = node {
            drop_empty_images(nodes);
        }
    }
}

/// rsvg draws an embedded SVG picture on a surface of the picture's own
/// size in user units, before any transform, and refuses one past 32,767.
const MAX_SVG_IMAGE_EXTENT: f64 = 32_767.0;

/// Gives an oversized SVG picture a smaller box and scales it back up with
/// its transform: the page looks the same, and the picture is drawn. A
/// picture with a clip keeps its box, because the clip is in the same user
/// space and would scale with it.
fn shrink_svg_images(nodes: &mut [Node]) {
    for node in nodes {
        match node {
            Node::Image {
                href,
                x,
                y,
                width,
                height,
                transform,
                clip_id: None,
                ..
            } if href.starts_with("data:image/svg+xml") => {
                let longest = width.abs().max(height.abs());
                if longest.is_finite() && longest > MAX_SVG_IMAGE_EXTENT {
                    let factor = longest / MAX_SVG_IMAGE_EXTENT;
                    *x /= factor;
                    *y /= factor;
                    *width /= factor;
                    *height /= factor;
                    *transform = compose(*transform, [factor, 0.0, 0.0, factor, 0.0, 0.0]);
                }
            }
            Node::Group { nodes, .. } => shrink_svg_images(nodes),
            _ => {}
        }
    }
}

const UNDRAWABLE_PAGE_WIDTH: f64 = 612.0;
/// About 3.5 km. Browsers stop laying out near 3.3e7 px, and rsvg refuses a
/// page past about 1e38 px; 1e7 points is 1.3e7 px.
const MAX_DRAWABLE_PAGE_POINTS: f64 = 10_000_000.0;
const UNDRAWABLE_PAGE_HEIGHT: f64 = 792.0;

/// Path data is numbers, separators and command letters; none of the
/// commands is `n` or `i`, which is how Rust writes `NaN` and `inf`.
fn has_non_finite_number(d: &str) -> bool {
    // Folded a block at a time without stopping early, which the compiler
    // turns into vector instructions: pages of glyph outlines hold megabytes
    // of path data, and a byte at a time took several percent of converting
    // them. `| 0x20` folds `N` onto `n` and `I` onto `i` and nothing else.
    d.as_bytes().chunks(64).any(|block| {
        block.iter().fold(false, |found, byte| {
            found | (byte | 0x20 == b'n') | (byte | 0x20 == b'i')
        })
    })
}

fn drop_non_finite_paths(nodes: &mut Vec<Node>) -> usize {
    let before = nodes.len();
    nodes.retain(|node| !matches!(node, Node::Path { d, .. } if has_non_finite_number(d)));
    let mut dropped = before - nodes.len();
    for node in nodes {
        if let Node::Group { nodes, .. } = node {
            dropped += drop_non_finite_paths(nodes);
        }
    }
    dropped
}

#[must_use]
pub fn compose(left: Matrix, right: Matrix) -> Matrix {
    let [la, lb, lc, ld, le, lf] = left;
    let [ra, rb, rc, rd, re, rf] = right;
    [
        la * ra + lc * rb,
        lb * ra + ld * rb,
        la * rc + lc * rd,
        lb * rc + ld * rd,
        la * re + lc * rf + le,
        lb * re + ld * rf + lf,
    ]
}

#[must_use]
pub fn transform_point(matrix: Matrix, x: f64, y: f64) -> (f64, f64) {
    let [a, b, c, d, e, f] = matrix;
    (a * x + c * y + e, b * x + d * y + f)
}
