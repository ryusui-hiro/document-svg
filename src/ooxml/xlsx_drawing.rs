//! The drawing layer of an XLSX worksheet or chart sheet.
//!
//! A drawing part (`xl/drawings/drawingN.xml`) is a list of anchors. Each
//! anchor ties one object, or one group of objects, to the cell grid:
//! two-cell anchors span from one cell corner to another, one-cell anchors
//! start at a cell and carry their own size, and absolute anchors are fixed
//! in points. This module reads those anchors into [`DrawingObject`]s whose
//! position is kept relative to the anchor, so the worksheet renderer can
//! place them on whatever grid geometry it computes. Pictures are resolved to
//! `data:` URIs here, metafiles converted to SVG on the way.

use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;

use base64::Engine;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::error::{Error, Result};
use crate::ir::{
    ClipPath, GradientStop, IDENTITY, ImageColorEffect, LineCap, LinearGradient, Matrix, Node,
    Page, Paint, RadialGradient, SourceMeta, Stroke, TextAnchor, TextRun,
};
use crate::ooxml::chart::{ChartData, parse_chart, render_chart};
use crate::ooxml::pptx::transformed_drawingml_color;
use crate::ooxml::{
    Relationships, ZipPackage, attribute, color_from_hex, decode_xml_reference, local_name,
    parse_f64, parse_i64, sniff_image_mime, text_advance_factor,
};

const EMU_PER_POINT: f64 = 12_700.0;
const MAX_METAFILE_BYTES: usize = 12 * 1024 * 1024;
pub(super) const DEFAULT_SHAPE_FONT: &str = "Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif";
/// Points of one shape's `custGeom` outline. A drawing part is already
/// bounded by its event limit; this keeps one shape's path string bounded too.
const MAX_CUSTOM_GEOMETRY_POINTS: usize = 100_000;
/// Dash and gap lengths of one `custDash`.
const MAX_DASH_STOPS: usize = 64;

/// A cell corner plus an offset in points, as `<xdr:from>` and `<xdr:to>` give it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct DrawingMarker {
    pub column: usize,
    pub row: usize,
    pub column_offset: f64,
    pub row_offset: f64,
}

/// Where an anchor puts its rectangle.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum AnchorPlacement {
    TwoCell {
        from: DrawingMarker,
        to: DrawingMarker,
    },
    OneCell {
        from: DrawingMarker,
        width: f64,
        height: f64,
    },
    Absolute {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
}

/// One anchor, shared by every object it holds.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct DrawingAnchor {
    pub placement: AnchorPlacement,
    /// The anchored object's own `<a:xfrm>` (or its group's), in points
    /// from the sheet origin: `[x, y, width, height]`. Excel keeps it in
    /// step with the anchor; it is used only when the anchor has no extent.
    pub frame: Option<[f64; 4]>,
}

impl DrawingAnchor {
    /// The first cell the anchor touches and the last one, for sizing the grid.
    pub fn cell_span(&self) -> ((usize, usize), (usize, usize)) {
        match &self.placement {
            AnchorPlacement::TwoCell { from, to } => (
                (from.row, from.column),
                (to.row.max(from.row), to.column.max(from.column)),
            ),
            AnchorPlacement::OneCell { from, .. } => {
                ((from.row, from.column), (from.row, from.column))
            }
            AnchorPlacement::Absolute { .. } => ((0, 0), (0, 0)),
        }
    }

    /// The anchor's rectangle on a grid whose column and row edges are given.
    ///
    /// `column_positions[c]` is the left edge of 1-based column `c`, as in
    /// the worksheet renderer. A marker's 0-based column `n` therefore sits at
    /// `column_positions[n + 1]`.
    pub fn rectangle(&self, column_positions: &[f64], row_positions: &[f64]) -> [f64; 4] {
        let corner = |marker: &DrawingMarker| {
            let column = (marker.column + 1).min(column_positions.len().saturating_sub(1));
            let row = (marker.row + 1).min(row_positions.len().saturating_sub(1));
            (
                column_positions[column] + marker.column_offset,
                row_positions[row] + marker.row_offset,
            )
        };
        let frame_size = self.frame.map_or((0.0, 0.0), |frame| (frame[2], frame[3]));
        match &self.placement {
            AnchorPlacement::TwoCell { from, to } => {
                let (x, y) = corner(from);
                let (to_x, to_y) = corner(to);
                let width = (to_x - x).max(0.0);
                let height = (to_y - y).max(0.0);
                if width <= 0.0 && height <= 0.0 {
                    // A collapsed anchor: the object's own transform is all
                    // there is to go on.
                    if let Some(frame) = self.frame {
                        return frame;
                    }
                }
                [
                    x,
                    y,
                    if width > 0.0 { width } else { frame_size.0 },
                    if height > 0.0 { height } else { frame_size.1 },
                ]
            }
            AnchorPlacement::OneCell {
                from,
                width,
                height,
            } => {
                let (x, y) = corner(from);
                [
                    x,
                    y,
                    if *width > 0.0 { *width } else { frame_size.0 },
                    if *height > 0.0 { *height } else { frame_size.1 },
                ]
            }
            AnchorPlacement::Absolute {
                x,
                y,
                width,
                height,
            } => [
                *x,
                *y,
                if *width > 0.0 { *width } else { frame_size.0 },
                if *height > 0.0 { *height } else { frame_size.1 },
            ],
        }
    }
}

/// A picture ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct LoadedPicture {
    pub href: String,
    /// The picture's pixel size, when the format says.
    pub pixels: Option<(u32, u32)>,
    /// `converted-metafile-image` for EMF and WMF, `drawing-image` otherwise.
    pub kind: &'static str,
}

/// Pictures already read from the package, by part name. A failure is kept
/// as its warning so a picture used twice is not converted, or reported, twice.
#[derive(Default)]
pub(super) struct PictureCache {
    loaded: HashMap<String, std::result::Result<LoadedPicture, String>>,
}

impl PictureCache {
    /// Read the picture at `part`, converting a metafile to SVG.
    pub fn load(
        &mut self,
        package: &mut ZipPackage<impl Read + Seek>,
        part: &str,
    ) -> Result<std::result::Result<LoadedPicture, String>> {
        if let Some(found) = self.loaded.get(part) {
            return Ok(found.clone());
        }
        let loaded = match package.read_optional(part)? {
            None => Err(format!("picture part {part} is missing")),
            Some(bytes) => Ok(picture_from_bytes(part, bytes)),
        };
        let loaded = loaded.and_then(|picture| picture);
        self.loaded.insert(part.into(), loaded.clone());
        Ok(loaded)
    }
}

fn picture_from_bytes(part: &str, bytes: Vec<u8>) -> std::result::Result<LoadedPicture, String> {
    let sniffed = sniff_image_mime(&bytes);
    let metafile = match sniffed {
        Some("image/x-emf") => Some("EMF"),
        Some("image/x-wmf") => Some("WMF"),
        _ => metafile_label(part),
    };
    if let Some(label) = metafile {
        if bytes.len() > MAX_METAFILE_BYTES {
            return Err(format!(
                "picture {part} uses {label} and exceeds the {MAX_METAFILE_BYTES}-byte conversion limit; a placeholder was drawn"
            ));
        }
        return match crate::metafile::metafile_to_svg(&bytes) {
            Ok(svg) => Ok(LoadedPicture {
                href: format!(
                    "data:image/svg+xml;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(svg)
                ),
                pixels: None,
                kind: "converted-metafile-image",
            }),
            Err(error) => Err(format!(
                "picture {part} uses {label} but conversion failed ({error}); a placeholder was drawn"
            )),
        };
    }
    let mime = sniffed.unwrap_or_else(|| mime_from_extension(part));
    // A browser can decode the SVG successfully yet silently skip a TIFF.
    // Normalize once per cached part, before any cropping or group transforms.
    let (mime, bytes) = if mime == "image/tiff" {
        match palette_tiff_png(&bytes) {
            Some(png) => ("image/png", png),
            None => (mime, bytes),
        }
    } else {
        (mime, bytes)
    };
    Ok(LoadedPicture {
        pixels: pixel_size(&bytes),
        href: format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ),
        kind: "drawing-image",
    })
}

/// The TIFF decoder reads the directory but does not expand RGBPalette.
/// Only accept one uncompressed strip of unsigned 8-bit palette indices.
/// Use the main image, not a thumbnail SubIFD. Preserve a supported RGB
/// profile for the viewer rather than doing a color transform here.
fn palette_tiff_png(bytes: &[u8]) -> Option<Vec<u8>> {
    use tiff::decoder::Decoder;
    use tiff::tags::{Tag, Type};

    const MAX_PIXELS: usize = 4_000_000;
    if bytes.len() > 8 * 1024 * 1024 {
        return None;
    }
    let mut decoder = Decoder::new(std::io::Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions().ok()?;
    let count = (width as usize).checked_mul(height as usize)?;
    if count == 0
        || count > MAX_PIXELS
        || decoder.more_images()
        || decoder
            .find_tag_unsigned::<u32>(Tag::NewSubfileType)
            .ok()?
            .unwrap_or(0)
            != 0
        || decoder.get_tag_u32(Tag::PhotometricInterpretation).ok()? != 3
        || decoder.get_tag_u32(Tag::BitsPerSample).ok()? != 8
        || decoder.strip_count().ok()? != 1
        || decoder.image_ifd().find_entry(Tag::ExtraSamples).is_some()
    {
        return None;
    }
    for tag in [
        Tag::SubfileType,
        Tag::Compression,
        Tag::SamplesPerPixel,
        Tag::SampleFormat,
        Tag::Orientation,
        Tag::PlanarConfiguration,
        Tag::FillOrder,
        Tag::Predictor,
    ] {
        if decoder.find_tag_unsigned::<u32>(tag).ok()?.unwrap_or(1) != 1 {
            return None;
        }
    }
    let offset = decoder.get_tag_unsigned::<usize>(Tag::StripOffsets).ok()?;
    if decoder
        .get_tag_unsigned::<usize>(Tag::StripByteCounts)
        .ok()?
        != count
    {
        return None;
    }
    let indices = bytes.get(offset..offset.checked_add(count)?)?;
    let entry = decoder.image_ifd().find_entry(Tag::ColorMap)?;
    if entry.field_type() != Type::SHORT || entry.count() != 3 * 256 {
        return None;
    }
    let map = decoder.get_tag_u16_vec(Tag::ColorMap).ok()?;
    // TIFF stores three planes of 16-bit channels. Do not copy unused
    // palette values or unrelated TIFF metadata into the output.
    let mut rgb = Vec::with_capacity(count * 3);
    for &index in indices {
        for base in [0, 256, 512] {
            let sample = *map.get(base + usize::from(index))?;
            rgb.push(((u32::from(sample) + 128) / 257) as u8);
        }
    }
    let mut info = png::Info::with_size(width, height);
    if let Some(entry) = decoder.image_ifd().find_entry(Tag::IccProfile) {
        if entry.field_type() != Type::UNDEFINED || !(132..=262_144).contains(&entry.count()) {
            return None;
        }
        let mut profile = vec![0; entry.count() as usize];
        let read = decoder
            .image_ifd()
            .find_tag_bytes(Tag::IccProfile, &mut profile, 0)
            .ok()??;
        if read != profile.len() || !rgb_display_profile(&profile) {
            return None;
        }
        info.icc_profile = Some(profile.into());
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::with_info(&mut png, info).ok()?;
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&rgb).ok()?;
    writer.finish().ok()?;
    Some(png)
}

/// Conservative envelope check for passing through display-profile bytes,
/// not an ICC interpreter. Do not strip an unrecognized profile.
fn rgb_display_profile(profile: &[u8]) -> bool {
    if profile.len() < 132
        || profile[..4] != (profile.len() as u32).to_be_bytes()
        || &profile[12..24] != b"mntrRGB XYZ "
        || &profile[36..40] != b"acsp"
    {
        return false;
    }
    let u32_at =
        |bytes: &[u8]| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let count = u32_at(&profile[128..]);
    if count == 0 || count > (profile.len() - 132) / 12 {
        return false;
    }
    let end = 132 + 12 * count;
    profile[132..end].chunks_exact(12).all(|entry| {
        let start = u32_at(&entry[4..]);
        let size = u32_at(&entry[8..]);
        start >= end
            && start.is_multiple_of(4)
            && size >= 8
            && size <= profile.len().saturating_sub(start)
    })
}

fn extension(path: &str) -> Option<String> {
    Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
}

fn metafile_label(path: &str) -> Option<&'static str> {
    match extension(path).as_deref() {
        Some("emf" | "emz") => Some("EMF"),
        Some("wmf" | "wmz") => Some("WMF"),
        _ => None,
    }
}

