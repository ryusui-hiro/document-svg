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

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::error::{Error, Result};
use crate::ir::{
    ClipPath, GradientStop, IDENTITY, ImageColorEffect, LineCap, LineJoin, LinearGradient,
    MaskDefinition, Node, Paint, RadialGradient, Stroke, TextAnchor, TextRun,
    TilingPatternDefinition,
};
use crate::ooxml::chart::{ChartData, ChartTheme, choice_is_drawn, not_drawn, read_chart};
use crate::ooxml::gradient::blended_stops;
use crate::ooxml::line_end::LineEnd;
use crate::ooxml::pptx::embedded::draw_sheet_shape;
use crate::ooxml::pptx::{Theme, line_cap, transformed_drawingml_color};
use crate::ooxml::{
    Relationships, ZipPackage, attribute, color_from_hex, decode_xml_reference, local_name,
    parse_f64, parse_i64, text_advance_factor,
};

mod cell_images;
mod controls;
mod embedded;
mod picture;
mod render;
mod vml;

pub(super) use cell_images::{CellImage, parse_cell_images};
pub(super) use embedded::EmbeddedObjects;
pub(super) use picture::{LoadedPicture, PictureCache, picture_from_bytes};
#[cfg(test)]
use picture::{pixel_size, rgb_display_profile};
use render::about_centre;
pub(super) use render::{rectangle_path, render_object};
pub(super) use vml::legacy_objects;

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
    /// Follow cells that are made `columns` times as wide and `rows` times as
    /// high.
    pub fn stretch(&mut self, columns: f64, rows: f64) {
        let marker = |marker: &mut DrawingMarker| {
            marker.column_offset *= columns;
            marker.row_offset *= rows;
        };
        match &mut self.placement {
            AnchorPlacement::TwoCell { from, to } => {
                marker(from);
                marker(to);
            }
            AnchorPlacement::OneCell {
                from,
                width,
                height,
            } => {
                marker(from);
                *width *= columns;
                *height *= rows;
            }
            AnchorPlacement::Absolute {
                x,
                y,
                width,
                height,
            } => {
                *x *= columns;
                *y *= rows;
                *width *= columns;
                *height *= rows;
            }
        }
        if let Some(frame) = &mut self.frame {
            frame[0] *= columns;
            frame[1] *= rows;
            frame[2] *= columns;
            frame[3] *= rows;
        }
    }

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

/// One drawing command of a `custGeom` path, its points as fractions of the
/// shape's box.
pub(super) type GeometryCommand = (char, Vec<(f64, f64)>);

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ShapeContent {
    pub preset: String,
    /// A `custGeom` outline, drawn in place of the preset when present.
    pub custom: Vec<GeometryCommand>,
    /// `<a:gd fmla="val n">` of the preset, by name.
    pub adjustments: HashMap<String, f64>,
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
    /// `<a:headEnd>` and `<a:tailEnd>` of a line.
    pub line_ends: [Option<LineEnd>; 2],
}

#[derive(Clone, Debug)]
pub(super) enum DrawingContent {
    Picture {
        picture: LoadedPicture,
        /// `<a:srcRect>` as fractions of the picture: left, top, right, bottom.
        crop: Option<[f64; 4]>,
        /// The picture's own border, `<a:ln>` in its `spPr`, drawn around
        /// it, or over its edge where that is raised.
        outline: Option<Box<Stroke>>,
        raised: bool,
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
    /// The element of a shape or connector, for [`DrawingObject::draw`].
    raw: Option<Vec<u8>>,
    /// What it draws, once its place on the sheet is known.
    drawn: Option<Box<Drawn>>,
}

/// A shape as a slide would show it.
#[derive(Clone, Debug)]
struct Drawn {
    nodes: Vec<Node>,
    clips: Vec<ClipPath>,
    masks: Vec<MaskDefinition>,
    patterns: Vec<TilingPatternDefinition>,
}

impl DrawingObject {
    /// Draw a shape or connector whose anchor is `anchor`, as PowerPoint pages
    /// draw theirs. Returns what could not be drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        anchor: [f64; 4],
        theme: &Theme,
        relationships: &Relationships,
        part: &str,
        package: &mut ZipPackage<impl Read + Seek>,
        max_events: usize,
        id_namespace: &str,
    ) -> Result<Vec<String>> {
        let Some(raw) = self.raw.take() else {
            return Ok(Vec::new());
        };
        let place = self.unturned(self.rectangle(anchor));
        let page = draw_sheet_shape(
            &raw,
            place,
            (self.rotation, self.flip_horizontal, self.flip_vertical),
            theme,
            relationships,
            part,
            package,
            max_events,
            id_namespace,
        )?;
        let Some(page) = page else {
            return Ok(Vec::new());
        };
        self.drawn = Some(Box::new(Drawn {
            nodes: page.nodes,
            clips: page.clips,
            masks: page.masks,
            patterns: page.patterns,
        }));
        Ok(page.warnings)
    }

