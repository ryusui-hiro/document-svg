//! The records `docsvg web` writes into `web.json`, described by
//! `schemas/web-page-1.0.schema.json`.

use serde::{Deserialize, Serialize};

/// The value of [`WebProject::schema`].
pub const SCHEMA: &str = "document-svg/web-page/1.0";

/// How sure a recorded value is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Certainty {
    /// Read as the source states it.
    #[default]
    Exact,
    /// Worked out by a rule from what the source states, such as a text
    /// width from a font size or a heading from its size.
    Estimated,
    /// Close to the source but not the same, such as a curve's box from its
    /// control points or a link placed by the area it covers.
    Approximate,
    /// Named by the source but not available, such as a picture that lives
    /// in another file.
    Missing,
}

impl Certainty {
    fn is_exact(&self) -> bool {
        *self == Self::Exact
    }
}

/// A box in page points, origin at the top left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn right(&self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.height
    }

    pub fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    pub fn union(&self, other: &Rect) -> Rect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Rect {
            x,
            y,
            width: self.right().max(other.right()) - x,
            height: self.bottom().max(other.bottom()) - y,
        }
    }

    pub fn intersection(&self, other: &Rect) -> Option<Rect> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        (right > x && bottom > y).then_some(Rect {
            x,
            y,
            width: right - x,
            height: bottom - y,
        })
    }

    pub fn area(&self) -> f64 {
        self.width.max(0.0) * self.height.max(0.0)
    }

    /// Whether the boxes touch or come within `gap` points of each other.
    pub fn near(&self, other: &Rect, gap: f64) -> bool {
        self.x <= other.right() + gap
            && other.x <= self.right() + gap
            && self.y <= other.bottom() + gap
            && other.y <= self.bottom() + gap
    }

    pub fn contains_point(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
    }
}

// --- scene manifest --------------------------------------------------------

/// What one page of the source holds, as read from the page model: every
/// text line, shape, picture and group with its place on the page.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SceneManifest {
    /// Page number in the source, from 1.
    pub page: usize,
    /// Page size in points.
    pub width: f64,
    pub height: f64,
    pub source_format: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// The page's background colour, when one shape fills the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Every drawn element in paint order; a group's members follow it.
    pub items: Vec<SceneItem>,
    pub links: Vec<SceneLink>,
    pub colors: Vec<ColorUse>,
    pub fonts: Vec<FontUse>,
    /// What the page names but cannot be had: pictures in other files,
    /// missing clip, mask or pattern definitions, warnings of the reader.
    pub missing: Vec<MissingItem>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Text,
    Shape,
    Image,
    Group,
}