fn mime_from_extension(path: &str) -> &'static str {
    match extension(path).as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        Some("tif" | "tiff") => "image/tiff",
        _ => "image/png",
    }
}

/// Width and height in pixels of a PNG, GIF or JPEG, read from its header.
pub(super) fn pixel_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() >= 24 {
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return (width > 0 && height > 0).then_some((width, height));
    }
    if (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) && bytes.len() >= 10 {
        let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
        let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
        return (width > 0 && height > 0).then_some((width, height));
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        let mut index = 2usize;
        while index + 9 < bytes.len() {
            if bytes[index] != 0xff {
                index += 1;
                continue;
            }
            let marker = bytes[index + 1];
            if marker == 0xff {
                index += 1;
                continue;
            }
            if matches!(marker, 0xd8 | 0x01 | 0xd0..=0xd7) {
                index += 2;
                continue;
            }
            let length = usize::from(u16::from_be_bytes([bytes[index + 2], bytes[index + 3]]));
            if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
                let height = u32::from(u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]));
                let width = u32::from(u16::from_be_bytes([bytes[index + 7], bytes[index + 8]]));
                return (width > 0 && height > 0).then_some((width, height));
            }
            index += 2 + length;
        }
    }
    None
}

/// One drawing command of a `custGeom` path, its points as fractions of the
/// shape's box.
pub(super) type GeometryCommand = (char, Vec<(f64, f64)>);

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ShapeContent {
    pub preset: String,
    /// A `custGeom` outline, drawn in place of the preset when present.
    pub custom: Vec<GeometryCommand>,
    /// The `roundRect` corner adjustment, in 100000ths of the shorter side.
    pub adjust: Option<f64>,
    pub fill: Paint,
    pub stroke: Stroke,
    /// Each paragraph's runs, each in its own style, and its alignment.
    pub lines: Vec<(Vec<TextRun>, TextAnchor)>,
    pub vertical: TextAnchor,
    pub font_family: String,
    pub font_size: f64,
    pub bold: bool,
    pub italic: bool,
    pub text_fill: Paint,
    /// Left, top, right and bottom text insets in points.
    pub insets: [f64; 4],
    /// `<a:headEnd>` and `<a:tailEnd>` of a line: whether each end has an arrowhead.
    pub arrows: [bool; 2],
}

#[derive(Clone, Debug)]
pub(super) enum DrawingContent {
    Picture {
        picture: LoadedPicture,
        /// `<a:srcRect>` as fractions of the picture: left, top, right, bottom.
        crop: Option<[f64; 4]>,
        /// The picture's own border, `<a:ln>` in its `spPr`, drawn over
        /// its edge.
        outline: Option<Stroke>,
        /// Recolouring from its `a:blip`.
        effects: Vec<ImageColorEffect>,
        /// `a:alphaModFix`.
        opacity: f64,
    },
    /// A picture that could not be drawn, shown as a labelled box.
    Placeholder(String),
    Shape(Box<ShapeContent>),
    Chart(Box<ChartData>),
}

#[derive(Clone, Debug)]
pub(super) struct DrawingObject {
    pub anchor: DrawingAnchor,
    /// Where the object sits inside the anchor's rectangle, as fractions of
    /// it: `[x, y, width, height]`. `[0, 0, 1, 1]` unless it is in a group.
    pub inner: [f64; 4],
    /// Clockwise rotation in degrees about the object's centre.
    pub rotation: f64,
    pub flip_horizontal: bool,
    pub flip_vertical: bool,
    pub name: String,
    pub alt_text: String,
    pub content: DrawingContent,
}

impl DrawingObject {
    /// The object's own rectangle once its anchor has been placed.
    pub fn rectangle(&self, anchor: [f64; 4]) -> [f64; 4] {
        [
            anchor[0] + self.inner[0] * anchor[2],
            anchor[1] + self.inner[1] * anchor[3],
            self.inner[2] * anchor[2],
            self.inner[3] * anchor[3],
        ]
    }

    pub fn is_line(&self) -> bool {
        matches!(&self.content, DrawingContent::Shape(shape) if shape.preset == "line")
    }
}

// ---------------------------------------------------------------- parsing

#[derive(Clone, Copy, Debug, PartialEq)]
enum ObjectKind {
    Shape,
    Connector,
    Picture,
    Frame,
}

#[derive(Clone, Copy, Debug, Default)]
struct Transform {
    offset: Option<(f64, f64)>,
    extent: Option<(f64, f64)>,
    child_offset: Option<(f64, f64)>,
    child_extent: Option<(f64, f64)>,
    rotation: f64,
    flip_horizontal: bool,
    flip_vertical: bool,
}

