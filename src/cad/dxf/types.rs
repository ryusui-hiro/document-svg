//! Data structures representing parsed DXF elements and drawing hierarchy.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use super::plot_style::PlotTable;
use super::shape_file::ShapeFile;

/// The color (and line type) name of an entity that takes the one of the
/// block reference it is drawn through.
///
/// Every other color is written `#rrggbb`. Plot styles go by the number of
/// a color, so its number follows (`#ff0000@10`) where the color alone would
/// stand for a lower one, and `@0` marks a color given in full that looks
/// like a numbered one.
pub const BY_BLOCK: &str = "BYBLOCK";
/// The line weight of an entity that takes the one of its block reference.
pub const LINE_WEIGHT_BY_BLOCK: f64 = -2.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: String,
    pub color_hex: String,
    pub linetype: String,
    pub is_off: bool,
    pub is_frozen: bool,
    /// Drawn on the screen but never printed (group 290 is 0).
    pub is_not_plotted: bool,
    pub line_weight: Option<f64>,
}

impl Default for Layer {
    fn default() -> Self {
        Self {
            name: "0".into(),
            color_hex: "#000000".into(),
            linetype: "CONTINUOUS".into(),
            is_off: false,
            is_frozen: false,
            is_not_plotted: false,
            line_weight: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LineType {
    pub name: String,
    pub description: String,
    /// Positive values: dash lengths. Negative values: space lengths. Zero: dot.
    pub pattern: Vec<f64>,
    /// The text and the shapes a complex line type repeats along the line,
    /// each at the end of the pattern element it belongs to.
    pub symbols: Vec<LineTypeSymbol>,
}

/// One text or shape of a complex line type, in the units of its pattern.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineTypeSymbol {
    /// The index in [`LineType::pattern`] of the element it follows.
    pub element: usize,
    /// The letters, for a text such as the `GAS` of a gas main.
    pub text: Option<String>,
    /// The number of the shape in its shape file, for a shape.
    pub shape: i32,
    /// The handle of the text style that names the font or the shape file.
    pub style: String,
    pub scale: f64,
    pub rotation_deg: f64,
    /// The rotation is measured from the X axis, not from the line.
    pub absolute_rotation: bool,
    pub offset: (f64, f64),
}

/// A record of the STYLE table: the font of a text.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub name: String,
    pub handle: String,
    /// The font file, such as `txt.shx` or `msgothic.ttc`.
    pub font: String,
    /// The second font file, which draws the Japanese, Chinese or Korean
    /// characters of a shape font.
    pub big_font: String,
    /// The name of the TrueType family, where the file gives it.
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    pub width_factor: f64,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            name: String::new(),
            handle: String::new(),
            font: String::new(),
            big_font: String::new(),
            family: String::new(),
            bold: false,
            italic: false,
            width_factor: 1.0,
        }
    }
}

/// How one TEXT entity is set, beside its height and its place.
#[derive(Clone, Debug, PartialEq)]
pub struct TextFormat {
    pub style: String,
    /// Letter width against the font's own (group 41).
    pub width_factor: f64,
    pub oblique_deg: f64,
    pub backward: bool,
    pub upside_down: bool,
    /// The distance between the two points of an "Aligned" or "Fit" text,
    /// which its letters are stretched over.
    pub span: Option<f64>,
}

impl Default for TextFormat {
    fn default() -> Self {
        Self {
            style: String::new(),
            width_factor: 1.0,
            oblique_deg: 0.0,
            backward: false,
            upside_down: false,
            span: None,
        }
    }
}

/// The box behind or around an MTEXT or the text of a multileader.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextBox {
    /// The color it is filled with; that of the paper hides what is below.
    pub fill: Option<String>,
    pub has_frame: bool,
    /// From the letters to the edge of the box, in drawing units.
    pub margin: f64,
}

/// One family of parallel lines of a hatch pattern, in drawing units with
/// the scale and the angle of the hatch applied, as the file stores them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HatchLine {
    pub angle_deg: f64,
    pub base: (f64, f64),
    /// From one line of the family to the next.
    pub offset: (f64, f64),
    /// As [`LineType::pattern`]; empty for a continuous line.
    pub dashes: Vec<f64>,
}

/// The gradient fill of a hatch.
#[derive(Clone, Debug, PartialEq)]
pub struct HatchGradient {
    pub name: String,
    pub angle_deg: f64,
    pub colors: Vec<String>,
}

/// A viewport of a paper space sheet: a window onto model space.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Viewport {
    pub center: (f64, f64),
    pub width: f64,
    pub height: f64,
    /// The model space point at the middle of the window.
    pub view_center: (f64, f64),
    /// How much of model space the window is high.
    pub view_height: f64,
    pub twist_deg: f64,
    /// The handles of the layers this window does not show.
    pub frozen_layers: Vec<String>,
    /// Looks at the drawing from another side than from above.
    pub is_tilted: bool,
}

