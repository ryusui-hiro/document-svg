//! Spatial conditioning inputs for image generation, made from an SVG layout.
//!
//! [`export`] draws chosen elements of an SVG (by id, or the whole page) into
//! the pictures image generation models take as spatial conditions: an
//! outline (edge) image, a binary mask and an ID mask with one value per
//! selected element or rectangle. It also draws the elements that must
//! survive generation unchanged, such as a product name, a price or a logo,
//! as a foreground layer. A [`Manifest`] records the picture size, the
//! source `viewBox`, the crop, the padding, the matrix from page units to
//! pixels and the table from ids to mask values, so every picture lines up
//! with the page and with each other.
//!
//! [`composite`] puts the protected foreground back on top of a generated
//! picture of any size, drawn again from the SVG at that picture's
//! resolution, with letterboxing or cropping chosen explicitly when the
//! proportions differ. [`provider`] is the contract a model adapter
//! implements to make several style candidates from one layout.
//!
//! Everything here is deterministic and local: no model is called, nothing
//! is fetched. The pictures are conditions, not promises: how closely a
//! generated image follows them depends on the model, its weights and its
//! settings, and is not checked here. Mask values are indices into the
//! manifest's region table, not semantic class labels; a model's own class
//! palette is the adapter's business. Depth, pose and surface normals are
//! not derived from the drawing.

mod composite;
pub mod provider;
mod select;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use image::{GrayImage, Luma, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use crate::check::PageRect;
pub use composite::{Composite, CompositeOptions, CompositeReport, composite};

use crate::reverse::{ParsedPage, draw_parsed_page, parse_page_for_drawing};
use crate::{Error, Result};
use select::Layout;

/// What the manifest's `format` field holds.
pub const MANIFEST_FORMAT: &str = "document-svg/condition";
/// The manifest version this crate writes; `schemas/condition-1.0.schema.json`
/// describes it. A manifest with another major version is refused.
pub const MANIFEST_VERSION: &str = "1.0";
/// The manifest's file name in an exported folder.
pub const MANIFEST_FILE: &str = "manifest.json";
/// Largest side of an exported picture, in pixels.
pub const MAX_SIDE: u32 = 8_192;
/// Most pixels in an exported picture.
pub const MAX_PIXELS: u64 = 33_554_432;
/// Most regions one ID mask holds: its values are 1 to 255, 0 is background.
pub const MAX_REGIONS: usize = 255;

/// How a frame of one shape is placed on a picture of another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    /// Scale uniformly until the whole frame fits and centre it; the rest of
    /// the picture is left as it is (letterbox).
    #[default]
    Contain,
    /// Scale uniformly until the frame covers the picture and centre it; the
    /// parts of the frame beyond the picture are cut off (crop).
    Cover,
    /// Scale across and down separately, so the frame fills the picture
    /// exactly and its contents are distorted.
    Stretch,
}

impl Fit {
    pub const NAMES: [&'static str; 3] = ["contain", "cover", "stretch"];

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "contain" => Some(Self::Contain),
            "cover" => Some(Self::Cover),
            "stretch" => Some(Self::Stretch),
            _ => None,
        }
    }

    /// The matrix that puts a `from` rectangle (x, y, width, height) on a
    /// picture of `width` by `height` pixels.
    pub(crate) fn place(self, from: [f64; 4], width: f64, height: f64) -> [f64; 6] {
        let [x, y, w, h] = from;
        let (sx, sy) = (width / w, height / h);
        let (sx, sy) = match self {
            Fit::Stretch => (sx, sy),
            Fit::Contain => (sx.min(sy), sx.min(sy)),
            Fit::Cover => (sx.max(sy), sx.max(sy)),
        };
        let e = (width - w * sx) / 2.0 - x * sx;
        let f = (height - h * sy) / 2.0 - y * sy;
        [sx, 0.0, 0.0, sy, e, f]
    }
}

/// A named rectangle on the page, in the root's user units, drawn into the
/// masks as a region of its own whatever is painted there: room kept free
/// for a price, say.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RectRegion {
    pub name: String,
    pub rect: PageRect,
}

impl std::str::FromStr for RectRegion {
    type Err = String;

    /// `name=x,y,width,height`, such as `price-space=600,420,160,80`.
    fn from_str(text: &str) -> std::result::Result<Self, String> {
        let (name, rect) = text
            .split_once('=')
            .ok_or_else(|| format!("{text:?} is not name=x,y,width,height"))?;
        let name = name.trim();
        if name.is_empty() {
            return Err(format!("{text:?} has no name before ="));
        }
        Ok(Self {
            name: name.to_string(),
            rect: rect.parse()?,
        })
    }
}