impl Transform {
    fn rectangle(&self) -> Option<[f64; 4]> {
        let (x, y) = self.offset?;
        let (width, height) = self.extent.unwrap_or((0.0, 0.0));
        Some([x, y, width, height])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ColorTarget {
    Fill,
    Stroke,
    Text,
    /// The `a:rPr` of one text run.
    RunText,
    StyleFill,
    StyleStroke,
    StyleText,
    /// A stop of the shape's own `a:gradFill`.
    GradientStop,
    /// The dark, then the light colour of a picture's `a:duotone`.
    Duotone,
    /// `a:clrFrom` and `a:clrTo` of a picture's `a:clrChange`.
    ChangeFrom,
    ChangeTo,
}

/// A shape's `a:gradFill` while it is read: stops in order of position,
/// the angle of `a:lin` in degrees, and whether `a:path` makes it radial.
#[derive(Default)]
struct GradientBuilder {
    stops: Vec<GradientStop>,
    offset: f64,
    angle: f64,
    radial: bool,
}

struct PendingColor {
    target: ColorTarget,
    color: String,
    opacity: f64,
}

struct ObjectBuilder {
    kind: ObjectKind,
    name: String,
    alt_text: String,
    hidden: bool,
    transform: Transform,
    preset: String,
    fill: Option<Paint>,
    stroke_paint: Option<Paint>,
    stroke_width: Option<f64>,
    text_fill: Option<Paint>,
    style_fill: Option<Paint>,
    style_stroke: Option<Paint>,
    style_text: Option<Paint>,
    lines: Vec<(Vec<ShapeRun>, TextAnchor)>,
    paragraph: Vec<ShapeRun>,
    paragraph_alignment: TextAnchor,
    /// A `custGeom` outline, and the size of the path being read.
    custom: Vec<GeometryCommand>,
    custom_points: usize,
    path_size: (f64, f64),
    /// A `custGeom` path drawn without its fill.
    unfilled: bool,
    /// `<a:gd fmla="val n">` of the preset geometry.
    adjust: Option<f64>,
    dash: Vec<f64>,
    line_cap: LineCap,
    vertical: TextAnchor,
    insets: [f64; 4],
    font_family: Option<String>,
    font_size: Option<f64>,
    bold: Option<bool>,
    italic: Option<bool>,
    picture_relationship: String,
    svg_relationship: String,
    crop: Option<[f64; 4]>,
    chart_relationship: String,
    graphic_uri: String,
    arrows: [bool; 2],
    gradient: Option<GradientBuilder>,
    /// Recolouring of a picture's `a:blip`: duotone, greyscale,
    /// brightness and contrast, and a colour made transparent.
    image_effects: Vec<ImageColorEffect>,
    /// How many duotone colours have been read.
    duotone_colors: usize,
    /// `a:alphaModFix`: the picture's opacity.
    image_opacity: f64,
}

impl ObjectBuilder {
    fn new(kind: ObjectKind) -> Self {
        Self {
            kind,
            name: String::new(),
            alt_text: String::new(),
            hidden: false,
            transform: Transform::default(),
            preset: if kind == ObjectKind::Connector {
                "line".into()
            } else {
                String::new()
            },
            fill: None,
            stroke_paint: None,
            stroke_width: None,
            text_fill: None,
            style_fill: None,
            style_stroke: None,
            style_text: None,
            lines: Vec::new(),
            paragraph: Vec::new(),
            paragraph_alignment: TextAnchor::Start,
            custom: Vec::new(),
            custom_points: 0,
            path_size: (1.0, 1.0),
            unfilled: false,
            adjust: None,
            dash: Vec::new(),
            line_cap: LineCap::Butt,
            vertical: TextAnchor::Start,
            insets: [7.2, 3.6, 7.2, 3.6],
            font_family: None,
            font_size: None,
            bold: None,
            italic: None,
            picture_relationship: String::new(),
            svg_relationship: String::new(),
            crop: None,
            chart_relationship: String::new(),
            graphic_uri: String::new(),
            arrows: [false; 2],
            gradient: None,
            image_effects: Vec::new(),
            duotone_colors: 0,
            image_opacity: 1.0,
        }
    }

    fn has_text(&self) -> bool {
        self.lines
            .iter()
            .any(|(line, _)| line.iter().any(|run| !run.text.trim().is_empty()))
    }

    /// The run text goes into: the paragraph's last run, begun if need be.
    fn text_run(&mut self) -> &mut ShapeRun {
        if self.paragraph.is_empty() {
            self.paragraph.push(ShapeRun::default());
        }
        self.paragraph.last_mut().expect("a run")
    }

    fn end_paragraph(&mut self) {
        let mut line = std::mem::take(&mut self.paragraph);
        line.retain(|run| !run.text.is_empty());
        self.lines.push((line, self.paragraph_alignment));
    }

    fn font_size(&self) -> f64 {
        self.font_size.unwrap_or(11.0)
    }
}

/// A text run as read: its text, and whatever its own `a:rPr` sets. What it
/// leaves unset comes from the shape.
#[derive(Clone, Debug, Default)]
struct ShapeRun {
    text: String,
    font_size: Option<f64>,
    bold: Option<bool>,
    italic: Option<bool>,
    font_family: Option<String>,
    fill: Option<Paint>,
}

#[derive(Default)]
struct Group {
    name: String,
    hidden: bool,
    transform: Transform,
}

#[derive(Default)]
struct AnchorBuilder {
    kind: String,
    from: DrawingMarker,
    to: DrawingMarker,
    extent: (f64, f64),
    position: (f64, f64),
    frame: Option<[f64; 4]>,
    /// Finished objects with their rectangle in sheet space, when they had one.
    objects: Vec<(DrawingObject, Option<[f64; 4]>)>,
}

#[derive(Clone, Copy, Debug, Default)]
struct AlternateContentState {
    parent_active: bool,
    branch_active: bool,
    selected: bool,
}

/// Everything a drawing part needs from the workbook to be read.
pub(super) struct DrawingContext<'a, R: Read + Seek> {
    pub package: &'a mut ZipPackage<R>,
    pub pictures: &'a mut PictureCache,
    pub theme: &'a HashMap<String, String>,
    pub max_events: usize,
}

fn emu(value: Option<String>) -> f64 {
    parse_i64(value, 0) as f64 / EMU_PER_POINT
}

fn flag(start: &BytesStart<'_>, name: &[u8]) -> bool {
    attribute(start, name).is_some_and(|value| value == "1" || value == "true")
}

fn text_alignment(value: Option<String>) -> TextAnchor {
    match value.as_deref() {
        Some("ctr") => TextAnchor::Middle,
        Some("r") => TextAnchor::End,
        _ => TextAnchor::Start,
    }
}

/// Read every anchored object in a drawing part.
pub(super) fn parse_drawing(
    xml: &[u8],
    relationships: &Relationships,
    drawing_part: &str,
    context: &mut DrawingContext<'_, impl Read + Seek>,
) -> Result<(Vec<DrawingObject>, Vec<String>)> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut anchor = None::<AnchorBuilder>;
    let mut groups = Vec::<Group>::new();
    let mut object = None::<ObjectBuilder>;
    let mut marker_field = None::<(bool, String)>;
    let mut marker_text = String::new();
    let mut in_text = false;
    let mut pending_color = None::<PendingColor>;
    let mut alternate = Vec::<AlternateContentState>::new();
    let mut skipped_choice_name = None::<String>;
    let mut skipped_choice_chart = false;
    let mut objects = Vec::new();
    let mut warnings = Vec::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > context.max_events {
            return Err(Error::LimitExceeded(format!(
                "drawing {drawing_part} exceeds {} XML events",
                context.max_events
            )));
        }
        let event = reader.read_event_into(&mut buffer)?;
        let active = alternate.last().is_none_or(|state| state.branch_active);
        match event {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                match name.as_str() {
                    "AlternateContent" => alternate.push(AlternateContentState {
                        parent_active: active,
                        ..AlternateContentState::default()
                    }),
                    // Choices need features a reader has to opt into; every
                    // one carries a Fallback for readers that do not, so
                    // take the Fallback.
                    "Choice" => {
                        if let Some(state) = alternate.last_mut() {
                            state.branch_active = false;
                            if state.parent_active {
                                skipped_choice_name = Some(String::new());
                                skipped_choice_chart =
                                    attribute(&start, b"Requires").is_some_and(|value| {
                                        value.split_whitespace().any(|item| item.starts_with("cx"))
                                    });
                            }
                        }
                    }
                    "Fallback" => {
                        if let Some(state) = alternate.last_mut() {
                            state.branch_active = state.parent_active && !state.selected;
                            state.selected |= state.branch_active;
                        }
                    }
                    _ if !active => {
                        if name == "cNvPr"
                            && let Some(skipped) = skipped_choice_name.as_mut()
                            && skipped.is_empty()
                        {
                            *skipped = attribute(&start, b"name").unwrap_or_default();
                        }
                    }
                    _ => handle_start(
                        &start,
                        &name,
                        &stack,
                        &mut anchor,
                        &mut groups,
                        &mut object,
                        &mut marker_field,
                        &mut marker_text,
                        &mut in_text,
                        &mut pending_color,
                        context.theme,
                        true,
                    ),
                }
                stack.push(name);
            }
            Event::Empty(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if !active {
                    if name == "cNvPr"
                        && let Some(skipped) = skipped_choice_name.as_mut()
                        && skipped.is_empty()
                    {
                        *skipped = attribute(&start, b"name").unwrap_or_default();
                    }
                } else {
                    handle_start(
                        &start,
                        &name,
                        &stack,
                        &mut anchor,
                        &mut groups,
                        &mut object,
                        &mut marker_field,
                        &mut marker_text,
                        &mut in_text,
                        &mut pending_color,
                        context.theme,
                        false,
                    );
                    if matches!(name.as_str(), "sp" | "cxnSp" | "pic" | "graphicFrame") {
                        // A self-closing object holds nothing to draw.
                        object = None;
                    }
                }
            }
            Event::Text(text) if active => {
                let decoded = text.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid text in drawing {drawing_part}: {error}"))
                })?;
                let value = quick_xml::escape::unescape(&decoded)
                    .map_err(|error| {
                        Error::InvalidInput(format!(
                            "invalid XML escape in drawing {drawing_part}: {error}"
                        ))
                    })?
                    .into_owned();
                if marker_field.is_some() {
                    marker_text.push_str(value.trim());
                } else if in_text && let Some(object) = object.as_mut() {
                    object.text_run().text.push_str(&value);
                }
            }
            Event::GeneralRef(reference) if active => {
                let value = decode_xml_reference(&reference, "drawing text")?;
                if marker_field.is_some() {
                    marker_text.push_str(&value);
                } else if in_text && let Some(object) = object.as_mut() {
                    object.text_run().text.push_str(&value);
                }
            }
            Event::End(end) => {
                let name = String::from_utf8_lossy(local_name(end.name().as_ref())).into_owned();
                stack.pop();
                match name.as_str() {
                    "AlternateContent" => {
                        alternate.pop();
                    }
                    "Choice" => {
                        if let Some(skipped) = skipped_choice_name.take()
                            && skipped_choice_chart
                        {
                            let label = if skipped.is_empty() {
                                "a chart".to_owned()
                            } else {
                                format!("chart {skipped}")
                            };
                            warnings.push(format!(
                                "{label} uses an Excel 2016 chart type (chartex), which is not rendered; its fallback was drawn instead"
                            ));
                        }
                        skipped_choice_chart = false;
                    }
                    _ if !active => {}
                    _ => handle_end(
                        &name,
                        &stack,
                        &mut anchor,
                        &mut groups,
                        &mut object,
                        &mut marker_field,
                        &marker_text,
                        &mut in_text,
                        &mut pending_color,
                        relationships,
                        drawing_part,
                        context,
                        &mut objects,
                        &mut warnings,
                    )?,
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    let mut unique = Vec::new();
    for warning in warnings {
        if !unique.contains(&warning) {
            unique.push(warning);
        }
    }
    Ok((objects, unique))
}

#[allow(clippy::too_many_arguments)]
fn handle_start(
    start: &BytesStart<'_>,
    name: &str,
    stack: &[String],
    anchor: &mut Option<AnchorBuilder>,
    groups: &mut Vec<Group>,
    object: &mut Option<ObjectBuilder>,
    marker_field: &mut Option<(bool, String)>,
    marker_text: &mut String,
    in_text: &mut bool,
    pending_color: &mut Option<PendingColor>,
    theme: &HashMap<String, String>,
    has_children: bool,
) {
    let parent = stack.last().map(String::as_str).unwrap_or_default();
    match name {
        "oneCellAnchor" | "twoCellAnchor" | "absoluteAnchor" => {
            *anchor = Some(AnchorBuilder {
                kind: name.into(),
                ..AnchorBuilder::default()
            });
            groups.clear();
            *object = None;
            return;
        }
        _ => {}
    }
    let Some(anchor) = anchor.as_mut() else {
        return;
    };
    match name {
        "col" | "row" | "colOff" | "rowOff" if matches!(parent, "from" | "to") => {
            *marker_field = Some((parent == "to", name.into()));
            marker_text.clear();
            return;
        }
        "pos" if parent == "absoluteAnchor" => {
            anchor.position = (emu(attribute(start, b"x")), emu(attribute(start, b"y")));
            return;
        }
        "ext" if matches!(parent, "oneCellAnchor" | "absoluteAnchor") => {
            anchor.extent = (
                emu(attribute(start, b"cx")).max(0.0),
                emu(attribute(start, b"cy")).max(0.0),
            );
            return;
        }
        "grpSp" if object.is_none() => {
            let hidden = groups.last().is_some_and(|group| group.hidden);
            groups.push(Group {
                hidden,
                ..Group::default()
            });
            return;
        }
        "sp" | "cxnSp" | "pic" | "graphicFrame" if object.is_none() => {
            let kind = match name {
                "sp" => ObjectKind::Shape,
                "cxnSp" => ObjectKind::Connector,
                "pic" => ObjectKind::Picture,
                _ => ObjectKind::Frame,
            };
            let mut builder = ObjectBuilder::new(kind);
            builder.hidden = groups.last().is_some_and(|group| group.hidden);
            *object = Some(builder);
            return;
        }
        _ => {}
    }
    // Group properties: everything inside a grpSp before its first child.
    if object.is_none() {
        if let Some(group) = groups.last_mut() {
            match name {
                "cNvPr" => {
                    group.name = attribute(start, b"name").unwrap_or_default();
                    group.hidden |= flag(start, b"hidden");
                }
                "xfrm" if parent == "grpSpPr" => read_xfrm_attributes(start, &mut group.transform),
                "off" | "ext" | "chOff" | "chExt" if parent == "xfrm" => {
                    read_xfrm_child(start, name, &mut group.transform)
                }
                _ => {}
            }
        }
        return;
    }
    let Some(object) = object.as_mut() else {
        return;
    };
    match name {
        "cNvPr" => {
            object.name = attribute(start, b"name").unwrap_or_default();
            object.alt_text = attribute(start, b"descr").unwrap_or_default();
            object.hidden |= flag(start, b"hidden");
        }
        "xfrm" if matches!(parent, "spPr" | "graphicFrame") => {
            read_xfrm_attributes(start, &mut object.transform)
        }
        "off" | "ext" if parent == "xfrm" => read_xfrm_child(start, name, &mut object.transform),
        "prstGeom" if parent == "spPr" => {
            let preset = attribute(start, b"prst").unwrap_or_else(|| "rect".into());
            object.preset = if preset.starts_with("straightConnector")
                || preset.starts_with("bentConnector")
                || preset.starts_with("curvedConnector")
            {
                "line".into()
            } else {
                preset
            };
        }
        "custGeom" if parent == "spPr" && object.preset.is_empty() => {
            object.preset = "rect".into();
        }
        "gd" if stack.iter().any(|item| item == "prstGeom") => {
            if let Some(value) = attribute(start, b"fmla")
                .and_then(|formula| formula.strip_prefix("val ").map(str::to_owned))
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|value| value.is_finite())
            {
                object.adjust = Some(value);
            }
        }
        "path" if parent == "pathLst" => {
            object.path_size = (
                parse_f64(attribute(start, b"w"), 1.0).max(1.0),
                parse_f64(attribute(start, b"h"), 1.0).max(1.0),
            );
            if attribute(start, b"fill").as_deref() == Some("none") {
                object.unfilled = true;
            }
        }
        "moveTo" | "lnTo" | "cubicBezTo" | "quadBezTo" | "close"
            if stack.iter().any(|item| item == "custGeom")
                && object.custom_points < MAX_CUSTOM_GEOMETRY_POINTS =>
        {
            let command = match name {
                "moveTo" => 'M',
                "lnTo" => 'L',
                "cubicBezTo" => 'C',
                "quadBezTo" => 'Q',
                _ => 'Z',
            };
            object.custom.push((command, Vec::new()));
        }
        "pt" if stack.iter().any(|item| item == "custGeom")
            && object.custom_points < MAX_CUSTOM_GEOMETRY_POINTS =>
        {
            let (width, height) = object.path_size;
            let coordinate = |key: &[u8], size: f64| {
                let value = parse_f64(attribute(start, key), 0.0) / size;
                if value.is_finite() { value } else { 0.0 }
            };
            let point = (coordinate(b"x", width), coordinate(b"y", height));
            if let Some((_, points)) = object.custom.last_mut() {
                points.push(point);
                object.custom_points += 1;
            }
        }
        "ln" if parent == "spPr" => {
            if let Some(width) = attribute(start, b"w") {
                object.stroke_width =
                    Some(parse_i64(Some(width), 9_525).max(0) as f64 / EMU_PER_POINT);
            }
            object.line_cap = match attribute(start, b"cap").as_deref() {
                Some("rnd") => LineCap::Round,
                Some("sq") => LineCap::Square,
                _ => LineCap::Butt,
            };
        }
        "custDash" if parent == "ln" => object.dash.clear(),
        // Dash and gap lengths in 100000ths of the line width.
        "ds" if parent == "custDash" && object.dash.len() < MAX_DASH_STOPS => {
            let width = object.stroke_width.unwrap_or(0.75).max(0.1);
            for key in [b"d".as_slice(), b"sp".as_slice()] {
                let share = parse_f64(attribute(start, key), 100_000.0).clamp(0.0, 1e7);
                object.dash.push(share / 100_000.0 * width);
            }
        }
        "headEnd" | "tailEnd" if parent == "ln" => {
            let arrow = attribute(start, b"type").is_some_and(|value| value != "none");
            object.arrows[usize::from(name == "tailEnd")] = arrow;
        }
        "lnRef" if parent == "style" => {
            if attribute(start, b"idx").as_deref() == Some("0") {
                object.style_stroke = Some(Paint::None);
            }
        }
        "fillRef" if parent == "style" => {
            if attribute(start, b"idx").as_deref() == Some("0") {
                object.style_fill = Some(Paint::None);
            }
        }
        "gradFill" if parent == "spPr" => {
            object.gradient = Some(GradientBuilder {
                angle: 90.0,
                ..GradientBuilder::default()
            });
        }
        "gs" if parent == "gsLst" => {
            if let Some(gradient) = object.gradient.as_mut() {
                gradient.offset = parse_f64(attribute(start, b"pos"), 0.0) / 100_000.0;
            }
        }
        "lin" if parent == "gradFill" => {
            if let Some(gradient) = object.gradient.as_mut() {
                gradient.angle = parse_f64(attribute(start, b"ang"), 0.0) / 60_000.0;
            }
        }
        "path" if parent == "gradFill" => {
            if let Some(gradient) = object.gradient.as_mut() {
                gradient.radial = matches!(
                    attribute(start, b"path").as_deref(),
                    Some("circle" | "rect")
                );
            }
        }
        "noFill" => match parent {
            "spPr" => object.fill = Some(Paint::None),
            "ln" if stack.iter().any(|item| item == "spPr") => {
                object.stroke_paint = Some(Paint::None)
            }
            "rPr" | "defRPr" => object.text_fill = Some(Paint::None),
            _ => {}
        },
        "srgbClr" | "schemeClr" | "sysClr" | "prstClr" | "scrgbClr" | "hslClr" => {
            if let Some(target) = color_target(stack) {
                let color = match name {
                    "srgbClr" => {
                        color_from_hex(&attribute(start, b"val").unwrap_or_default(), "#000000")
                    }
                    "schemeClr" => scheme_color(theme, attribute(start, b"val").as_deref()),
                    "sysClr" => attribute(start, b"lastClr")
                        .map(|value| color_from_hex(&value, "#000000"))
                        .unwrap_or_else(|| match attribute(start, b"val").as_deref() {
                            Some("window") => "#FFFFFF".into(),
                            _ => "#000000".into(),
                        }),
                    "prstClr" => preset_color(attribute(start, b"val").as_deref()).into(),
                    _ => "#000000".into(),
                };
                let pending = PendingColor {
                    target,
                    color,
                    opacity: 1.0,
                };
                if has_children {
                    *pending_color = Some(pending);
                } else {
                    commit_color(object, pending);
                }
            }
        }
        "tint" | "shade" | "lumMod" | "lumOff" | "satMod" | "satOff" | "hueMod" | "hueOff"
        | "alpha" | "alphaMod" | "alphaOff" => {
            if let Some(pending) = pending_color.as_mut() {
                let value = parse_f64(attribute(start, b"val"), 100_000.0);
                match name {
                    "alpha" => pending.opacity = (value / 100_000.0).clamp(0.0, 1.0),
                    "alphaMod" => {
                        pending.opacity = (pending.opacity * value / 100_000.0).clamp(0.0, 1.0)
                    }
                    "alphaOff" => {
                        pending.opacity = (pending.opacity + value / 100_000.0).clamp(0.0, 1.0)
                    }
                    _ => pending.color = transformed_drawingml_color(&pending.color, name, value),
                }
            }
        }
        "bodyPr" => {
            object.vertical = match attribute(start, b"anchor").as_deref() {
                Some("ctr") => TextAnchor::Middle,
                Some("b") => TextAnchor::End,
                _ => TextAnchor::Start,
            };
            for (index, key) in [b"lIns".as_slice(), b"tIns", b"rIns", b"bIns"]
                .into_iter()
                .enumerate()
            {
                if let Some(value) = attribute(start, key) {
                    object.insets[index] = parse_i64(Some(value), 0).max(0) as f64 / EMU_PER_POINT;
                }
            }
        }
        "pPr" if parent == "p" => {
            object.paragraph_alignment = text_alignment(attribute(start, b"algn"));
        }
        "p" if parent == "txBody" => {
            object.paragraph.clear();
            object.paragraph_alignment = TextAnchor::Start;
        }
        "r" | "fld" if parent == "p" => object.paragraph.push(ShapeRun::default()),
        "rPr" if matches!(parent, "r" | "fld") => {
            let run = object.text_run();
            if let Some(size) = attribute(start, b"sz")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
            {
                run.font_size = Some((size / 100.0).clamp(1.0, 4_000.0));
            }
            run.bold = attribute(start, b"b").map(|value| value == "1" || value == "true");
            run.italic = attribute(start, b"i").map(|value| value == "1" || value == "true");
            // The shape's own defaults are what its first run sets, as
            // before runs were read one by one.
            apply_default_run_properties(object, start, name);
        }
        "rPr" | "defRPr" | "endParaRPr" => apply_default_run_properties(object, start, name),
        "latin" | "ea"
            if parent == "rPr"
                && matches!(
                    stack.iter().rev().nth(1).map(String::as_str),
                    Some("r" | "fld")
                ) =>
        {
            if let Some(typeface) = attribute(start, b"typeface")
                && !typeface.is_empty()
                && !typeface.starts_with('+')
            {
                let run = object.text_run();
                if run.font_family.is_none() {
                    run.font_family = Some(typeface.clone());
                }
                if object.font_family.is_none() {
                    object.font_family = Some(typeface);
                }
            }
        }
        "latin" | "ea" if stack.iter().any(|item| item == "rPr" || item == "defRPr") => {
            if object.font_family.is_none()
                && let Some(typeface) = attribute(start, b"typeface")
                && !typeface.is_empty()
                && !typeface.starts_with('+')
            {
                object.font_family = Some(typeface);
            }
        }
        "t" if parent == "r" || parent == "fld" => *in_text = true,
        "br" if parent == "p" => object.end_paragraph(),
        "blip" => {
            object.picture_relationship = attribute(start, b"embed")
                .or_else(|| attribute(start, b"link"))
                .unwrap_or_default();
        }
        "svgBlip" => {
            object.svg_relationship = attribute(start, b"embed").unwrap_or_default();
        }
        "alphaModFix" if stack.iter().any(|item| item == "blip") => {
            object.image_opacity =
                (parse_f64(attribute(start, b"amt"), 100_000.0) / 100_000.0).clamp(0.0, 1.0);
        }
        "duotone" if stack.iter().any(|item| item == "blip") => {
            object.image_effects.push(ImageColorEffect::Duotone {
                dark: "#000000".into(),
                light: "#FFFFFF".into(),
            });
            object.duotone_colors = 0;
        }
        "grayscl" if stack.iter().any(|item| item == "blip") => {
            object.image_effects.push(ImageColorEffect::Grayscale);
        }
        "lum" if stack.iter().any(|item| item == "blip") => {
            let share =
                |key: &[u8]| (parse_f64(attribute(start, key), 0.0) / 100_000.0).clamp(-1.0, 1.0);
            object.image_effects.push(ImageColorEffect::Luminance {
                brightness: share(b"bright"),
                contrast: share(b"contrast"),
            });
        }
        "clrChange" if stack.iter().any(|item| item == "blip") => {
            object.image_effects.push(ImageColorEffect::ColorChange {
                from: "#000000".into(),
                to: "#000000".into(),
                to_opacity: 1.0,
            });
        }
        "srcRect" => {
            let value = |key: &[u8]| parse_i64(attribute(start, key), 0) as f64 / 100_000.0;
            let crop = [value(b"l"), value(b"t"), value(b"r"), value(b"b")];
            if crop.iter().any(|value| value.abs() > 1e-9) {
                object.crop = Some(crop);
            }
        }
        "graphicData" => object.graphic_uri = attribute(start, b"uri").unwrap_or_default(),
        "chart" if parent == "graphicData" => {
            object.chart_relationship = attribute(start, b"id").unwrap_or_default();
        }
        _ => {}
    }
}