    /// The box of the object before it is turned. The cells of an anchor are
    /// those the object covers, so that one turned by about 90 degrees has its
    /// width and height the other way round.
    fn unturned(&self, [x, y, width, height]: [f64; 4]) -> [f64; 4] {
        let angle = self.rotation.rem_euclid(180.0);
        let by_cells = matches!(self.anchor.placement, AnchorPlacement::TwoCell { .. });
        let alone = self.inner == [0.0, 0.0, 1.0, 1.0];
        if by_cells && alone && (45.0..135.0).contains(&angle) {
            let (centre_x, centre_y) = (x + width / 2.0, y + height / 2.0);
            [
                centre_x - height / 2.0,
                centre_y - width / 2.0,
                height,
                width,
            ]
        } else {
            [x, y, width, height]
        }
    }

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
        let DrawingContent::Shape(shape) = &self.content else {
            return false;
        };
        let line = ["line", "bentConnector", "curvedConnector"];
        line.iter().any(|name| shape.preset.starts_with(name))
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
    /// Whether it turns or mirrors what it is of.
    fn turns(&self) -> bool {
        self.rotation.abs() > 1e-9 || self.flip_horizontal || self.flip_vertical
    }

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
    raw: Option<Vec<u8>>,
    /// A picture in another shape than a rectangle, with an effect, a fill of
    /// its own or a camera that looks at it from the side.
    styled: bool,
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
    adjustments: HashMap<String, f64>,
    dash: Vec<f64>,
    line_cap: LineCap,
    /// Round unless the file says otherwise.
    line_join: LineJoin,
    /// `<a:scene3d>`, and an `<a:sp3d>` whose edges are raised or have a
    /// contour.
    lit: bool,
    raised: bool,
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
    line_ends: [Option<LineEnd>; 2],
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
            raw: None,
            styled: false,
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
            adjustments: HashMap::new(),
            dash: Vec::new(),
            line_cap: LineCap::Butt,
            line_join: LineJoin::Round,
            lit: false,
            raised: false,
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
            line_ends: [None, None],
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
    /// Where its own fill stands in the file, for the shapes that ask for it
    /// with `a:grpFill`.
    fill: Option<(usize, usize)>,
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
    pub shape_theme: &'a Theme,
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

/// The shape `raw` with the fill of the nearest group that has one of its own
/// in place of `a:grpFill`.
fn with_group_fill(raw: &[u8], xml: &[u8], groups: &[Group]) -> Vec<u8> {
    let fill = groups
        .iter()
        .rev()
        .find_map(|group| group.fill)
        .and_then(|(from, to)| xml.get(from..to));
    let place = raw
        .windows(9)
        .position(|bytes| bytes == b":grpFill/")
        .and_then(|at| {
            let from = raw[..at].iter().rposition(|byte| *byte == b'<')?;
            let to = at + raw[at..].iter().position(|byte| *byte == b'>')? + 1;
            Some((from, to))
        });
    match (fill, place) {
        (Some(fill), Some((from, to))) => [&raw[..from], fill, &raw[to..]].concat(),
        _ => raw.to_vec(),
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
    let mut raw_start = None::<usize>;
    let mut group_fill = None::<usize>;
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
        let from = reader.buffer_position() as usize;
        let event = reader.read_event_into(&mut buffer)?;
        let to = reader.buffer_position() as usize;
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
                            state.branch_active = state.parent_active
                                && !state.selected
                                && choice_is_drawn(
                                    xml,
                                    to,
                                    relationships,
                                    drawing_part,
                                    context.package,
                                );
                            state.selected |= state.branch_active;
                            if state.parent_active && !state.branch_active {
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
                    "solidFill" | "gradFill" | "blipFill" | "pattFill"
                        if active
                            && object.is_none()
                            && stack.last().is_some_and(|parent| parent == "grpSpPr") =>
                    {
                        group_fill = Some(from);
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
                if active && matches!(name.as_str(), "sp" | "cxnSp" | "pic") {
                    raw_start = Some(from);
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
                } else if name == "noFill"
                    && object.is_none()
                    && stack.last().is_some_and(|parent| parent == "grpSpPr")
                {
                    if let Some(group) = groups.last_mut() {
                        group.fill = Some((from, to));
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
                    "solidFill" | "gradFill" | "blipFill" | "pattFill"
                        if object.is_none()
                            && stack.last().is_some_and(|parent| parent == "grpSpPr") =>
                    {
                        if let Some(group) = groups.last_mut() {
                            group.fill = group_fill.take().map(|from| (from, to));
                        }
                    }
                    "sp" | "cxnSp" | "pic" if raw_start.is_some() && object.is_some() => {
                        if let (Some(start), Some(object)) = (raw_start.take(), object.as_mut()) {
                            object.raw = xml
                                .get(start..to)
                                .map(|raw| with_group_fill(raw, xml, &groups));
                        }
                    }
                    _ => {}
                }
                match name.as_str() {
                    "AlternateContent" | "Choice" => {}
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
    // Office keeps the fill and the line that a shape does not show beside it.
    if stack
        .iter()
        .any(|item| matches!(item.as_str(), "hiddenFill" | "hiddenLine" | "hiddenEffects"))
    {
        return;
    }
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
    if object.kind == ObjectKind::Picture {
        object.styled |= match parent {
            "spPr" => match name {
                "prstGeom" => attribute(start, b"prst").is_some_and(|preset| preset != "rect"),
                "custGeom" | "solidFill" | "gradFill" | "pattFill" => true,
                _ => false,
            },
            "effectLst" => true,
            "scene3d" => {
                name == "camera"
                    && attribute(start, b"prst").is_some_and(|preset| preset != "orthographicFront")
            }
            "camera" => name == "rot",
            _ => false,
        };
    }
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
            object.preset = match attribute(start, b"prst") {
                Some(preset) if preset == "straightConnector1" => "line".into(),
                Some(preset) => preset,
                None => "rect".into(),
            };
        }
        "custGeom" if parent == "spPr" && object.preset.is_empty() => {
            object.preset = "rect".into();
        }
        "gd" if stack.iter().any(|item| item == "prstGeom") => {
            let name = attribute(start, b"name").unwrap_or_default();
            if let Some(value) = attribute(start, b"fmla")
                .and_then(|formula| formula.strip_prefix("val ").map(str::to_owned))
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|value| value.is_finite() && object.adjustments.len() < 64)
            {
                object.adjustments.insert(name, value);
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
            object.line_cap = attribute(start, b"cap").map_or(LineCap::Butt, |cap| line_cap(&cap));
        }
        "miter" if parent == "ln" => object.line_join = LineJoin::Miter,
        "bevel" if parent == "ln" => object.line_join = LineJoin::Bevel,
        "scene3d" if parent == "spPr" => object.lit = true,
        "bevelT" | "bevelB" | "contourClr" if parent == "sp3d" => object.raised = true,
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
            object.line_ends[usize::from(name == "tailEnd")] = LineEnd::read(
                attribute(start, b"type"),
                attribute(start, b"w"),
                attribute(start, b"len"),
            );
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
        "biLevel" if stack.iter().any(|item| item == "blip") => {
            object.image_effects.push(ImageColorEffect::Threshold {
                level: parse_f64(attribute(start, b"thresh"), 50_000.0) / 100_000.0,
            });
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
            stops: blended_stops(gradient.stops),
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
        stops: blended_stops(gradient.stops),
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
                if groups.is_empty()
                    && let Some(anchor) = anchor.as_mut()
                {
                    // As for a shape, the cells are those that a group covers
                    // once it is turned.
                    let on_its_side =
                        (45.0..135.0).contains(&group.transform.rotation.rem_euclid(180.0));
                    anchor.frame = group.transform.rectangle().map(|[x, y, width, height]| {
                        if on_its_side && anchor.kind == "twoCellAnchor" {
                            let (x, y) = (x + width / 2.0, y + height / 2.0);
                            [x - height / 2.0, y - width / 2.0, height, width]
                        } else {
                            [x, y, width, height]
                        }
                    });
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

/// Turn and mirror a rectangle on the sheet with the groups that it is in, the
/// innermost first, and add to `own` what that turns and mirrors it itself.
fn turn_with_groups(
    [x, y, width, height]: [f64; 4],
    groups: &[Group],
    own: &mut Transform,
) -> [f64; 4] {
    let mut centre = (x + width / 2.0, y + height / 2.0);
    for (index, group) in groups.iter().enumerate().rev() {
        let turn = &group.transform;
        if !turn.turns() {
            continue;
        }
        let Some(of_group) = turn.rectangle() else {
            continue;
        };
        let of_group = to_sheet_space(of_group, &groups[..index]);
        let scale = |flip: bool| if flip { -1.0 } else { 1.0 };
        let matrix = about_centre(
            of_group,
            turn.rotation,
            scale(turn.flip_horizontal),
            scale(turn.flip_vertical),
        );
        centre = crate::ir::transform_point(matrix, centre.0, centre.1);
        // Seen in a mirror, a turn goes the other way round.
        if turn.flip_horizontal != turn.flip_vertical {
            own.rotation = -own.rotation;
        }
        own.rotation += turn.rotation;
        own.flip_horizontal ^= turn.flip_horizontal;
        own.flip_vertical ^= turn.flip_vertical;
    }
    [
        centre.0 - width / 2.0,
        centre.1 - height / 2.0,
        width,
        height,
    ]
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
        if finished.transform.extent != Some((width, height)) {
            // Drawn as wide as its text: a slide would wrap it.
            finished.raw = None;
        }
        finished.transform.offset = Some(offset);
        finished.transform.extent = Some((width, height));
    }
    let own = finished.transform.rectangle();
    let sheet_rectangle = own.map(|rectangle| {
        let rectangle = to_sheet_space(rectangle, groups);
        turn_with_groups(rectangle, groups, &mut finished.transform)
    });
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
                        .map(|paint| {
                            Box::new(Stroke {
                                paint,
                                width: finished.stroke_width.unwrap_or(0.75),
                                line_cap: finished.line_cap,
                                line_join: finished.line_join,
                                miter_limit: 10.0,
                                ..Stroke::default()
                            })
                        }),
                    raised: finished.lit && finished.raised,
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
            if let Some(reason) = not_drawn(&chart_xml) {
                warnings.push(format!("chart {} {reason}", finished.name));
                return Ok(());
            }
            let chart = read_chart(
                &chart_part,
                &chart_xml,
                &ChartTheme::of(context.shape_theme, true, 10.0),
                context.package,
                context.max_events,
            )?;
            warnings.extend(chart.warning());
            DrawingContent::Chart(Box::new(chart))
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
                            ..TextRun::default()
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
                adjustments: finished.adjustments,
                fill: if finished.unfilled { Paint::None } else { fill },
                stroke: Stroke {
                    paint: stroke_paint,
                    width: finished.stroke_width.unwrap_or(0.75),
                    line_cap: finished.line_cap,
                    line_join: finished.line_join,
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
                line_ends: finished.line_ends,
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
            // A plain picture needs no more than its place.
            raw: finished.raw.filter(|_| {
                finished.kind != ObjectKind::Picture
                    || finished.styled && matches!(content, DrawingContent::Picture { .. })
            }),
            content,
            drawn: None,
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