/// What [`export`] draws and at what size.
#[derive(Clone, Debug, PartialEq)]
pub struct ConditionOptions {
    /// Ids of the elements (shapes, text, pictures, groups, `<use>`) that
    /// become regions. With no ids and no rectangles the whole page is one
    /// region.
    pub select: Vec<String>,
    /// Rectangles that become regions of their own.
    pub regions: Vec<RectRegion>,
    /// Ids of the elements drawn into the protected foreground layer.
    pub protect: Vec<String>,
    /// Picture size in pixels.
    pub width: u32,
    pub height: u32,
    /// How the page (or the crop) is placed when its proportions differ
    /// from the picture's.
    pub fit: Fit,
    /// The part of the page to draw, in user units. Default: the page.
    pub crop: Option<PageRect>,
    /// User units added around the page or the crop on every side.
    pub padding: f64,
    /// Opacity, from 1 to 255, from which a pixel counts as covered by an
    /// element. 128 by default: half covered.
    pub threshold: u8,
}

impl Default for ConditionOptions {
    fn default() -> Self {
        Self {
            select: Vec::new(),
            regions: Vec::new(),
            protect: Vec::new(),
            width: 1024,
            height: 1024,
            fit: Fit::Contain,
            crop: None,
            padding: 0.0,
            threshold: 128,
        }
    }
}

/// How pixels of a picture may be resampled without changing what they mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Interpolation {
    /// Each pixel takes the value of the nearest source pixel; the only
    /// resampling that keeps a mask binary and an ID mask's values.
    Nearest,
    /// Neighbouring values are blended: fine for photographs, wrong for
    /// masks, whose edges would gain values that mean nothing.
    Bilinear,
}

/// One condition picture in the manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImageInfo {
    pub file: String,
    pub channels: u8,
    pub bit_depth: u8,
    /// How the picture may be resized.
    pub interpolation: Interpolation,
    /// The value of a pixel that is not part of anything.
    pub background: u8,
    /// The value of a pixel that is (an edge, or inside the mask). Absent
    /// for the ID mask, whose values are in the region table.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub on: Option<u8>,
    /// For the masks: the opacity from which a pixel counts as covered.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub alpha_threshold: Option<u8>,
}

/// The condition pictures of one export.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConditionFiles {
    pub outline: ImageInfo,
    pub mask: ImageInfo,
    pub id_mask: ImageInfo,
}

/// What a region of the ID mask stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RegionKind {
    /// An element selected by id, where it is painted.
    Element,
    /// A rectangle given by name, whatever is painted there.
    Rect,
    /// The whole page, where anything is painted.
    Page,
}

/// One row of the table from ids to ID mask values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegionEntry {
    /// The pixel value in the ID mask, from 1.
    pub value: u8,
    /// The element id or the rectangle's name; absent for the whole page.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub id: Option<String>,
    pub kind: RegionKind,
    /// For a rectangle: where it is on the page.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub rect: Option<PageRect>,
    /// Pixels it covers on its own.
    pub pixels: u64,
    /// Pixels that hold its value in the ID mask, once later regions are
    /// painted over it.
    pub visible_pixels: u64,
    /// The box around the pixels it covers: left, top, width, height.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub bbox_pixels: Option<[u32; 4]>,
}

/// A text the protected foreground writes, so a caller can check that the
/// characters it needs are the ones on the page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProtectedText {
    /// The id of the `<text>`, if it has one.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub id: Option<String>,
    pub text: String,
}

/// A protected element and where it lands on the condition pictures.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProtectedElement {
    pub id: String,
    /// The box around its drawn pixels: left, top, width, height. Absent
    /// when it drew nothing inside the frame.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub bbox_pixels: Option<[u32; 4]>,
}

/// Text drawn without the font it asks for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnresolvedFont {
    /// The id of the `<text>`, if it has one.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub element: Option<String>,
    /// The families it names, none of which is installed.
    pub families: Vec<String>,
    /// Whether a fallback font drew it at all.
    pub drawn: bool,
}

/// A picture that was not drawn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnresolvedImage {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub href: Option<String>,
    pub reason: String,
}

/// The protected foreground layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ForegroundInfo {
    pub file: String,
    /// RGBA with straight (not premultiplied) alpha.
    pub channels: u8,
    pub bit_depth: u8,
    pub elements: Vec<ProtectedElement>,
    pub texts: Vec<ProtectedText>,
    pub unresolved_fonts: Vec<UnresolvedFont>,
    pub unresolved_images: Vec<UnresolvedImage>,
}

/// The SVG the conditions were made from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceInfo {
    /// The path given to the exporter, if any.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub path: Option<String>,
    /// SHA-256 of the SVG's bytes, so a composite cannot use another file.
    pub sha256: String,
    /// The root's `viewBox` as written: x, y, width, height.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub view_box: Option<[f64; 4]>,
    /// The whole page in user units, as the renderer shows it.
    pub page: PageRect,
}