/// The shape-wide text defaults: the first size, weight and slant its run
/// or paragraph properties name.
fn apply_default_run_properties(object: &mut ObjectBuilder, start: &BytesStart<'_>, name: &str) {
    if name != "endParaRPr" || object.font_size.is_none() {
        if object.font_size.is_none()
            && let Some(size) = attribute(start, b"sz")
        {
            object.font_size = Some(size.parse::<f64>().unwrap_or(1_100.0) / 100.0);
        }
        if object.bold.is_none() && name == "rPr" {
            object.bold = attribute(start, b"b").map(|value| value == "1" || value == "true");
        }
        if object.italic.is_none() && name == "rPr" {
            object.italic = attribute(start, b"i").map(|value| value == "1" || value == "true");
        }
    }
}

fn read_xfrm_attributes(start: &BytesStart<'_>, transform: &mut Transform) {
    transform.rotation = parse_f64(attribute(start, b"rot"), 0.0) / 60_000.0;
    transform.flip_horizontal = flag(start, b"flipH");
    transform.flip_vertical = flag(start, b"flipV");
}

fn read_xfrm_child(start: &BytesStart<'_>, name: &str, transform: &mut Transform) {
    let pair = |x: &[u8], y: &[u8]| (emu(attribute(start, x)), emu(attribute(start, y)));
    match name {
        "off" => transform.offset = Some(pair(b"x", b"y")),
        "ext" => {
            let (width, height) = pair(b"cx", b"cy");
            transform.extent = Some((width.max(0.0), height.max(0.0)));
        }
        "chOff" => transform.child_offset = Some(pair(b"x", b"y")),
        "chExt" => transform.child_extent = Some(pair(b"cx", b"cy")),
        _ => {}
    }
}

/// Which property a colour element inside a shape sets, if any.
fn color_target(stack: &[String]) -> Option<ColorTarget> {
    let has = |name: &str| stack.iter().any(|item| item == name);
    if has("style") {
        return if has("lnRef") {
            Some(ColorTarget::StyleStroke)
        } else if has("fillRef") {
            Some(ColorTarget::StyleFill)
        } else if has("fontRef") {
            Some(ColorTarget::StyleText)
        } else {
            None
        };
    }
    if has("blip") {
        return if has("duotone") {
            Some(ColorTarget::Duotone)
        } else if has("clrFrom") {
            Some(ColorTarget::ChangeFrom)
        } else if has("clrTo") {
            Some(ColorTarget::ChangeTo)
        } else {
            None
        };
    }
    if has("effectLst") || has("effectDag") || has("scene3d") || has("sp3d") || has("highlight") {
        return None;
    }
    if has("rPr") || has("defRPr") || has("endParaRPr") {
        if has("ln") {
            return None;
        }
        let in_run = stack
            .iter()
            .position(|item| item == "rPr")
            .and_then(|index| index.checked_sub(1))
            .is_some_and(|index| matches!(stack[index].as_str(), "r" | "fld"));
        return Some(if in_run {
            ColorTarget::RunText
        } else {
            ColorTarget::Text
        });
    }
    if has("spPr") {
        if has("ln") {
            return Some(ColorTarget::Stroke);
        }
        if has("gradFill") {
            return has("gs").then_some(ColorTarget::GradientStop);
        }
        if has("bgClr") {
            return None;
        }
        return Some(ColorTarget::Fill);
    }
    None
}