/// One paper space sheet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub name: String,
    pub tab_order: i32,
    /// The paper in drawing units, `[x0, y0, x1, y1]`.
    pub limits: Option<[f64; 4]>,
    /// The paper is measured in inches, not in millimetres.
    pub inches: bool,
    /// The plot style table it is printed with, unless it is printed as it
    /// is drawn.
    pub plot_style: Option<String>,
    pub entities: Vec<Entity>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LwVertex {
    pub x: f64,
    pub y: f64,
    pub bulge: f64,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
pub enum HatchBoundary {
    Polyline {
        vertices: Vec<LwVertex>,
        is_closed: bool,
    },
    Edges(Vec<Entity>),
}

/// The rectangular grid on a DXF INSERT. An omitted grid is one instance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InsertGrid {
    pub columns: u16,
    pub rows: u16,
    pub column_spacing: f64,
    pub row_spacing: f64,
}

impl Default for InsertGrid {
    fn default() -> Self {
        Self {
            columns: 1,
            rows: 1,
            column_spacing: 0.0,
            row_spacing: 0.0,
        }
    }
}

impl InsertGrid {
    pub fn column_count(self) -> u16 {
        if self.column_spacing == 0.0 {
            1
        } else {
            self.columns.max(1)
        }
    }

    pub fn row_count(self) -> u16 {
        if self.row_spacing == 0.0 {
            1
        } else {
            self.rows.max(1)
        }
    }