/// The pictures' frame and how the page is placed in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameInfo {
    pub width: u32,
    pub height: u32,
    pub fit: Fit,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub crop: Option<PageRect>,
    pub padding: f64,
    /// The part of the page drawn: the crop or the page, with the padding.
    pub region: PageRect,
    /// Where that part lands in the pictures: left, top, width, height,
    /// in whole pixels. Pixels outside it are background in every picture.
    pub content_pixels: [u32; 4],
}

/// The tool that wrote a manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Generator {
    pub name: String,
    pub version: String,
}

/// Everything needed to line the pictures up with the page and each other.
/// `schemas/condition-1.0.schema.json` describes it as JSON.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub version: String,
    pub generator: Generator,
    pub source: SourceInfo,
    pub frame: FrameInfo,
    /// [a, b, c, d, e, f]: user point (x, y) lands on pixel
    /// (a·x + c·y + e, b·x + d·y + f), as an SVG `matrix()` reads.
    pub page_to_pixel: [f64; 6],
    /// The inverse of `page_to_pixel`.
    pub pixel_to_page: [f64; 6],
    pub conditions: ConditionFiles,
    /// The ID mask's values, in value order. Rectangles are painted first,
    /// then elements in the order the page paints them; where regions
    /// overlap, the later one's value is kept.
    pub regions: Vec<RegionEntry>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub foreground: Option<ForegroundInfo>,
    pub warnings: Vec<String>,
    pub notes: Vec<String>,
}

impl Manifest {
    /// Read a manifest and refuse one of another format or major version.
    pub fn from_json(text: &str) -> Result<Self> {
        let value: serde_json::Value = serde_json::from_str(text)?;
        if value["format"] != MANIFEST_FORMAT {
            return Err(Error::InvalidInput(format!(
                "not a condition manifest: format is {}, not {MANIFEST_FORMAT:?}",
                value["format"]
            )));
        }
        let version = value["version"].as_str().unwrap_or("");
        if version.split('.').next() != MANIFEST_VERSION.split('.').next() {
            return Err(Error::Unsupported(format!(
                "condition manifest version {version:?}; this docsvg reads {MANIFEST_VERSION}"
            )));
        }
        Ok(serde_json::from_value(value)?)
    }
}

/// The pictures [`export`] made, and their manifest.
#[derive(Clone, Debug)]
pub struct ConditionSet {
    pub manifest: Manifest,
    /// 0 background, 255 edge.
    pub outline: GrayImage,
    /// 0 outside, 255 inside every region.
    pub mask: GrayImage,
    /// 0 background, otherwise the region's value.
    pub id_mask: GrayImage,
    /// The protected elements alone, straight alpha; absent when nothing
    /// was protected.
    pub foreground: Option<RgbaImage>,
}

impl ConditionSet {
    /// Write the pictures and `manifest.json` into `directory`, creating it.
    /// Returns the files written.
    pub fn write(&self, directory: &Path) -> Result<Vec<PathBuf>> {
        std::fs::create_dir_all(directory)?;
        let conditions = &self.manifest.conditions;
        let mut written = Vec::new();
        for (info, picture) in [
            (&conditions.outline, &self.outline),
            (&conditions.mask, &self.mask),
            (&conditions.id_mask, &self.id_mask),
        ] {
            let path = directory.join(&info.file);
            std::fs::write(&path, encode_png(picture)?)?;
            written.push(path);
        }
        if let (Some(info), Some(picture)) = (&self.manifest.foreground, &self.foreground) {
            let path = directory.join(&info.file);
            std::fs::write(&path, encode_png(picture)?)?;
            written.push(path);
        }
        let path = directory.join(MANIFEST_FILE);
        let mut json = serde_json::to_string_pretty(&self.manifest)?;
        json.push('\n');
        std::fs::write(&path, json)?;
        written.push(path);
        Ok(written)
    }
}

/// Encode a picture as PNG.
pub fn encode_png<P, C>(picture: &image::ImageBuffer<P, C>) -> Result<Vec<u8>>
where
    P: image::PixelWithColorType,
    [P::Subpixel]: image::EncodableLayout,
    C: std::ops::Deref<Target = [P::Subpixel]>,
{
    let mut bytes = Vec::new();
    picture
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .map_err(|problem| Error::InvalidInput(format!("PNG encoding failed: {problem}")))?;
    Ok(bytes)
}

const NOTES: [&str; 4] = [
    "ID mask values are indices into regions, not semantic class labels; convert them to a model's own classes or palette in its adapter.",
    "These are conditions for a model, not a guarantee: how closely a generated image follows the layout depends on the model, its weights and settings, and is not checked.",
    "Masks are binary and must be resized nearest-neighbour; blending their edges creates values that mean nothing.",
    "No depth, pose or surface normals are derived from the drawing.",
];

/// A drawn page ready to be drawn again at any size.
pub(crate) struct Source<'a> {
    pub layout: Layout<'a>,
    pub sha256: String,
    pub view_box: Option<[f64; 4]>,
    /// The whole page in user units.
    pub page_rect: PageRect,
}