/// A gradient in the unit square of the shape's box; `place_paint` moves
/// it onto the box once the anchor is resolved.
fn gradient_paint(mut gradient: GradientBuilder) -> Option<Paint> {
    if gradient.stops.is_empty() {
        return None;
    }
    gradient
        .stops
        .sort_by(|left, right| left.offset.total_cmp(&right.offset));
    if gradient.radial {
        return Some(Paint::RadialGradient(Box::new(RadialGradient {
            fx: 0.5,
            fy: 0.5,
            fr: 0.0,
            cx: 0.5,
            cy: 0.5,
            radius: 0.5,
            transform: IDENTITY,
            stops: gradient.stops,
        })));
    }
    let radians = gradient.angle.to_radians();
    let (direction_x, direction_y) = (radians.cos(), radians.sin());
    // The line runs through the centre and reaches the box's corners, as
    // DrawingML's unscaled angle does on a square.
    let half = (direction_x.abs() + direction_y.abs()) / 2.0;
    Some(Paint::LinearGradient(Box::new(LinearGradient {
        x1: 0.5 - direction_x * half,
        y1: 0.5 - direction_y * half,
        x2: 0.5 + direction_x * half,
        y2: 0.5 + direction_y * half,
        stops: gradient.stops,
    })))
}

/// Move a paint made in the unit square onto the box at `x`, `y`.
fn place_paint(paint: &Paint, x: f64, y: f64, width: f64, height: f64) -> Paint {
    match paint {
        Paint::LinearGradient(gradient) => Paint::LinearGradient(Box::new(LinearGradient {
            x1: x + gradient.x1 * width,
            y1: y + gradient.y1 * height,
            x2: x + gradient.x2 * width,
            y2: y + gradient.y2 * height,
            stops: gradient.stops.clone(),
        })),
        Paint::RadialGradient(gradient) => Paint::RadialGradient(Box::new(RadialGradient {
            fx: x + gradient.fx * width,
            fy: y + gradient.fy * height,
            fr: 0.0,
            cx: x + gradient.cx * width,
            cy: y + gradient.cy * height,
            radius: gradient.radius * width.max(height),
            transform: IDENTITY,
            stops: gradient.stops.clone(),
        })),
        other => other.clone(),
    }
}

fn commit_color(object: &mut ObjectBuilder, pending: PendingColor) {
    if pending.target == ColorTarget::GradientStop {
        if let Some(gradient) = object.gradient.as_mut() {
            gradient.stops.push(GradientStop {
                offset: gradient.offset.clamp(0.0, 1.0),
                color: pending.color,
                opacity: pending.opacity,
            });
        }
        return;
    }
    let paint = Paint::Solid {
        color: pending.color,
        opacity: pending.opacity,
    };
    match pending.target {
        ColorTarget::Fill => object.fill = Some(paint),
        ColorTarget::Stroke => object.stroke_paint = Some(paint),
        ColorTarget::Text => object.text_fill = Some(paint),
        ColorTarget::RunText => object.text_run().fill = Some(paint),
        ColorTarget::StyleFill => {
            if object.style_fill.is_none() {
                object.style_fill = Some(paint);
            }
        }
        ColorTarget::StyleStroke => {
            if object.style_stroke.is_none() {
                object.style_stroke = Some(paint);
            }
        }
        ColorTarget::StyleText => object.style_text = Some(paint),
        ColorTarget::GradientStop => {}
        ColorTarget::Duotone => {
            if let Some(ImageColorEffect::Duotone { dark, light }) = object.image_effects.last_mut()
            {
                if let Paint::Solid { color, .. } = paint {
                    if object.duotone_colors == 0 {
                        *dark = color;
                    } else {
                        *light = color;
                    }
                }
                object.duotone_colors += 1;
            }
        }
        ColorTarget::ChangeFrom | ColorTarget::ChangeTo => {
            if let Some(ImageColorEffect::ColorChange {
                from,
                to,
                to_opacity,
            }) = object.image_effects.last_mut()
                && let Paint::Solid { color, opacity } = paint
            {
                if pending.target == ColorTarget::ChangeFrom {
                    *from = color;
                } else {
                    *to = color;
                    *to_opacity = opacity;
                }
            }
        }
    }
}

fn scheme_color(theme: &HashMap<String, String>, value: Option<&str>) -> String {
    let key = match value.unwrap_or("dk1") {
        "tx1" => "dk1",
        "bg1" => "lt1",
        "tx2" => "dk2",
        "bg2" => "lt2",
        other => other,
    };
    theme.get(key).cloned().unwrap_or_else(|| "#000000".into())
}

fn preset_color(value: Option<&str>) -> &'static str {
    match value.unwrap_or_default() {
        "white" => "#FFFFFF",
        "red" => "#FF0000",
        "green" => "#008000",
        "lime" => "#00FF00",
        "blue" => "#0000FF",
        "yellow" => "#FFFF00",
        "orange" => "#FFA500",
        "gray" | "grey" => "#808080",
        "ltGray" | "lightGray" => "#D3D3D3",
        "dkGray" | "darkGray" => "#A9A9A9",
        _ => "#000000",
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_end(
    name: &str,
    stack: &[String],
    anchor: &mut Option<AnchorBuilder>,
    groups: &mut Vec<Group>,
    object: &mut Option<ObjectBuilder>,
    marker_field: &mut Option<(bool, String)>,
    marker_text: &str,
    in_text: &mut bool,
    pending_color: &mut Option<PendingColor>,
    relationships: &Relationships,
    drawing_part: &str,
    context: &mut DrawingContext<'_, impl Read + Seek>,
    objects: &mut Vec<DrawingObject>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    match name {
        "col" | "row" | "colOff" | "rowOff" if marker_field.is_some() => {
            if let Some((is_to, field)) = marker_field.take()
                && let Some(anchor) = anchor.as_mut()
            {
                let marker = if is_to {
                    &mut anchor.to
                } else {
                    &mut anchor.from
                };
                match field.as_str() {
                    "col" => marker.column = marker_text.parse().unwrap_or(0),
                    "row" => marker.row = marker_text.parse().unwrap_or(0),
                    "colOff" => {
                        marker.column_offset =
                            marker_text.parse::<f64>().unwrap_or(0.0) / EMU_PER_POINT
                    }
                    _ => {
                        marker.row_offset =
                            marker_text.parse::<f64>().unwrap_or(0.0) / EMU_PER_POINT
                    }
                }
            }
        }
        "t" => *in_text = false,
        "srgbClr" | "schemeClr" | "sysClr" | "prstClr" | "scrgbClr" | "hslClr" => {
            if let Some(pending) = pending_color.take()
                && let Some(object) = object.as_mut()
            {
                commit_color(object, pending);
            }
        }
        "gradFill" if stack.last().is_some_and(|item| item == "spPr") => {
            if let Some(object) = object.as_mut()
                && let Some(gradient) = object.gradient.take()
            {
                object.fill = gradient_paint(gradient).or(object.fill.take());
            }
        }
        "p" if stack.last().is_some_and(|item| item == "txBody") => {
            if let Some(object) = object.as_mut() {
                object.end_paragraph();
            }
        }
        "sp" | "cxnSp" | "pic" | "graphicFrame" => {
            if let Some(finished) = object.take()
                && let Some(anchor) = anchor.as_mut()
            {
                finish_object(
                    finished,
                    anchor,
                    groups,
                    relationships,
                    drawing_part,
                    context,
                    warnings,
                )?;
            }
        }
        "grpSp" if object.is_none() => {
            if let Some(group) = groups.pop() {
                if (group.transform.rotation.abs() > 1e-9
                    || group.transform.flip_horizontal
                    || group.transform.flip_vertical)
                    && !group.hidden
                {
                    warnings.push(format!(
                        "group {} is rotated or flipped; its members were drawn unrotated",
                        group.name
                    ));
                }
                if groups.is_empty()
                    && let Some(anchor) = anchor.as_mut()
                {
                    anchor.frame = group.transform.rectangle();
                }
            }
        }
        "oneCellAnchor" | "twoCellAnchor" | "absoluteAnchor" => {
            if let Some(finished) = anchor.take() {
                finish_anchor(finished, objects);
            }
            groups.clear();
        }
        _ => {}
    }
    Ok(())
}

/// Map a rectangle from a group's child space out to the sheet.
fn to_sheet_space(mut rectangle: [f64; 4], groups: &[Group]) -> [f64; 4] {
    for group in groups.iter().rev() {
        let transform = &group.transform;
        let (Some(offset), Some(extent)) = (transform.offset, transform.extent) else {
            continue;
        };
        let child_offset = transform.child_offset.unwrap_or(offset);
        let child_extent = transform.child_extent.unwrap_or(extent);
        let scale_x = if child_extent.0 > 0.0 {
            extent.0 / child_extent.0
        } else {
            1.0
        };
        let scale_y = if child_extent.1 > 0.0 {
            extent.1 / child_extent.1
        } else {
            1.0
        };
        rectangle = [
            offset.0 + (rectangle[0] - child_offset.0) * scale_x,
            offset.1 + (rectangle[1] - child_offset.1) * scale_y,
            rectangle[2] * scale_x,
            rectangle[3] * scale_y,
        ];
    }
    rectangle
}

fn finish_object(
    mut finished: ObjectBuilder,
    anchor: &mut AnchorBuilder,
    groups: &[Group],
    relationships: &Relationships,
    drawing_part: &str,
    context: &mut DrawingContext<'_, impl Read + Seek>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    if finished.hidden {
        return Ok(());
    }
    if !finished.paragraph.is_empty() {
        finished.end_paragraph();
    }
    while finished
        .lines
        .last()
        .is_some_and(|(line, _)| line.is_empty())
    {
        finished.lines.pop();
    }
    // A text box Excel sized to its text can be saved with no extent.
    if finished.has_text()
        && let Some(offset) = finished.transform.offset
    {
        let (mut width, mut height) = finished.transform.extent.unwrap_or((0.0, 0.0));
        let size = finished.font_size();
        if width <= 0.0 {
            width = finished
                .lines
                .iter()
                .map(|(line, _)| {
                    line.iter()
                        .flat_map(|run| {
                            let size = run.font_size.unwrap_or(size);
                            run.text
                                .chars()
                                .map(move |character| size * text_advance_factor(character))
                        })
                        .sum::<f64>()
                })
                .fold(0.0, f64::max)
                + finished.insets[0]
                + finished.insets[2];
        }
        if height <= 0.0 {
            height = finished.lines.len().max(1) as f64 * size * 1.2
                + finished.insets[1]
                + finished.insets[3];
        }
        finished.transform.offset = Some(offset);
        finished.transform.extent = Some((width, height));
    }
    let own = finished.transform.rectangle();
    let sheet_rectangle = own.map(|rectangle| to_sheet_space(rectangle, groups));
    if groups.is_empty() {
        anchor.frame = sheet_rectangle;
    }
    let content = match finished.kind {
        ObjectKind::Picture => {
            let label = if finished.name.is_empty() {
                "picture".to_owned()
            } else {
                format!("picture {}", finished.name)
            };
            let mut loaded = None;
            for relationship in [&finished.svg_relationship, &finished.picture_relationship] {
                if relationship.is_empty() {
                    continue;
                }
                if let Some(part) = relationships.target(relationship, drawing_part) {
                    match context.pictures.load(context.package, &part)? {
                        Ok(picture) => {
                            if picture.href.starts_with("data:image/tiff;") {
                                warnings.push(format!(
                                    "{label}: the embedded TIFF was retained but may be invisible in browsers; use a PNG for a portable preview"
                                ));
                            }
                            loaded = Some(Ok(picture));
                            break;
                        }
                        Err(warning) => {
                            if loaded.is_none() {
                                loaded = Some(Err(warning));
                            }
                        }
                    }
                } else if let Some(target) = relationships.external_target(relationship) {
                    warnings.push(format!("{label}: linked image {target} was not fetched"));
                    if loaded.is_none() {
                        loaded = Some(Err(String::new()));
                    }
                } else if loaded.is_none() {
                    loaded = Some(Err(format!(
                        "{label}: image relationship {relationship} is missing"
                    )));
                }
            }
            match loaded {
                Some(Ok(picture)) => DrawingContent::Picture {
                    picture,
                    crop: finished.crop,
                    outline: finished
                        .stroke_paint
                        .clone()
                        .filter(|paint| *paint != Paint::None)
                        .map(|paint| Stroke {
                            paint,
                            width: finished.stroke_width.unwrap_or(0.75),
                            miter_limit: 10.0,
                            ..Stroke::default()
                        }),
                    effects: finished.image_effects.clone(),
                    opacity: finished.image_opacity,
                },
                Some(Err(warning)) => {
                    if !warning.is_empty() {
                        warnings.push(warning);
                    }
                    DrawingContent::Placeholder(if finished.name.is_empty() {
                        "Picture".into()
                    } else {
                        finished.name.clone()
                    })
                }
                None => return Ok(()),
            }
        }
        ObjectKind::Frame => {
            if finished.chart_relationship.is_empty() {
                let what = if finished.graphic_uri.contains("diagram") {
                    "SmartArt graphic"
                } else {
                    "graphic frame"
                };
                warnings.push(format!(
                    "{what} {} ({}) is not rendered",
                    finished.name, finished.graphic_uri
                ));
                return Ok(());
            }
            if relationships
                .relationship_type(&finished.chart_relationship)
                .is_some_and(|kind| kind.ends_with("/chartEx"))
            {
                warnings.push(format!(
                    "chart {} uses an Excel 2016 chart type (chartex), which is not rendered",
                    finished.name
                ));
                return Ok(());
            }
            let Some(chart_part) = relationships.target(&finished.chart_relationship, drawing_part)
            else {
                warnings.push(format!(
                    "chart relationship {} is missing",
                    finished.chart_relationship
                ));
                return Ok(());
            };
            let Some(chart_xml) = context.package.read_optional(&chart_part)? else {
                warnings.push(format!("chart part {chart_part} is missing"));
                return Ok(());
            };
            DrawingContent::Chart(Box::new(parse_chart(&chart_xml, context.max_events)?))
        }
        ObjectKind::Shape | ObjectKind::Connector => {
            let fill = if finished.kind == ObjectKind::Connector {
                Paint::None
            } else {
                finished.fill.or(finished.style_fill).unwrap_or(Paint::None)
            };
            let stroke_paint = finished
                .stroke_paint
                .or(finished.style_stroke)
                .unwrap_or(Paint::None);
            let font_family = finished
                .font_family
                .unwrap_or_else(|| DEFAULT_SHAPE_FONT.into());
            let font_size = finished.font_size.unwrap_or(11.0);
            let text_fill = finished
                .text_fill
                .or(finished.style_text)
                .unwrap_or_else(|| Paint::solid("#000000"));
            // Each run keeps what its own properties set; the rest is the
            // shape's.
            let lines = finished
                .lines
                .into_iter()
                .map(|(runs, alignment)| {
                    let runs = runs
                        .into_iter()
                        .map(|run| TextRun {
                            text: run.text,
                            font_family: run.font_family.unwrap_or_else(|| font_family.clone()),
                            font_size: run.font_size.unwrap_or(font_size),
                            bold: run.bold.unwrap_or(false),
                            italic: run.italic.unwrap_or(false),
                            fill: run.fill.unwrap_or_else(|| text_fill.clone()),
                            baseline_shift: 0.0,
                            glyph_x_offsets: Vec::new(),
                            target_advance: None,
                            underline: false,
                            line_through: false,
                        })
                        .collect();
                    (runs, alignment)
                })
                .collect();
            DrawingContent::Shape(Box::new(ShapeContent {
                preset: if finished.preset.is_empty() {
                    "rect".into()
                } else {
                    finished.preset
                },
                custom: finished.custom,
                adjust: finished.adjust,
                fill: if finished.unfilled { Paint::None } else { fill },
                stroke: Stroke {
                    paint: stroke_paint,
                    width: finished.stroke_width.unwrap_or(0.75),
                    line_cap: finished.line_cap,
                    dash_array: finished.dash,
                    miter_limit: 10.0,
                    ..Stroke::default()
                },
                font_family,
                font_size,
                bold: finished.bold.unwrap_or(false),
                italic: finished.italic.unwrap_or(false),
                text_fill,
                lines,
                vertical: finished.vertical,
                insets: finished.insets,
                arrows: finished.arrows,
            }))
        }
    };
    anchor.objects.push((
        DrawingObject {
            anchor: DrawingAnchor {
                placement: AnchorPlacement::Absolute {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 0.0,
                },
                frame: None,
            },
            inner: [0.0, 0.0, 1.0, 1.0],
            rotation: finished.transform.rotation,
            flip_horizontal: finished.transform.flip_horizontal,
            flip_vertical: finished.transform.flip_vertical,
            name: finished.name,
            alt_text: finished.alt_text,
            content,
        },
        sheet_rectangle,
    ));
    Ok(())
}