    /// Grid spacing rotates with the insertion axes but is not block-scaled.
    pub fn offset(self, column: u16, row: u16, cos: f64, sin: f64) -> (f64, f64) {
        let x = f64::from(column) * self.column_spacing;
        let y = f64::from(row) * self.row_spacing;
        (x * cos - y * sin, x * sin + y * cos)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Entity {
    Line {
        start: (f64, f64),
        end: (f64, f64),
        layer: String,
        color: Option<String>,
        line_weight: Option<f64>,
        linetype: Option<String>,
        /// The line type scale of this entity (group 48).
        linetype_scale: f64,
    },
    Point {
        pt: (f64, f64),
        layer: String,
        color: Option<String>,
    },
    Circle {
        center: (f64, f64),
        radius: f64,
        layer: String,
        color: Option<String>,
        line_weight: Option<f64>,
        linetype: Option<String>,
        /// The line type scale of this entity (group 48).
        linetype_scale: f64,
    },
    Arc {
        center: (f64, f64),
        radius: f64,
        start_deg: f64,
        end_deg: f64,
        layer: String,
        color: Option<String>,
        line_weight: Option<f64>,
        linetype: Option<String>,
        /// The line type scale of this entity (group 48).
        linetype_scale: f64,
    },
    Ellipse {
        center: (f64, f64),
        major_axis: (f64, f64),
        axis_ratio: f64,
        start_param: f64,
        end_param: f64,
        layer: String,
        color: Option<String>,
        line_weight: Option<f64>,
        linetype: Option<String>,
        /// The line type scale of this entity (group 48).
        linetype_scale: f64,
    },
    LwPolyline {
        vertices: Vec<LwVertex>,
        is_closed: bool,
        layer: String,
        color: Option<String>,
        line_weight: Option<f64>,
        linetype: Option<String>,
        /// The line type scale of this entity (group 48).
        linetype_scale: f64,
        /// The start and the end width of each segment, in drawing units;
        /// empty for a polyline drawn as a plain line.
        widths: Vec<(f64, f64)>,
        /// The line type runs through the corners instead of starting anew
        /// at each one.
        continuous_linetype: bool,
    },
    Spline {
        degree: usize,
        control_points: Vec<(f64, f64)>,
        knots: Vec<f64>,
        is_closed: bool,
        layer: String,
        color: Option<String>,
        line_weight: Option<f64>,
        linetype: Option<String>,
        linetype_scale: f64,
        /// One for each control point; empty when they all weigh the same.
        weights: Vec<f64>,
        /// The points the curve goes through, where the file gives them.
        fit_points: Vec<(f64, f64)>,
    },
    Solid {
        points: [(f64, f64); 4],
        layer: String,
        color: Option<String>,
    },
    Text {
        text: String,
        insert: (f64, f64),
        height: f64,
        rotation_deg: f64,
        layer: String,
        color: Option<String>,
        h_align: u8,
        v_align: u8,
        format: TextFormat,
        line_weight: Option<f64>,
    },
    MText {
        text: String,
        insert: (f64, f64),
        height: f64,
        rotation_deg: f64,
        layer: String,
        color: Option<String>,
        attachment: u8,
        style: String,
        /// The width the lines are broken at; 0 when they are not.
        width: f64,
        /// The line distance against the usual one (group 44).
        line_spacing: f64,
        text_box: Option<TextBox>,
        line_weight: Option<f64>,
    },
    Insert {
        block_name: String,
        insert: (f64, f64),
        scale: (f64, f64),
        rotation_deg: f64,
        grid: InsertGrid,
        layer: String,
        color: Option<String>,
        line_weight: Option<f64>,
        linetype: Option<String>,
        /// The handle of its extension dictionary, by which
        /// [`DxfDocument::block_clips`] knows what is cut away.
        dictionary: Option<String>,
    },
    Hatch {
        boundaries: Vec<HatchBoundary>,
        is_solid: bool,
        pattern_name: String,
        layer: String,
        color: Option<String>,
        /// The lines of the pattern; empty for a solid fill.
        lines: Vec<HatchLine>,
        /// 0 fills every other area, 1 only the outermost, 2 everything.
        style: u8,
        gradient: Option<HatchGradient>,
    },
    Dimension {
        block_name: Option<String>,
        text: String,
        insert: (f64, f64),
        layer: String,
        color: Option<String>,
    },
    Leader {
        vertices: Vec<(f64, f64)>,
        layer: String,
        color: Option<String>,
        line_weight: Option<f64>,
        linetype: Option<String>,
    },
    /// A 3DFACE: its edges, in order, without those marked invisible.
    Face {
        points: [(f64, f64); 4],
        visible: [bool; 4],
        layer: String,
        color: Option<String>,
    },
    /// An area that hides what is drawn below it.
    Wipeout {
        vertices: Vec<(f64, f64)>,
        layer: String,
        color: Option<String>,
    },
    /// A picture kept in a file of its own.
    Image {
        /// The key of its file in [`DxfDocument::pictures`].
        definition: String,
        insert: (f64, f64),
        /// One pixel to the right, and one up.
        u: (f64, f64),
        v: (f64, f64),
        /// In pixels.
        size: (f64, f64),
        /// What is shown of it, in drawing units.
        outline: Vec<(f64, f64)>,
        /// The outline cuts a hole instead.
        is_inverted: bool,
        opacity: f64,
        layer: String,
        color: Option<String>,
        line_weight: Option<f64>,
    },
    /// The lines, arrowheads and texts of an entity that explains the
    /// drawing and is no part of its outlines: a leader, a multileader, a
    /// geometric tolerance.
    Annotation {
        kind: &'static str,
        parts: Vec<Entity>,
        layer: String,
    },
    /// A window of a paper space sheet onto model space.
    Viewport { window: Viewport, layer: String },
    /// A RAY, or an XLINE, which goes on in both directions.
    Ray {
        start: (f64, f64),
        direction: (f64, f64),
        both_ways: bool,
        layer: String,
        color: Option<String>,
        line_weight: Option<f64>,
        linetype: Option<String>,
    },
}

impl Entity {
    #[must_use]
    pub fn layer(&self) -> &str {
        match self {
            Self::Line { layer, .. }
            | Self::Point { layer, .. }
            | Self::Circle { layer, .. }
            | Self::Arc { layer, .. }
            | Self::Ellipse { layer, .. }
            | Self::LwPolyline { layer, .. }
            | Self::Spline { layer, .. }
            | Self::Solid { layer, .. }
            | Self::Text { layer, .. }
            | Self::MText { layer, .. }
            | Self::Insert { layer, .. }
            | Self::Hatch { layer, .. }
            | Self::Dimension { layer, .. }
            | Self::Leader { layer, .. }
            | Self::Face { layer, .. }
            | Self::Wipeout { layer, .. }
            | Self::Image { layer, .. }
            | Self::Annotation { layer, .. }
            | Self::Viewport { layer, .. }
            | Self::Ray { layer, .. } => layer.as_str(),
        }
    }

    pub(super) fn layer_mut(&mut self) -> &mut String {
        match self {
            Self::Line { layer, .. }
            | Self::Point { layer, .. }
            | Self::Circle { layer, .. }
            | Self::Arc { layer, .. }
            | Self::Ellipse { layer, .. }
            | Self::LwPolyline { layer, .. }
            | Self::Spline { layer, .. }
            | Self::Solid { layer, .. }
            | Self::Text { layer, .. }
            | Self::MText { layer, .. }
            | Self::Insert { layer, .. }
            | Self::Hatch { layer, .. }
            | Self::Dimension { layer, .. }
            | Self::Leader { layer, .. }
            | Self::Face { layer, .. }
            | Self::Wipeout { layer, .. }
            | Self::Image { layer, .. }
            | Self::Annotation { layer, .. }
            | Self::Viewport { layer, .. }
            | Self::Ray { layer, .. } => layer,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub name: String,
    pub base_point: (f64, f64),
    pub entities: Vec<Entity>,
    /// The file an external reference is kept in, until it has been read.
    pub external_path: Option<String>,
    /// An external reference that is not taken along when the drawing is
    /// itself referenced.
    pub is_overlay: bool,
}

/// What is shown of a block reference (XCLIP), in the units of the block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlockClip {
    pub outline: Vec<(f64, f64)>,
}

/// The file of a picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PictureFile {
    pub path: String,
    /// The picture as a data URI, once the file has been read.
    pub href: Option<Arc<str>>,
}

#[derive(Clone, Debug)]
pub struct DxfDocument {
    pub layers: HashMap<String, Layer>,
    pub linetypes: HashMap<String, LineType>,
    pub blocks: HashMap<String, Block>,
    pub entities: Vec<Entity>,
    pub ext_min: Option<(f64, f64)>,
    pub ext_max: Option<(f64, f64)>,
    pub ins_units: u16,
    /// `$LTSCALE`: what every line type pattern is multiplied by.
    pub linetype_scale: f64,
    /// `$PSLTSCALE`: patterns keep their length on paper in every viewport.
    pub paper_linetype_scaling: bool,
    /// `$PDMODE` and `$PDSIZE`: how a POINT is shown.
    pub point_mode: i32,
    pub point_size: f64,
    /// Text styles by upper-case name.
    pub text_styles: HashMap<String, TextStyle>,
    /// Layer names by handle.
    pub layer_handles: HashMap<String, String>,
    /// The longer side of the paper model space is plotted on, in
    /// millimetres, where the file names a plotter.
    pub plot_paper: Option<f64>,
    /// The plot style table model space is printed with.
    pub plot_style: Option<String>,
    /// The plot style tables the drawing is printed with, by name; `None`
    /// for one that is not known. They are files of their own.
    pub plot_tables: BTreeMap<String, Option<PlotTable>>,
    /// Picture files, by the handle of their definition.
    pub pictures: HashMap<String, PictureFile>,
    /// The shape fonts that were found, by the lower-case name of their
    /// file without its ending.
    pub shape_files: HashMap<String, Arc<ShapeFile>>,
    /// The code page of the drawing, which the numbers of a big font follow.
    pub code_page: Option<&'static encoding_rs::Encoding>,
    /// Clipped block references, by the handle of their dictionary.
    pub block_clips: HashMap<String, BlockClip>,
    /// Pictures, and areas that hide what is below, are printed with a
    /// line around them.
    pub image_frames: bool,
    pub wipeout_frames: bool,
    /// Paper space sheets, in the order of their tabs.
    pub layouts: Vec<Layout>,
    /// Entities that are not drawn, by type, with how many there are.
    pub not_drawn: BTreeMap<String, usize>,
    /// The shapes in use: the block that stands for each, its upper-case
    /// name and how often it is used.
    pub shapes: BTreeMap<String, (String, usize)>,
}

impl Default for DxfDocument {
    fn default() -> Self {
        Self {
            layers: HashMap::new(),
            linetypes: HashMap::new(),
            blocks: HashMap::new(),
            entities: Vec::new(),
            ext_min: None,
            ext_max: None,
            ins_units: 0,
            linetype_scale: 1.0,
            paper_linetype_scaling: true,
            point_mode: 0,
            point_size: 0.0,
            text_styles: HashMap::new(),
            layer_handles: HashMap::new(),
            plot_paper: None,
            plot_style: None,
            plot_tables: BTreeMap::new(),
            pictures: HashMap::new(),
            shape_files: HashMap::new(),
            code_page: None,
            block_clips: HashMap::new(),
            image_frames: true,
            wipeout_frames: false,
            layouts: Vec::new(),
            not_drawn: BTreeMap::new(),
            shapes: BTreeMap::new(),
        }
    }
}

impl DxfDocument {
    /// Finds a layer by name, ignoring ASCII case according to DXF specification.
    #[must_use]
    pub fn find_layer(&self, name: &str) -> Option<&Layer> {
        if let Some(l) = self.layers.get(name) {
            return Some(l);
        }
        let lower = name.to_ascii_lowercase();
        self.layers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&lower))
            .map(|(_, v)| v)
    }

    /// Finds a block by name, ignoring ASCII case.
    #[must_use]
    pub fn find_block(&self, name: &str) -> Option<&Block> {
        if let Some(b) = self.blocks.get(name) {
            return Some(b);
        }
        let lower = name.to_ascii_lowercase();
        self.blocks
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&lower))
            .map(|(_, v)| v)
    }

    /// Finds a linetype by name, ignoring ASCII case.
    #[must_use]
    pub fn find_linetype(&self, name: &str) -> Option<&LineType> {
        if let Some(lt) = self.linetypes.get(name) {
            return Some(lt);
        }
        let lower = name.to_ascii_lowercase();
        self.linetypes
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&lower))
            .map(|(_, v)| v)
    }
}