impl<'a> Source<'a> {
    pub(crate) fn open(svg: &'a [u8]) -> Result<Self> {
        let text = std::str::from_utf8(svg)
            .map_err(|_| Error::InvalidInput("the SVG is not UTF-8 text".into()))?;
        let layout = Layout::parse(text)?;
        // The whole page, without pictures from other files, which are
        // reported rather than refused.
        let page = parse_page_for_drawing(layout.reduce(&[0]).as_bytes())?;
        let size = page.tree.size();
        let ((sx, sy), (ox, oy)) = (page.scale, page.offset);
        let page_rect = PageRect {
            x: -ox / sx,
            y: -oy / sy,
            width: f64::from(size.width()) / sx,
            height: f64::from(size.height()) / sy,
        };
        Ok(Self {
            layout,
            sha256: sha256_hex(svg),
            view_box: root_view_box(text),
            page_rect,
        })
    }

    /// Draw the elements at `selected` alone into a picture of `width` by
    /// `height`, premultiplied, with the parsed tree for reports.
    pub(crate) fn draw(
        &self,
        selected: &[usize],
        width: u32,
        height: u32,
        page_to_pixel: [f64; 6],
    ) -> Result<(resvg::tiny_skia::Pixmap, ParsedPage)> {
        let page = parse_page_for_drawing(self.layout.reduce(selected).as_bytes())?;
        let pixmap = draw_parsed_page(&page, width, height, page_to_pixel)?;
        Ok((pixmap, page))
    }