fn finish_anchor(anchor: AnchorBuilder, objects: &mut Vec<DrawingObject>) {
    let placement = match anchor.kind.as_str() {
        "twoCellAnchor" => AnchorPlacement::TwoCell {
            from: anchor.from,
            to: anchor.to,
        },
        "oneCellAnchor" => AnchorPlacement::OneCell {
            from: anchor.from,
            width: anchor.extent.0,
            height: anchor.extent.1,
        },
        _ => AnchorPlacement::Absolute {
            x: anchor.position.0,
            y: anchor.position.1,
            width: anchor.extent.0,
            height: anchor.extent.1,
        },
    };
    let shared = DrawingAnchor {
        placement,
        frame: anchor.frame,
    };
    for (mut object, sheet_rectangle) in anchor.objects {
        if let (Some(frame), Some(rectangle)) = (anchor.frame, sheet_rectangle) {
            let fraction = |value: f64, start: f64, size: f64| {
                if size > 0.0 {
                    (value - start) / size
                } else {
                    0.0
                }
            };
            let span = |value: f64, size: f64| if size > 0.0 { value / size } else { 1.0 };
            object.inner = [
                fraction(rectangle[0], frame[0], frame[2]),
                fraction(rectangle[1], frame[1], frame[3]),
                span(rectangle[2], frame[2]),
                span(rectangle[3], frame[3]),
            ];
        }
        object.anchor = shared.clone();
        objects.push(object);
    }
}

// ------------------------------------------------------- pictures in cells

/// A picture Excel 365 placed in a cell (`Place in cell`, or `IMAGE()`).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum CellImage {
    Local { part: String, alt_text: String },
    Web { address: String },
}

type FlatElement = (String, HashMap<String, String>, String);

fn flat_element(start: &BytesStart<'_>) -> FlatElement {
    let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
    let attributes = start
        .attributes()
        .with_checks(false)
        .flatten()
        .map(|item| {
            (
                String::from_utf8_lossy(local_name(item.key.as_ref())).into_owned(),
                String::from_utf8_lossy(item.value.as_ref()).into_owned(),
            )
        })
        .collect();
    (name, attributes, String::new())
}