/// What an element became in the web page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemRole {
    Heading,
    #[default]
    Body,
    Link,
    /// The label of a button-like shape.
    Action,
    /// Text kept inside a figure asset.
    FigureText,
    /// A list bullet drawn as its own text.
    Bullet,
    /// Part of a figure asset.
    Figure,
    /// A filled shape behind text, given to the page as a panel background.
    Panel,
    /// The page background.
    Background,
    /// Group containers and shapes with nothing to show.
    Container,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneItem {
    /// The page model's node id: the same id the SVG page carries.
    pub id: String,
    pub kind: ItemKind,
    /// Paint order, from 0.
    pub z: usize,
    /// Box on the page in points, after every transform and clip.
    pub bbox: Rect,
    #[serde(default, skip_serializing_if = "Certainty::is_exact")]
    pub bbox_certainty: Certainty,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub semantic_role: String,
    /// The group this element is drawn in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The page-space transform, when it is not the identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<[f64; 6]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<SceneText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<SceneImage>,
    pub role: ItemRole,
    /// The block or asset of the web page this element went into.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneText {
    pub text: String,
    pub font_family: String,
    /// The largest run's size in points, after the transform's scale.
    pub font_size: f64,
    pub bold: bool,
    pub italic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading_level: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneImage {
    pub media_type: String,
    /// The picture's bytes are in the source; false for a reference to
    /// another file, which is never fetched.
    pub embedded: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub alt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixel_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixel_height: Option<u32>,
}

/// Where a link target came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkOrigin {
    /// The source document links it.
    Source,
    /// The text is an address (`https://…`, `www.…` or an e-mail address).
    Detected,
    /// The behaviour specification gives it.
    Behavior,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneLink {
    pub href: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<Rect>,
    pub origin: LinkOrigin,
    #[serde(default, skip_serializing_if = "Certainty::is_exact")]
    pub certainty: Certainty,
    /// The block the link was placed in; none when it could not be placed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placed_in: Option<String>,
    /// False for a scheme other than http, https, mailto and tel; such a
    /// link is kept as plain text.
    pub safe: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorUse {
    pub color: String,
    pub uses: usize,
    /// text, fill, stroke, background or gradient.
    pub roles: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FontUse {
    pub family: String,
    pub sizes: Vec<f64>,
    pub characters: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MissingItem {
    /// image, clip, mask, pattern, link or reader.
    pub kind: String,
    pub reference: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    pub message: String,
}

// --- page structure --------------------------------------------------------

/// The page as headings, paragraphs, lists, figures, panels and actions in
/// reading order, laid out in rows of columns that reflow by width.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WebPage {
    pub title: String,
    /// BCP 47 language tag of the text.
    pub lang: String,
    #[serde(default, skip_serializing_if = "Certainty::is_exact")]
    pub lang_certainty: Certainty,
    pub theme: Theme,
    pub rows: Vec<Row>,
    /// Button-like parts whose behaviour the source does not say and the
    /// behaviour specification does not give. They are shown as text, never
    /// as working controls.
    pub unimplemented: Vec<Unimplemented>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    pub background: String,
    pub text_color: String,
    pub link_color: String,
    /// CSS font stack: the source's main family, then a generic family.
    pub font_family: String,
    /// The size most of the text is set in, in points; 1rem in the page.
    pub body_size_pt: f64,
    /// The widest the content grows, in CSS pixels.
    pub max_width_px: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub id: String,
    pub columns: Vec<Column>,
    /// The narrowest viewport, in CSS pixels, at which the columns stand
    /// side by side; below it they stack in order. None for one column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_width_px: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub id: String,
    /// Share of the row's width, from the column's width on the page.
    pub weight: f64,
    /// The narrowest this column may be, in CSS pixels.
    pub min_width_px: f64,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    pub size_pt: f64,
    pub bold: bool,
    pub italic: bool,
    /// left, center or right, when the source aligns the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Inline {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        bold: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        italic: bool,
    },
    Link {
        text: String,
        href: String,
        origin: LinkOrigin,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        bold: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        italic: bool,
    },
}

impl Inline {
    pub fn text(&self) -> &str {
        match self {
            Self::Text { text, .. } | Self::Link { text, .. } => text,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Block {
    Heading {
        id: String,
        level: u8,
        inlines: Vec<Inline>,
        style: TextStyle,
        items: Vec<String>,
        #[serde(default, skip_serializing_if = "Certainty::is_exact")]
        certainty: Certainty,
    },
    Paragraph {
        id: String,
        inlines: Vec<Inline>,
        style: TextStyle,
        items: Vec<String>,
        #[serde(default, skip_serializing_if = "Certainty::is_exact")]
        certainty: Certainty,
    },
    List {
        id: String,
        ordered: bool,
        entries: Vec<Vec<Inline>>,
        style: TextStyle,
        items: Vec<String>,
        #[serde(default, skip_serializing_if = "Certainty::is_exact")]
        certainty: Certainty,
    },
    Figure {
        id: String,
        /// Path of the asset in the project, such as `assets/figure-1.svg`.
        asset: String,
        alt: String,
        width_pt: f64,
        height_pt: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
        /// Text drawn inside the figure and kept in its asset.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        text: Vec<String>,
        items: Vec<String>,
        #[serde(default, skip_serializing_if = "Certainty::is_exact")]
        certainty: Certainty,
    },
    Action {
        id: String,
        label: String,
        style: TextStyle,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        background: Option<String>,
        behavior: ActionBehavior,
        items: Vec<String>,
        #[serde(default, skip_serializing_if = "Certainty::is_exact")]
        certainty: Certainty,
    },
    Panel {
        id: String,
        background: String,
        blocks: Vec<Block>,
        items: Vec<String>,
    },
}

impl Block {
    pub fn id(&self) -> &str {
        match self {
            Self::Heading { id, .. }
            | Self::Paragraph { id, .. }
            | Self::List { id, .. }
            | Self::Figure { id, .. }
            | Self::Action { id, .. }
            | Self::Panel { id, .. } => id,
        }
    }

    pub fn items(&self) -> &[String] {
        match self {
            Self::Heading { items, .. }
            | Self::Paragraph { items, .. }
            | Self::List { items, .. }
            | Self::Figure { items, .. }
            | Self::Action { items, .. }
            | Self::Panel { items, .. } => items,
        }
    }

    /// The block's visible text, its entries and inlines joined.
    pub fn plain_text(&self) -> String {
        let inlines = |inlines: &[Inline]| inlines.iter().map(Inline::text).collect::<String>();
        match self {
            Self::Heading { inlines: parts, .. } | Self::Paragraph { inlines: parts, .. } => {
                inlines(parts)
            }
            Self::List { entries, .. } => entries
                .iter()
                .map(|entry| inlines(entry))
                .collect::<Vec<_>>()
                .join("\n"),
            Self::Figure { alt, .. } => alt.clone(),
            Self::Action { label, .. } => label.clone(),
            Self::Panel { blocks, .. } => blocks
                .iter()
                .map(Block::plain_text)
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

/// What a button-like part does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ActionBehavior {
    /// Not known: shown as text and listed in [`WebPage::unimplemented`].
    Unimplemented,
    /// Opens `href`: a native link.
    Link {
        href: String,
        #[serde(default = "behavior_origin")]
        origin: LinkOrigin,
    },
    /// A native `<button type="button">` carrying `event` in
    /// `data-event`. The page has no script; the application that uses the
    /// page binds the event.
    Button { event: String },
    /// A native form that submits its fields to `action` without script.
    Form {
        action: String,
        #[serde(default = "default_method")]
        method: String,
        #[serde(default)]
        fields: Vec<FormField>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        submit_label: Option<String>,
    },
}

fn behavior_origin() -> LinkOrigin {
    LinkOrigin::Behavior
}

fn default_method() -> String {
    "post".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FormField {
    pub name: String,
    pub label: String,
    /// An HTML input type: text, email, tel, number, date, url or textarea.
    #[serde(default = "default_field_type", rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub required: bool,
}

fn default_field_type() -> String {
    "text".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unimplemented {
    /// The block shown in its place.
    pub id: String,
    pub label: String,
    pub items: Vec<String>,
    pub reason: String,
}

// --- behaviour specification -------------------------------------------------

/// What the appearance cannot say: where links and buttons go, what forms
/// send, and text alternatives. Given separately from the document, as
/// JSON; see `schemas/web-page-1.0.schema.json#/$defs/behavior`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BehaviorSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default)]
    pub actions: Vec<BehaviorAction>,
    #[serde(default)]
    pub alt: Vec<AltText>,
}

/// One behaviour, for the part whose text, source id (shape name), scene
/// item id or block id is `target`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BehaviorAction {
    pub target: String,
    #[serde(flatten)]
    pub behavior: ActionBehavior,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AltText {
    /// Source id, scene item id or block id of a figure.
    pub target: String,
    pub alt: String,
}

// --- project record ----------------------------------------------------------

/// `web.json`: the whole contract between the document, the structured page
/// and the generated project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WebProject {
    pub schema: String,
    pub generator: GeneratorInfo,
    pub source: SourceInfo,
    /// The viewport widths, in CSS pixels, the layout was checked at.
    pub viewports: Vec<u32>,
    pub manifest: SceneManifest,
    pub page: WebPage,
    pub behavior: BehaviorSpec,
    pub project: ProjectRecord,
    pub validation: Validation,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GeneratorInfo {
    pub name: String,
    pub version: String,
    /// The adapter that wrote the code: `html-css` for the built-in one.
    pub adapter: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceInfo {
    /// The file name, without its folder.
    pub file: String,
    pub format: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
    pub page: usize,
    pub page_count: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub entry: String,
    /// Every file of the project, `web.json` aside.
    pub files: Vec<String>,
    pub assets: Vec<AssetRecord>,
    pub fonts: Vec<FontRecord>,
    /// For each block, the page elements it came from.
    pub sources: Vec<SourceReference>,
    /// The kinds of component the page uses: heading, paragraph, list,
    /// figure, link, action-link, button, form, panel, placeholder.
    pub components: Vec<String>,
    /// What the document and behaviour specification leave open.
    pub unresolved: Vec<Unresolved>,
    pub layouts: Vec<ViewportLayout>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssetRecord {
    pub id: String,
    pub path: String,
    /// svg or raster.
    pub kind: String,
    pub media_type: String,
    pub width_pt: f64,
    pub height_pt: f64,
    /// The area of the page the asset shows.
    pub region: Rect,
    pub page: usize,
    pub items: Vec<String>,
    /// What of the source drawing the asset carries over.
    pub keeps: AssetKeeps,
    /// Definitions the asset needs and carries: clip paths, masks, patterns.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    /// Definitions the drawing refers to that the source does not have.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    pub bytes: usize,
    pub sha256: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetKeeps {
    pub transform: bool,
    pub clip: bool,
    pub mask: bool,
    pub pattern: bool,
    pub gradient: bool,
    pub text: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FontRecord {
    pub family: String,
    pub css_stack: String,
    pub roles: Vec<String>,
    /// Font files are never copied: the page names the family and falls
    /// back to the generic family.
    pub packaged: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceReference {
    pub element: String,
    pub page: usize,
    pub items: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unresolved {
    /// behavior, alt-text, link, asset or font.
    pub kind: String,
    pub target: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewportLayout {
    pub width: u32,
    pub content_width: f64,
    pub rows: Vec<RowLayout>,
    /// Estimated boxes of the main elements, in CSS pixels.
    pub boxes: Vec<LayoutBox>,
    pub page_height: f64,
    pub horizontal_overflow: bool,
    /// Pairs of main elements whose boxes overlap.
    pub overlaps: Vec<[String; 2]>,
    /// Block ids in the order they are read and tabbed through.
    pub reading_order: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RowLayout {
    pub id: String,
    pub columns: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutBox {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What a check of generated code against the page found.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Validation {
    pub passed: bool,
    /// Share of the page's text blocks found in the HTML, from 0 to 1.
    pub text_coverage: f64,
    /// Share of the page's links found with their targets, from 0 to 1.
    pub link_coverage: f64,
    /// Share of the figures whose asset the HTML shows, from 0 to 1.
    pub figure_coverage: f64,
    pub issues: Vec<ValidationIssue>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ValidationIssue {
    pub code: String,
    pub message: String,
}