    pub(crate) fn locate_all(&self, ids: &[String], what: &str) -> Result<Vec<usize>> {
        let mut found = Vec::new();
        let mut problems = Vec::new();
        for id in ids {
            match self.layout.locate(id) {
                Ok(index) => found.push(index),
                Err(problem) => problems.push(problem),
            }
        }
        if !problems.is_empty() {
            return Err(Error::InvalidInput(format!(
                "cannot {what}: {}",
                problems.join("; ")
            )));
        }
        Ok(found)
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn root_view_box(svg: &str) -> Option<[f64; 4]> {
    let mut reader = quick_xml::Reader::from_str(svg);
    loop {
        match reader.read_event() {
            Ok(
                quick_xml::events::Event::Start(element) | quick_xml::events::Event::Empty(element),
            ) => {
                let value = crate::ooxml::attribute(&element, b"viewBox")?;
                let view_box = value.parse::<svgtypes::ViewBox>().ok()?;
                return (view_box.w > 0.0 && view_box.h > 0.0)
                    .then_some([view_box.x, view_box.y, view_box.w, view_box.h]);
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

/// The inverse of an affine matrix [a, b, c, d, e, f].
pub(crate) fn invert(m: [f64; 6]) -> Option<[f64; 6]> {
    let [a, b, c, d, e, f] = m;
    let det = a * d - b * c;
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    // Adding 0.0 turns -0.0 into 0.0, so the manifest never shows "-0.0".
    Some(
        [
            d / det,
            -b / det,
            -c / det,
            a / det,
            (c * f - d * e) / det,
            (b * e - a * f) / det,
        ]
        .map(|value| value + 0.0),
    )
}

/// `outer` after `inner`: a point goes through `inner` first.
pub(crate) fn concat(outer: [f64; 6], inner: [f64; 6]) -> [f64; 6] {
    let [a1, b1, c1, d1, e1, f1] = outer;
    let [a2, b2, c2, d2, e2, f2] = inner;
    [
        a1 * a2 + c1 * b2,
        b1 * a2 + d1 * b2,
        a1 * c2 + c1 * d2,
        b1 * c2 + d1 * d2,
        a1 * e2 + c1 * f2 + e1,
        b1 * e2 + d1 * f2 + f1,
    ]
}

/// The pixels whose centres lie in an axis-aligned rectangle mapped by a
/// scale-and-offset matrix: left, top, right, bottom, clamped to the picture.
pub(crate) fn pixel_span(rect: [f64; 4], matrix: [f64; 6], width: u32, height: u32) -> [u32; 4] {
    let [x, y, w, h] = rect;
    let (x0, x1) = (matrix[0] * x + matrix[4], matrix[0] * (x + w) + matrix[4]);
    let (y0, y1) = (matrix[3] * y + matrix[5], matrix[3] * (y + h) + matrix[5]);
    let (left, right) = (x0.min(x1), x0.max(x1));
    let (top, bottom) = (y0.min(y1), y0.max(y1));
    // Pixel i is inside when its centre i + 0.5 is in [left, right).
    let first = |edge: f64, limit: u32| (edge - 0.5).ceil().clamp(0.0, f64::from(limit)) as u32;
    [
        first(left, width),
        first(top, height),
        first(right, width),
        first(bottom, height),
    ]
}

fn check_size(width: u32, height: u32) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(Error::InvalidInput(
            "the picture size must be at least 1 x 1 pixels".into(),
        ));
    }
    if width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(Error::LimitExceeded(format!(
            "{width} x {height} pixels is larger than {MAX_SIDE} a side or {MAX_PIXELS} pixels"
        )));
    }
    Ok(())
}

/// Clear every pixel outside `span` (left, top, right, bottom).
fn clear_outside(pixmap: &mut resvg::tiny_skia::Pixmap, span: [u32; 4]) {
    let width = pixmap.width();
    let [left, top, right, bottom] = span;
    for (index, pixel) in pixmap.data_mut().chunks_exact_mut(4).enumerate() {
        let (x, y) = (index as u32 % width, index as u32 / width);
        if x < left || x >= right || y < top || y >= bottom {
            pixel.copy_from_slice(&[0, 0, 0, 0]);
        }
    }
}

fn bbox_of(width: u32, covered: impl Iterator<Item = (usize, bool)>) -> Option<[u32; 4]> {
    let mut bounds: Option<[u32; 4]> = None;
    for (index, inside) in covered {
        if !inside {
            continue;
        }
        let (x, y) = (index as u32 % width, index as u32 / width);
        bounds = Some(match bounds {
            None => [x, y, x + 1, y + 1],
            Some([l, t, r, b]) => [l.min(x), t.min(y), r.max(x + 1), b.max(y + 1)],
        });
    }
    bounds.map(|[l, t, r, b]| [l, t, r - l, b - t])
}

/// Straight-alpha RGBA from a premultiplied picture.
pub(crate) fn unpremultiply(pixmap: &resvg::tiny_skia::Pixmap) -> RgbaImage {
    let mut picture = RgbaImage::new(pixmap.width(), pixmap.height());
    for (out, pixel) in picture.pixels_mut().zip(pixmap.data().chunks_exact(4)) {
        let a = u32::from(pixel[3]);
        *out = if a == 0 {
            Rgba([0, 0, 0, 0])
        } else {
            let channel = |c: u8| ((u32::from(c) * 255 + a / 2) / a).min(255) as u8;
            Rgba([
                channel(pixel[0]),
                channel(pixel[1]),
                channel(pixel[2]),
                pixel[3],
            ])
        };
    }
    picture
}

/// Text in `page` drawn without any of the fonts it names.
pub(crate) fn unresolved_fonts(page: &ParsedPage) -> Vec<UnresolvedFont> {
    use resvg::usvg::fontdb::{Family, Query};
    use resvg::usvg::{FontFamily, Node};
    let database = page.tree.fontdb();
    let installed = |family: &FontFamily| {
        let family = match family {
            FontFamily::Serif => Family::Serif,
            FontFamily::SansSerif => Family::SansSerif,
            FontFamily::Cursive => Family::Cursive,
            FontFamily::Fantasy => Family::Fantasy,
            FontFamily::Monospace => Family::Monospace,
            FontFamily::Named(name) => Family::Name(name),
        };
        database
            .query(&Query {
                families: &[family],
                ..Query::default()
            })
            .is_some()
    };
    fn walk(
        group: &resvg::usvg::Group,
        found: &mut Vec<UnresolvedFont>,
        installed: &dyn Fn(&FontFamily) -> bool,
    ) {
        for node in group.children() {
            match node {
                Node::Group(group) => walk(group, found, installed),
                Node::Text(text) => {
                    let mut missing = Vec::new();
                    for chunk in text.chunks() {
                        for span in chunk.spans() {
                            let families = span.font().families();
                            if !families.iter().any(installed) {
                                for family in families {
                                    let name = match family {
                                        FontFamily::Named(name) => name.clone(),
                                        generic => generic.to_string(),
                                    };
                                    if !missing.contains(&name) {
                                        missing.push(name);
                                    }
                                }
                            }
                        }
                    }
                    if !missing.is_empty() || text.flattened().children().is_empty() {
                        found.push(UnresolvedFont {
                            element: Some(text.id().to_string()).filter(|id| !id.is_empty()),
                            families: missing,
                            drawn: !text.flattened().children().is_empty(),
                        });
                    }
                }
                Node::Path(_) | Node::Image(_) => {}
            }
        }
    }
    let mut found = Vec::new();
    walk(page.tree.root(), &mut found, &installed);
    found
}

/// Pictures inside `selected` that were not drawn.
fn unresolved_images(
    source: &Source<'_>,
    selected: &[usize],
    page: &ParsedPage,
) -> Vec<UnresolvedImage> {
    let mut found: Vec<UnresolvedImage> = source
        .layout
        .external_images_in(selected)
        .into_iter()
        .map(|image| UnresolvedImage {
            id: image.id.clone(),
            href: Some(image.href.clone()),
            reason: "it points outside the SVG; docsvg does not read other files or the network"
                .into(),
        })
        .collect();
    fn count(group: &resvg::usvg::Group) -> usize {
        group
            .children()
            .iter()
            .map(|node| match node {
                resvg::usvg::Node::Group(group) => count(group),
                resvg::usvg::Node::Image(_) => 1,
                _ => 0,
            })
            .sum()
    }
    let embedded = source.layout.embedded_images_in(selected);
    let drawn = count(page.tree.root());
    if drawn < embedded.len() {
        let mut named = 0;
        for id in embedded.iter().flatten() {
            if page.tree.node_by_id(id).is_none() {
                named += 1;
                found.push(UnresolvedImage {
                    id: Some(id.to_string()),
                    href: None,
                    reason: "its embedded picture could not be decoded".into(),
                });
            }
        }
        let unnamed = embedded.len() - drawn;
        if unnamed > named {
            found.push(UnresolvedImage {
                id: None,
                href: None,
                reason: format!(
                    "{} embedded picture(s) without an id could not be decoded",
                    unnamed - named
                ),
            });
        }
    }
    found
}

/// Draw the condition pictures for `svg` (a still SVG page) as `options`
/// say. `source_path` is recorded in the manifest when given.
pub fn export(
    svg: &[u8],
    options: &ConditionOptions,
    source_path: Option<&str>,
) -> Result<ConditionSet> {
    let (width, height) = (options.width, options.height);
    check_size(width, height)?;
    if options.threshold == 0 {
        return Err(Error::InvalidInput(
            "the coverage threshold must be from 1 to 255".into(),
        ));
    }
    if !options.padding.is_finite() || options.padding < 0.0 {
        return Err(Error::InvalidInput(
            "padding must be a finite number of user units from 0".into(),
        ));
    }
    if let Some(crop) = &options.crop {
        PageRect::new(crop.x, crop.y, crop.width, crop.height)
            .map_err(|problem| Error::InvalidInput(format!("crop: {problem}")))?;
    }
    for region in &options.regions {
        PageRect::new(
            region.rect.x,
            region.rect.y,
            region.rect.width,
            region.rect.height,
        )
        .map_err(|problem| Error::InvalidInput(format!("region {}: {problem}", region.name)))?;
    }
    let source = Source::open(svg)?;
    let mut selected = source.locate_all(&options.select, "select")?;
    let protected = source.locate_all(&options.protect, "protect")?;
    let mut names = HashSet::new();
    for name in options
        .select
        .iter()
        .chain(options.regions.iter().map(|region| &region.name))
    {
        if !names.insert(name.as_str()) {
            return Err(Error::InvalidInput(format!(
                "{name:?} is named twice; every region needs its own id or name"
            )));
        }
    }
    let whole_page = selected.is_empty() && options.regions.is_empty();
    if whole_page {
        selected.push(0);
    }
    let count = selected.len() + options.regions.len();
    if count > MAX_REGIONS {
        return Err(Error::LimitExceeded(format!(
            "{count} regions; an 8-bit ID mask holds at most {MAX_REGIONS}"
        )));
    }

    let page = source.page_rect;
    let base = options.crop.unwrap_or(page);
    let pad = options.padding;
    let region = PageRect {
        x: base.x - pad,
        y: base.y - pad,
        width: base.width + 2.0 * pad,
        height: base.height + 2.0 * pad,
    };
    let rect = |r: &PageRect| [r.x, r.y, r.width, r.height];
    let page_to_pixel = options
        .fit
        .place(rect(&region), f64::from(width), f64::from(height));
    let pixel_to_page = invert(page_to_pixel)
        .ok_or_else(|| Error::InvalidInput("the page cannot be placed in the frame".into()))?;
    let content = pixel_span(rect(&region), page_to_pixel, width, height);
    let pixels = width as usize * height as usize;
    let threshold = options.threshold;
    let mut warnings = Vec::new();

    // Values follow the order given: selected ids, then rectangles.
    let mut entries: Vec<RegionEntry> = Vec::new();
    let mut coverage: Vec<Vec<bool>> = Vec::new();
    let element_ids: Vec<Option<String>> = if whole_page {
        vec![None]
    } else {
        options.select.iter().cloned().map(Some).collect()
    };
    for (position, index) in selected.iter().enumerate() {
        let (mut pixmap, _) = source.draw(&[*index], width, height, page_to_pixel)?;
        clear_outside(&mut pixmap, content);
        let covered: Vec<bool> = pixmap
            .data()
            .chunks_exact(4)
            .map(|pixel| pixel[3] >= threshold)
            .collect();
        entries.push(RegionEntry {
            value: (entries.len() + 1) as u8,
            id: element_ids[position].clone(),
            kind: if whole_page {
                RegionKind::Page
            } else {
                RegionKind::Element
            },
            rect: None,
            pixels: covered.iter().filter(|inside| **inside).count() as u64,
            visible_pixels: 0,
            bbox_pixels: bbox_of(width, covered.iter().copied().enumerate()),
        });
        coverage.push(covered);
    }
    for named in &options.regions {
        let [left, top, right, bottom] =
            pixel_span(rect(&named.rect), page_to_pixel, width, height);
        let [cl, ct, cr, cb] = content;
        let (left, top, right, bottom) = (left.max(cl), top.max(ct), right.min(cr), bottom.min(cb));
        let covered: Vec<bool> = (0..pixels)
            .map(|index| {
                let (x, y) = (index as u32 % width, index as u32 / width);
                x >= left && x < right && y >= top && y < bottom
            })
            .collect();
        entries.push(RegionEntry {
            value: (entries.len() + 1) as u8,
            id: Some(named.name.clone()),
            kind: RegionKind::Rect,
            rect: Some(named.rect),
            pixels: covered.iter().filter(|inside| **inside).count() as u64,
            visible_pixels: 0,
            bbox_pixels: bbox_of(width, covered.iter().copied().enumerate()),
        });
        coverage.push(covered);
    }

    // Paint order: rectangles, then elements as the page paints them.
    let mut order: Vec<usize> = (selected.len()..entries.len()).collect();
    let mut by_paint: Vec<usize> = (0..selected.len()).collect();
    by_paint.sort_by_key(|position| selected[*position]);
    order.extend(by_paint);
    let mut id_mask = GrayImage::new(width, height);
    for position in &order {
        let value = entries[*position].value;
        for (pixel, inside) in id_mask.iter_mut().zip(&coverage[*position]) {
            if *inside {
                *pixel = value;
            }
        }
    }
    for entry in &mut entries {
        entry.visible_pixels = id_mask
            .iter()
            .filter(|value| **value == entry.value)
            .count() as u64;
        let name = entry
            .id
            .as_deref()
            .map_or("the page".to_string(), |id| format!("{id:?}"));
        if entry.pixels == 0 {
            warnings.push(format!(
                "{name} covers no pixel of the frame: it is transparent, empty, too thin at this size or outside the frame"
            ));
        } else if entry.visible_pixels == 0 {
            warnings.push(format!(
                "{name} is entirely covered by regions painted after it, so its value never appears in the ID mask"
            ));
        }
    }
    let mask = GrayImage::from_fn(width, height, |x, y| {
        Luma([if id_mask.get_pixel(x, y)[0] != 0 {
            255
        } else {
            0
        }])
    });

    // The outline: region boundaries and colour edges of the selection.
    let element_indices: Vec<usize> = selected.clone();
    let (mut union, _) = source.draw(&element_indices, width, height, page_to_pixel)?;
    clear_outside(&mut union, content);
    let outline = outline(&union, &id_mask);

    let mut foreground = None;
    let mut foreground_info = None;
    if !protected.is_empty() {
        let (mut pixmap, drawn) = source.draw(&protected, width, height, page_to_pixel)?;
        clear_outside(&mut pixmap, content);
        let mut elements = Vec::new();
        for (id, index) in options.protect.iter().zip(&protected) {
            let (mut alone, _) = source.draw(&[*index], width, height, page_to_pixel)?;
            clear_outside(&mut alone, content);
            let bbox = bbox_of(
                width,
                alone
                    .data()
                    .chunks_exact(4)
                    .map(|pixel| pixel[3] > 0)
                    .enumerate(),
            );
            if bbox.is_none() {
                warnings.push(format!(
                    "protected {id:?} draws nothing inside the frame, so the composite cannot restore it"
                ));
            }
            elements.push(ProtectedElement {
                id: id.clone(),
                bbox_pixels: bbox,
            });
        }
        let fonts = unresolved_fonts(&drawn);
        let images = unresolved_images(&source, &protected, &drawn);
        for font in &fonts {
            warnings.push(format!(
                "protected text {} {}",
                font.element
                    .as_deref()
                    .map_or("without an id".into(), |id| format!("{id:?}")),
                if font.drawn {
                    format!(
                        "asks for {} and is drawn with a fallback font",
                        font.families.join(", ")
                    )
                } else {
                    "drew nothing: no installed font has its characters".into()
                }
            ));
        }
        for image in &images {
            warnings.push(format!(
                "protected picture {} was not drawn: {}",
                image
                    .id
                    .as_deref()
                    .map_or("without an id".into(), |id| format!("{id:?}")),
                image.reason
            ));
        }
        foreground = Some(unpremultiply(&pixmap));
        foreground_info = Some(ForegroundInfo {
            file: "foreground.png".into(),
            channels: 4,
            bit_depth: 8,
            elements,
            texts: source
                .layout
                .texts_in(&protected)
                .into_iter()
                .map(|(id, text)| ProtectedText { id, text })
                .collect(),
            unresolved_fonts: fonts,
            unresolved_images: images,
        });
    }
    // Pictures in the selection that were not drawn shape the masks too.
    for image in source.layout.external_images_in(&selected) {
        warnings.push(format!(
            "picture {} in the selection was not drawn: it points outside the SVG ({})",
            image
                .id
                .as_deref()
                .map_or("without an id".into(), |id| format!("{id:?}")),
            image.href
        ));
    }

    let [cl, ct, cr, cb] = content;
    let manifest = Manifest {
        format: MANIFEST_FORMAT.into(),
        version: MANIFEST_VERSION.into(),
        generator: Generator {
            name: "document-svg".into(),
            version: env!("CARGO_PKG_VERSION").into(),
        },
        source: SourceInfo {
            path: source_path.map(str::to_string),
            sha256: source.sha256.clone(),
            view_box: source.view_box,
            page,
        },
        frame: FrameInfo {
            width,
            height,
            fit: options.fit,
            crop: options.crop,
            padding: options.padding,
            region,
            content_pixels: [cl, ct, cr.saturating_sub(cl), cb.saturating_sub(ct)],
        },
        page_to_pixel,
        pixel_to_page,
        conditions: ConditionFiles {
            outline: ImageInfo {
                file: "outline.png".into(),
                channels: 1,
                bit_depth: 8,
                interpolation: Interpolation::Nearest,
                background: 0,
                on: Some(255),
                alpha_threshold: None,
            },
            mask: ImageInfo {
                file: "mask.png".into(),
                channels: 1,
                bit_depth: 8,
                interpolation: Interpolation::Nearest,
                background: 0,
                on: Some(255),
                alpha_threshold: Some(threshold),
            },
            id_mask: ImageInfo {
                file: "id-mask.png".into(),
                channels: 1,
                bit_depth: 8,
                interpolation: Interpolation::Nearest,
                background: 0,
                on: None,
                alpha_threshold: Some(threshold),
            },
        },
        regions: entries,
        foreground: foreground_info,
        warnings,
        notes: NOTES.iter().map(|note| note.to_string()).collect(),
    };
    Ok(ConditionSet {
        manifest,
        outline,
        mask,
        id_mask,
        foreground,
    })
}

/// Edges of the selection: where the ID mask changes region, and where the
/// drawn colour (over white) changes sharply.
fn outline(drawn: &resvg::tiny_skia::Pixmap, id_mask: &GrayImage) -> GrayImage {
    let (width, height) = (drawn.width(), drawn.height());
    let data = drawn.data();
    let luma = |x: u32, y: u32| -> i32 {
        let at = (y as usize * width as usize + x as usize) * 4;
        let spare = 255 - i32::from(data[at + 3]);
        let [r, g, b] = [0, 1, 2].map(|channel| i32::from(data[at + channel]) + spare);
        (299 * r + 587 * g + 114 * b) / 1000
    };
    GrayImage::from_fn(width, height, |x, y| {
        let here = id_mask.get_pixel(x, y)[0];
        let boundary = (x + 1 < width && id_mask.get_pixel(x + 1, y)[0] != here)
            || (y + 1 < height && id_mask.get_pixel(x, y + 1)[0] != here);
        let gradient = {
            let (left, right) = (x.saturating_sub(1), (x + 1).min(width - 1));
            let (up, down) = (y.saturating_sub(1), (y + 1).min(height - 1));
            (luma(right, y) - luma(left, y)).abs() + (luma(x, down) - luma(x, up)).abs()
        };
        Luma([if boundary || gradient >= 96 { 255 } else { 0 }])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_place_the_frame_as_named() {
        let contain = Fit::Contain.place([0.0, 0.0, 200.0, 100.0], 100.0, 100.0);
        assert_eq!(contain, [0.5, 0.0, 0.0, 0.5, 0.0, 25.0]);
        let cover = Fit::Cover.place([0.0, 0.0, 200.0, 100.0], 100.0, 100.0);
        assert_eq!(cover, [1.0, 0.0, 0.0, 1.0, -50.0, 0.0]);
        let stretch = Fit::Stretch.place([10.0, 20.0, 200.0, 100.0], 100.0, 100.0);
        assert_eq!(stretch, [0.5, 0.0, 0.0, 1.0, -5.0, -20.0]);
        let back = invert(contain).unwrap();
        assert_eq!(concat(back, contain), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn pixel_spans_take_pixels_whose_centres_are_inside() {
        let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        assert_eq!(
            pixel_span([0.0, 0.0, 10.0, 10.0], identity, 100, 100),
            [0, 0, 10, 10]
        );
        assert_eq!(
            pixel_span([0.4, 0.6, 1.0, 1.0], identity, 100, 100),
            [0, 1, 1, 2]
        );
        assert_eq!(
            pixel_span([-5.0, 95.0, 10.0, 10.0], identity, 100, 100),
            [0, 95, 5, 100]
        );
    }

    #[test]
    fn regions_are_read_as_name_and_rectangle() {
        let region: RectRegion = "price-space=600,420,160,80".parse().unwrap();
        assert_eq!(region.name, "price-space");
        assert_eq!(
            region.rect,
            PageRect::new(600.0, 420.0, 160.0, 80.0).unwrap()
        );
        assert!("=1,2,3,4".parse::<RectRegion>().is_err());
        assert!("a=1,2,0,4".parse::<RectRegion>().is_err());
    }
}