/// Elements of a part as (local name, attributes, text), flat and in order.
fn flat_elements(xml: &[u8], max_events: usize, part: &str) -> Result<Vec<FlatElement>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut elements = Vec::<FlatElement>::new();
    let mut open = Vec::<usize>::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "{part} exceeds {max_events} XML events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                elements.push(flat_element(&start));
                open.push(elements.len() - 1);
            }
            Event::Empty(start) => elements.push(flat_element(&start)),
            Event::Text(text) => {
                if let Some(&index) = open.last() {
                    let decoded = text.decode().map_err(|error| {
                        Error::InvalidInput(format!("invalid text in {part}: {error}"))
                    })?;
                    elements[index].2.push_str(&decoded);
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(&index) = open.last() {
                    elements[index]
                        .2
                        .push_str(&decode_xml_reference(&reference, part)?);
                }
            }
            Event::End(_) => {
                open.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(elements)
}

/// Resolve every cell value-metadata index (`<c vm="…">`) that stands for
/// a picture to that picture.
///
/// The chain is `metadata.xml` (value metadata → rich-value block), then
/// `richData/rdrichvalue.xml` (the rich value and its structure), then
/// `richData/richValueRel.xml` and its relationships (the image part), or
/// `richData/rdRichValueWebImage.xml` for an `IMAGE()` web picture.
pub(super) fn parse_cell_images(
    package: &mut ZipPackage<impl Read + Seek>,
    workbook_relationships: &Relationships,
    workbook_part: &str,
    max_events: usize,
) -> Result<HashMap<usize, CellImage>> {
    let part_of = |suffix: &str, default: &str| {
        workbook_relationships
            .ids_of_type(suffix)
            .find_map(|(id, _)| workbook_relationships.target(id, workbook_part))
            .unwrap_or_else(|| default.to_owned())
    };
    let metadata_part = part_of("/sheetMetadata", "xl/metadata.xml");
    let Some(metadata) = package.read_optional(&metadata_part)? else {
        return Ok(HashMap::new());
    };
    let metadata = flat_elements(&metadata, max_events, &metadata_part)?;
    let mut type_names = Vec::new();
    let mut rich_blocks = Vec::<Option<usize>>::new();
    let mut value_blocks = Vec::<Option<(usize, usize)>>::new();
    let mut in_rich_future = false;
    let mut in_values = false;
    for (name, attributes, _) in &metadata {
        match name.as_str() {
            "metadataType" => type_names.push(attributes.get("name").cloned().unwrap_or_default()),
            "futureMetadata" => {
                in_rich_future = attributes
                    .get("name")
                    .is_some_and(|value| value == "XLRICHVALUE");
                in_values = false;
            }
            "valueMetadata" => {
                in_values = true;
                in_rich_future = false;
            }
            "cellMetadata" => {
                in_values = false;
                in_rich_future = false;
            }
            "bk" if in_rich_future => rich_blocks.push(None),
            "bk" if in_values => value_blocks.push(None),
            "rvb" if in_rich_future => {
                if let Some(last) = rich_blocks.last_mut() {
                    *last = attributes.get("i").and_then(|value| value.parse().ok());
                }
            }
            "rc" if in_values => {
                if let Some(last) = value_blocks.last_mut()
                    && last.is_none()
                {
                    let number = |key: &str| {
                        attributes
                            .get(key)
                            .and_then(|value| value.parse::<usize>().ok())
                    };
                    *last = number("t").zip(number("v"));
                }
            }
            _ => {}
        }
    }
    let structures_part = part_of(
        "/rdRichValueStructure",
        "xl/richData/rdrichvaluestructure.xml",
    );
    let mut structures = Vec::<(String, Vec<String>)>::new();
    if let Some(xml) = package.read_optional(&structures_part)? {
        for (name, attributes, _) in flat_elements(&xml, max_events, &structures_part)? {
            match name.as_str() {
                "s" => {
                    structures.push((attributes.get("t").cloned().unwrap_or_default(), Vec::new()))
                }
                "k" => {
                    if let Some(structure) = structures.last_mut() {
                        structure
                            .1
                            .push(attributes.get("n").cloned().unwrap_or_default());
                    }
                }
                _ => {}
            }
        }
    }
    let values_part = part_of("/rdRichValue", "xl/richData/rdrichvalue.xml");
    let mut values = Vec::<(usize, Vec<String>)>::new();
    if let Some(xml) = package.read_optional(&values_part)? {
        for (name, attributes, text) in flat_elements(&xml, max_events, &values_part)? {
            match name.as_str() {
                "rv" => values.push((
                    attributes
                        .get("s")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(0),
                    Vec::new(),
                )),
                "v" => {
                    if let Some(value) = values.last_mut() {
                        value.1.push(text);
                    }
                }
                _ => {}
            }
        }
    }
    let relations_part = part_of("/richValueRel", "xl/richData/richValueRel.xml");
    let mut local_parts = Vec::<Option<String>>::new();
    if let Some(xml) = package.read_optional(&relations_part)? {
        let relationships = package.relationships(&relations_part, max_events)?;
        for (name, attributes, _) in flat_elements(&xml, max_events, &relations_part)? {
            if name == "rel" {
                local_parts.push(
                    attributes
                        .get("id")
                        .and_then(|id| relationships.target(id, &relations_part)),
                );
            }
        }
    }
    let web_part = part_of(
        "/rdRichValueWebImage",
        "xl/richData/rdRichValueWebImage.xml",
    );
    let mut web_addresses = Vec::<Option<String>>::new();
    if let Some(xml) = package.read_optional(&web_part)? {
        let relationships = package.relationships(&web_part, max_events)?;
        for (name, attributes, _) in flat_elements(&xml, max_events, &web_part)? {
            match name.as_str() {
                "webImageSrd" => web_addresses.push(None),
                "address" => {
                    if let Some(last) = web_addresses.last_mut() {
                        *last = attributes
                            .get("id")
                            .and_then(|id| relationships.external_target(id))
                            .map(str::to_owned);
                    }
                }
                _ => {}
            }
        }
    }
    let mut images = HashMap::new();
    for (index, block) in value_blocks.iter().enumerate() {
        let Some((type_index, block_index)) = *block else {
            continue;
        };
        if type_names
            .get(type_index.wrapping_sub(1))
            .map(String::as_str)
            != Some("XLRICHVALUE")
        {
            continue;
        }
        let Some((structure, fields)) = rich_blocks
            .get(block_index)
            .copied()
            .flatten()
            .and_then(|value| values.get(value))
        else {
            continue;
        };
        let Some((kind, keys)) = structures.get(*structure) else {
            continue;
        };
        let field = |key: &str| {
            keys.iter()
                .position(|item| item == key)
                .and_then(|position| fields.get(position))
        };
        let image = match kind.as_str() {
            "_localImage" => field("_rvRel:LocalImageIdentifier")
                .and_then(|value| value.parse::<usize>().ok())
                .and_then(|position| local_parts.get(position).cloned().flatten())
                .map(|part| CellImage::Local {
                    part,
                    alt_text: field("Text").cloned().unwrap_or_default(),
                }),
            "_webimage" => field("WebImageIdentifier")
                .and_then(|value| value.parse::<usize>().ok())
                .and_then(|position| web_addresses.get(position).cloned().flatten())
                .or_else(|| field("Address").cloned())
                .map(|address| CellImage::Web { address }),
            _ => None,
        };
        if let Some(image) = image {
            images.insert(index + 1, image);
        }
    }
    Ok(images)
}

// --------------------------------------------------------------- rendering

/// `translate(c) · rotate(θ) · scale(sx, sy) · translate(−c)`.
fn about_centre(rectangle: [f64; 4], rotation: f64, scale_x: f64, scale_y: f64) -> Matrix {
    let (sin, cos) = rotation.to_radians().sin_cos();
    let (a, b, c, d) = (cos * scale_x, sin * scale_x, -sin * scale_y, cos * scale_y);
    let centre_x = rectangle[0] + rectangle[2] / 2.0;
    let centre_y = rectangle[1] + rectangle[3] / 2.0;
    [
        a,
        b,
        c,
        d,
        centre_x - (a * centre_x + c * centre_y),
        centre_y - (b * centre_x + d * centre_y),
    ]
}

fn rectangle_path(rectangle: [f64; 4]) -> String {
    format!(
        "M {} {} H {} V {} H {} Z",
        fmt(rectangle[0]),
        fmt(rectangle[1]),
        fmt(rectangle[0] + rectangle[2]),
        fmt(rectangle[1] + rectangle[3]),
        fmt(rectangle[0])
    )
}

/// The nodes for one drawing object occupying `rectangle`.
pub(super) fn render_object(
    page: &mut Page,
    object: &DrawingObject,
    rectangle: [f64; 4],
    id: &str,
) -> Vec<Node> {
    let flip = if object.flip_horizontal || object.flip_vertical {
        about_centre(
            rectangle,
            0.0,
            if object.flip_horizontal { -1.0 } else { 1.0 },
            if object.flip_vertical { -1.0 } else { 1.0 },
        )
    } else {
        IDENTITY
    };
    let mut nodes = Vec::new();
    let [x, y, width, height] = rectangle;
    match &object.content {
        DrawingContent::Picture {
            picture,
            crop,
            outline,
            effects,
            opacity,
        } => {
            let mut geometry = rectangle;
            let mut clip_id = None;
            if let Some([left, top, right, bottom]) = *crop {
                let visible_width = 1.0 - left - right;
                let visible_height = 1.0 - top - bottom;
                if visible_width > 1e-4
                    && visible_height > 1e-4
                    && [left, top, right, bottom]
                        .iter()
                        .all(|value| value.is_finite() && value.abs() <= 10.0)
                {
                    geometry = [
                        x - width * left / visible_width,
                        y - height * top / visible_height,
                        width / visible_width,
                        height / visible_height,
                    ];
                    let clip = format!("{id}-crop");
                    page.clips.push(ClipPath {
                        id: clip.clone(),
                        d: rectangle_path(rectangle),
                        transform: IDENTITY,
                        fill_rule: "nonzero".into(),
                        parent_id: None,
                        additional_paths: Vec::new(),
                    });
                    clip_id = Some(clip);
                } else {
                    page.warn(format!(
                        "picture {} crop was ignored: srcRect leaves no visible area",
                        object.name
                    ));
                }
            }
            nodes.push(Node::Image {
                id: id.into(),
                href: picture.href.clone(),
                x: geometry[0],
                y: geometry[1],
                width: geometry[2],
                height: geometry[3],
                transform: flip,
                opacity: *opacity,
                clip_id,
                meta: SourceMeta {
                    kind: picture.kind.into(),
                    source_id: object.name.clone(),
                    alt_text: object.alt_text.clone(),
                    image_effects: effects.clone(),
                    ..SourceMeta::default()
                },
            });
            if let Some(outline) = outline {
                nodes.push(Node::Path {
                    id: format!("{id}-outline"),
                    d: rectangle_path(rectangle),
                    fill_rule: "nonzero".into(),
                    fill: Paint::None,
                    stroke: outline.clone(),
                    transform: flip,
                    clip_id: None,
                    meta: SourceMeta {
                        kind: "drawing-picture-outline".into(),
                        source_id: object.name.clone(),
                        ..SourceMeta::default()
                    },
                });
            }
        }
        DrawingContent::Placeholder(label) => {
            nodes.push(Node::Path {
                id: format!("{id}-placeholder"),
                d: rectangle_path(rectangle),
                fill_rule: "nonzero".into(),
                fill: Paint::solid("#F3F4F6"),
                stroke: Stroke {
                    paint: Paint::solid("#9CA3AF"),
                    width: 1.0,
                    miter_limit: 10.0,
                    dash_array: vec![4.0, 3.0],
                    ..Stroke::default()
                },
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta {
                    kind: "unsupported-image-placeholder".into(),
                    source_id: object.name.clone(),
                    alt_text: object.alt_text.clone(),
                    ..SourceMeta::default()
                },
            });
            nodes.push(Node::Text {
                id: format!("{id}-placeholder-label"),
                x: x + width / 2.0,
                y: y + height / 2.0 + 4.0,
                runs: vec![TextRun {
                    text: format!("{label} (not rendered)"),
                    font_family: "Arial, sans-serif".into(),
                    font_size: height.clamp(6.0, 10.0),
                    fill: Paint::solid("#4B5563"),
                    ..TextRun::default()
                }],
                anchor: TextAnchor::Middle,
                transform: IDENTITY,
                opacity: 1.0,
                stroke: Stroke::default(),
                clip_id: None,
                meta: SourceMeta {
                    kind: "unsupported-image-placeholder".into(),
                    source_id: object.name.clone(),
                    ..SourceMeta::default()
                },
            });
        }
        DrawingContent::Shape(shape) => {
            nodes.push(Node::Path {
                id: id.into(),
                d: shape_outline(shape, x, y, width, height),
                fill_rule: "nonzero".into(),
                fill: place_paint(&shape.fill, x, y, width, height),
                stroke: shape.stroke.clone(),
                transform: flip,
                clip_id: None,
                meta: SourceMeta {
                    kind: "drawing-shape".into(),
                    source_id: object.name.clone(),
                    alt_text: object.alt_text.clone(),
                    ..SourceMeta::default()
                },
            });
            if shape.preset == "line" && shape.arrows.iter().any(|arrow| *arrow) {
                let length = (shape.stroke.width * 3.0).max(4.5);
                let span = width.hypot(height).max(1e-9);
                let (unit_x, unit_y) = (width / span, height / span);
                let mut d = String::new();
                for (index, (tip_x, tip_y, direction)) in
                    [(x, y, -1.0), (x + width, y + height, 1.0)]
                        .into_iter()
                        .enumerate()
                {
                    if !shape.arrows[index] {
                        continue;
                    }
                    let (along_x, along_y) = (unit_x * direction, unit_y * direction);
                    let base_x = tip_x - along_x * length;
                    let base_y = tip_y - along_y * length;
                    let half = length / 2.0;
                    d.push_str(&format!(
                        "M {} {} L {} {} L {} {} Z ",
                        fmt(tip_x),
                        fmt(tip_y),
                        fmt(base_x - along_y * half),
                        fmt(base_y + along_x * half),
                        fmt(base_x + along_y * half),
                        fmt(base_y - along_x * half)
                    ));
                }
                nodes.push(Node::Path {
                    id: format!("{id}-arrowheads"),
                    d: d.trim_end().into(),
                    fill_rule: "nonzero".into(),
                    fill: shape.stroke.paint.clone(),
                    stroke: Stroke::default(),
                    transform: flip,
                    clip_id: None,
                    meta: SourceMeta {
                        kind: "drawing-arrowhead".into(),
                        source_id: object.name.clone(),
                        ..SourceMeta::default()
                    },
                });
            }
            let line_height = shape.font_size * 1.2;
            let text_height = shape.lines.len() as f64 * line_height;
            let inner_top = y + shape.insets[1];
            let inner_height = (height - shape.insets[1] - shape.insets[3]).max(0.0);
            let top = match shape.vertical {
                TextAnchor::Start => inner_top,
                TextAnchor::Middle => inner_top + (inner_height - text_height) / 2.0,
                TextAnchor::End => inner_top + inner_height - text_height,
            };
            for (line_index, (runs, alignment)) in shape.lines.iter().enumerate() {
                if runs.is_empty() {
                    continue;
                }
                let text_x = match alignment {
                    TextAnchor::Start => x + shape.insets[0],
                    TextAnchor::Middle => {
                        x + shape.insets[0] + (width - shape.insets[0] - shape.insets[2]) / 2.0
                    }
                    TextAnchor::End => x + width - shape.insets[2],
                };
                nodes.push(Node::Text {
                    id: format!("{}-text-{}", id, line_index + 1),
                    x: text_x,
                    y: top + line_index as f64 * line_height + shape.font_size,
                    runs: runs.clone(),
                    anchor: *alignment,
                    transform: IDENTITY,
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: None,
                    meta: SourceMeta {
                        kind: "drawing-text".into(),
                        source_id: object.name.clone(),
                        ..SourceMeta::default()
                    },
                });
            }
        }
        DrawingContent::Chart(chart) => {
            nodes.extend(render_chart(chart, x, y, width, height, id));
        }
    }
    if object.rotation.abs() > 1e-9 && !nodes.is_empty() {
        nodes = vec![Node::Group {
            id: format!("{id}-rotation"),
            nodes,
            transform: about_centre(rectangle, object.rotation, 1.0, 1.0),
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta {
                kind: "drawing-rotation".into(),
                source_id: object.name.clone(),
                ..SourceMeta::default()
            },
        }];
    }
    nodes
}

/// A shape's outline: its custom geometry, a rounded rectangle with its own
/// corner adjustment, or its preset. Flips are the caller's transform.
fn shape_outline(shape: &ShapeContent, x: f64, y: f64, width: f64, height: f64) -> String {
    if !shape.custom.is_empty() {
        let mut path = String::new();
        for (command, points) in &shape.custom {
            if *command != 'Z' && points.is_empty() {
                continue;
            }
            if !path.is_empty() {
                path.push(' ');
            }
            path.push(*command);
            for (u, v) in points {
                path.push_str(&format!(" {} {}", fmt(x + u * width), fmt(y + v * height)));
            }
        }
        if !path.is_empty() {
            return path;
        }
    }
    if shape.preset == "roundRect"
        && let Some(adjust) = shape.adjust
    {
        let radius = width.min(height) * adjust.clamp(0.0, 50_000.0) / 100_000.0;
        return rounded_rectangle_path(x, y, width, height, radius);
    }
    shape_path(&shape.preset, x, y, width, height)
}

fn rounded_rectangle_path(x: f64, y: f64, width: f64, height: f64, radius: f64) -> String {
    format!(
        "M {} {} H {} A {r} {r} 0 0 1 {} {} V {} A {r} {r} 0 0 1 {} {} H {} A {r} {r} 0 0 1 {} {} V {} A {r} {r} 0 0 1 {} {} Z",
        fmt(x + radius),
        fmt(y),
        fmt(x + width - radius),
        fmt(x + width),
        fmt(y + radius),
        fmt(y + height - radius),
        fmt(x + width - radius),
        fmt(y + height),
        fmt(x + radius),
        fmt(x),
        fmt(y + height - radius),
        fmt(y + radius),
        fmt(x + radius),
        fmt(y),
        r = fmt(radius),
    )
}

pub(super) fn shape_path(preset: &str, x: f64, y: f64, width: f64, height: f64) -> String {
    match preset {
        "line" => format!(
            "M {} {} L {} {}",
            fmt(x),
            fmt(y),
            fmt(x + width),
            fmt(y + height)
        ),
        "rightBrace" => format!(
            "M {} {} C {} {} {} {} {} {} C {} {} {} {} {} {}",
            fmt(x),
            fmt(y),
            fmt(x + width * 0.7),
            fmt(y),
            fmt(x + width * 0.7),
            fmt(y + height * 0.35),
            fmt(x + width),
            fmt(y + height / 2.0),
            fmt(x + width * 0.7),
            fmt(y + height * 0.65),
            fmt(x + width * 0.7),
            fmt(y + height),
            fmt(x),
            fmt(y + height)
        ),
        "leftBrace" => format!(
            "M {} {} C {} {} {} {} {} {} C {} {} {} {} {} {}",
            fmt(x + width),
            fmt(y),
            fmt(x + width * 0.3),
            fmt(y),
            fmt(x + width * 0.3),
            fmt(y + height * 0.35),
            fmt(x),
            fmt(y + height / 2.0),
            fmt(x + width * 0.3),
            fmt(y + height * 0.65),
            fmt(x + width * 0.3),
            fmt(y + height),
            fmt(x + width),
            fmt(y + height)
        ),
        "ellipse" => format!(
            "M {} {} A {} {} 0 1 0 {} {} A {} {} 0 1 0 {} {} Z",
            fmt(x),
            fmt(y + height / 2.0),
            fmt(width / 2.0),
            fmt(height / 2.0),
            fmt(x + width),
            fmt(y + height / 2.0),
            fmt(width / 2.0),
            fmt(height / 2.0),
            fmt(x),
            fmt(y + height / 2.0)
        ),
        "roundRect" => {
            let radius = width.min(height) * 0.166_67;
            format!(
                "M {} {} H {} A {r} {r} 0 0 1 {} {} V {} A {r} {r} 0 0 1 {} {} H {} A {r} {r} 0 0 1 {} {} V {} A {r} {r} 0 0 1 {} {} Z",
                fmt(x + radius),
                fmt(y),
                fmt(x + width - radius),
                fmt(x + width),
                fmt(y + radius),
                fmt(y + height - radius),
                fmt(x + width - radius),
                fmt(y + height),
                fmt(x + radius),
                fmt(x),
                fmt(y + height - radius),
                fmt(y + radius),
                fmt(x + radius),
                fmt(y),
                r = fmt(radius),
            )
        }
        "triangle" => format!(
            "M {} {} L {} {} H {} Z",
            fmt(x + width / 2.0),
            fmt(y),
            fmt(x + width),
            fmt(y + height),
            fmt(x)
        ),
        "rightArrow" => format!(
            "M {} {} H {} V {} L {} {} L {} {} V {} H {} Z",
            fmt(x),
            fmt(y + height * 0.25),
            fmt(x + width * 0.6),
            fmt(y),
            fmt(x + width),
            fmt(y + height * 0.5),
            fmt(x + width * 0.6),
            fmt(y + height),
            fmt(y + height * 0.75),
            fmt(x),
        ),
        _ => rectangle_path([x, y, width, height]),
    }
}

pub(super) fn fmt(value: f64) -> String {
    let value = if value.abs() < 0.000_005 { 0.0 } else { value };
    format!("{value:.5}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::{about_centre, pixel_size};

    /// Independently constructed 2×1 classic TIFF. The palette follows the
    /// first directory; indices 1 and 255 use all three component planes.
    fn two_color_tiff(orientation: u16, compression: u16) -> Vec<u8> {
        let mut data = b"II*\0\x08\0\0\0".to_vec();
        let fields: [(u16, u16, u32, u32); 10] = [
            (256, 4, 1, 2),
            (257, 4, 1, 1),
            (258, 3, 1, 8),
            (259, 3, 1, compression.into()),
            (262, 3, 1, 3),
            (273, 4, 1, 134 + 1536),
            (274, 3, 1, orientation.into()),
            (278, 4, 1, 1),
            (279, 4, 1, 2),
            (320, 3, 768, 134),
        ];
        data.extend(10u16.to_le_bytes());
        for (tag, kind, length, value) in fields {
            data.extend(tag.to_le_bytes());
            data.extend(kind.to_le_bytes());
            data.extend(length.to_le_bytes());
            data.extend(value.to_le_bytes());
        }
        data.extend(0u32.to_le_bytes());
        for index in 0..768 {
            let value: u16 = match index {
                1 | 513 => 65535,
                511 => 32896,
                _ => 0,
            };
            data.extend(value.to_le_bytes());
        }
        data.extend([1, 255]);
        data
    }

    #[test]
    fn xlsx_palette_tiff_becomes_browser_readable_png() {
        use base64::Engine;
        let picture = super::picture_from_bytes("xl/media/logo.TIF", two_color_tiff(1, 1)).unwrap();
        assert_eq!(picture.pixels, Some((2, 1)));
        assert_eq!(picture.kind, "drawing-image");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(picture.href.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        let image = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!(image.as_raw(), &[255, 0, 255, 0, 128, 0]);
    }

    #[test]
    fn xlsx_keeps_original_tiff_when_layout_is_not_supported() {
        use base64::Engine;
        let mut short = two_color_tiff(1, 1);
        short.pop();
        let mut multiple = two_color_tiff(1, 1);
        multiple[130..134].copy_from_slice(&1700u32.to_le_bytes());
        // Replace the orientation entry with a reduced-resolution, mask,
        // legacy thumbnail or unsupported ICC entry.
        let with_tag = |tag: u16, value: u16| {
            let mut data = two_color_tiff(value, 1);
            data[82..84].copy_from_slice(&tag.to_le_bytes());
            data
        };
        for bytes in [
            short,
            multiple,
            two_color_tiff(6, 1),
            two_color_tiff(1, 5),
            with_tag(254, 1),
            with_tag(254, 4),
            with_tag(255, 2),
            with_tag(34675, 1),
        ] {
            let picture = super::picture_from_bytes("xl/media/logo.tiff", bytes.clone()).unwrap();
            let data = picture
                .href
                .strip_prefix("data:image/tiff;base64,")
                .unwrap();
            assert_eq!(
                base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .unwrap(),
                bytes
            );
        }
    }

    #[test]
    fn rejects_unusable_color_profile_envelopes() {
        let mut profile = [0u8; 152];
        profile[..4].copy_from_slice(&152u32.to_be_bytes());
        profile[12..24].copy_from_slice(b"mntrRGB XYZ ");
        profile[36..40].copy_from_slice(b"acsp");
        profile[131] = 1;
        profile[139] = 144;
        profile[143] = 8;
        assert!(super::rgb_display_profile(&profile));
        for index in [3, 16, 36, 131, 139, 143] {
            let mut invalid = profile;
            invalid[index] ^= 1;
            assert!(!super::rgb_display_profile(&invalid));
        }
    }

    #[test]
    fn reads_pixel_sizes_from_headers() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(7u32.to_be_bytes());
        png.extend(5u32.to_be_bytes());
        assert_eq!(pixel_size(&png), Some((7, 5)));
        assert_eq!(pixel_size(b"GIF89a\x0c\x00\x03\x00"), Some((12, 3)));
        let jpeg = [
            0xff, 0xd8, 0xff, 0xe0, 0x00, 0x04, 0x00, 0x00, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00,
            0x18, 0x00, 0x20, 0x03,
        ];
        assert_eq!(pixel_size(&jpeg), Some((32, 24)));
        assert_eq!(pixel_size(b"not an image"), None);
    }

    #[test]
    fn rotates_and_flips_about_the_centre() {
        let quarter = about_centre([0.0, 0.0, 20.0, 10.0], 90.0, 1.0, 1.0);
        // The centre (10, 5) stays put; (0, 0) goes to (15, -5).
        let apply =
            |m: [f64; 6], x: f64, y: f64| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        let (cx, cy) = apply(quarter, 10.0, 5.0);
        assert!((cx - 10.0).abs() < 1e-9 && (cy - 5.0).abs() < 1e-9);
        let (x, y) = apply(quarter, 0.0, 0.0);
        assert!((x - 15.0).abs() < 1e-9 && (y + 5.0).abs() < 1e-9);
        let mirror = about_centre([0.0, 0.0, 20.0, 10.0], 0.0, -1.0, 1.0);
        let (x, _) = apply(mirror, 0.0, 0.0);
        assert!((x - 20.0).abs() < 1e-9);
    }
}
