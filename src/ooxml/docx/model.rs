//! What the Word reader keeps of a document until it is laid out.

use std::collections::{HashMap, HashSet};

use quick_xml::events::BytesStart;

use super::background::Background;
use super::equation::Equation;
use super::run::Run;
use super::styles::{ParagraphStyle, Shading, TableStyle, apply_cell_margin};
use super::{DEFAULT_PAGE_HEIGHT, DEFAULT_PAGE_WIDTH, MAX_PAGE_POINTS};
use crate::ir::{
    ClipPath, IDENTITY, MaskDefinition, Matrix, Node, TextAnchor, TilingPatternDefinition,
};
use crate::ooxml::{attribute, color_from_hex, parse_f64};

/// Stands in a paragraph's text for the picture, chart or shape whose turn it
/// is in [`Paragraph::objects`].
pub(super) const OBJECT: char = '\u{11}';
/// `<w:br w:type="page">` and `<w:br w:type="column">` in the text.
pub(super) const PAGE_BREAK: char = '\u{5}';
pub(super) const COLUMN_BREAK: char = '\u{6}';
/// Stand in the text for a line break with `w:clear`: the text goes on below
/// the floating objects beside it, all of them or those on one side.
pub(super) const CLEAR_BREAK: char = '\u{15}';
pub(super) const CLEAR_LEFT_BREAK: char = '\u{16}';
pub(super) const CLEAR_RIGHT_BREAK: char = '\u{17}';

#[derive(Clone, Debug)]
pub(super) struct PageSetup {
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) margin_top: f64,
    pub(super) margin_right: f64,
    pub(super) margin_bottom: f64,
    pub(super) margin_left: f64,
    /// `w:header` and `w:footer` of `<w:pgMar>`: how far the header and the
    /// footer stand from the edge of the page.
    pub(super) header: f64,
    pub(super) footer: f64,
    /// A negative top or bottom margin, which a tall header or footer does
    /// not push further into the page.
    pub(super) fixed_top: bool,
    pub(super) fixed_bottom: bool,
    /// `<w:textDirection>` of the section: `tbRl` is Japanese or Chinese
    /// vertical writing, set in columns read top to bottom and right to left;
    /// `lrTbV` is horizontal with East Asian characters turned.
    pub(super) flow: TextFlow,
    /// `w:linePitch` of a `<w:docGrid>` that has lines, in points: the lines
    /// of the body stand on that grid, as Japanese documents have it.
    pub(super) line_grid: Option<f64>,
    /// `<w:docGrid w:type="snapToChars">`, whose lines hold in table cells
    /// too.
    pub(super) grid_in_cells: bool,
    /// `w:charSpace` of a `<w:docGrid>` that has characters: points added to
    /// each full-width character.
    pub(super) character_space: f64,
    /// Whether the `<w:docGrid>` has characters.
    pub(super) character_grid: bool,
    pub(super) columns: Columns,
    /// `<w:footnotePr>` and `<w:endnotePr>` of the section.
    pub(super) note_numbers: [NoteNumbers; 2],
    /// `<w15:footnoteColumns>`: how many columns the notes at the foot of a
    /// page stand in, or 0 for as many as the text.
    pub(super) note_columns: usize,
    /// `<w:type w:val="continuous">`: the section goes on where the one
    /// before it ended.
    pub(super) continuous: bool,
    /// `oddPage` and `evenPage`: whether the section starts on an odd page.
    pub(super) starts_odd: Option<bool>,
    /// The left and the right margin have changed places on this page.
    pub(super) mirrored: bool,
    /// `<w:pgBorders>`: top, left, bottom, right, with their distance.
    pub(super) borders: [Option<(BorderLine, f64)>; 4],
    /// `w:offsetFrom="page"`: that distance is from the edge of the page,
    /// not from the text.
    pub(super) borders_from_page: bool,
    /// `<w:vAlign>`: where the text stands on a page that it does not fill,
    /// from 0 for the top to 1 for the bottom.
    pub(super) vertical_align: f64,
    /// `<w:pgNumType>`: the number of the section's first page, and the form
    /// of the numbers.
    pub(super) number_start: Option<usize>,
    pub(super) number_format: Option<String>,
    pub(super) line_numbers: Option<LineNumbers>,
}

/// `<w:lnNumType>`: the lines of the body are numbered in the margin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LineNumbers {
    /// Every how many lines a number stands.
    pub(super) step: usize,
    /// What the lines are counted on from.
    pub(super) start: usize,
    /// How far the numbers end from the text.
    pub(super) distance: f64,
    pub(super) restart: LineRestart,
}

/// Where the count of lines starts anew.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LineRestart {
    Page,
    Section,
    Never,
}

/// `<w:cols>`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Columns {
    /// How many columns of one width, where `each` is empty.
    pub(super) count: usize,
    pub(super) space: f64,
    /// Width and the space after it, for columns of their own widths.
    pub(super) each: Vec<(f64, f64)>,
    pub(super) equal: bool,
    pub(super) separator: bool,
}

impl Columns {
    /// The left edge, from that of the text area, and the width of each
    /// column of an area `width` wide.
    pub(super) fn places(&self, width: f64) -> Vec<(f64, f64)> {
        if !self.equal && !self.each.is_empty() {
            let mut left = 0.0;
            return self
                .each
                .iter()
                .take(MAX_COLUMNS)
                .map(|&(column, space)| {
                    let place = (left, column.max(12.0));
                    left += column + space;
                    place
                })
                .collect();
        }
        let count = self.count.clamp(1, MAX_COLUMNS);
        #[allow(clippy::cast_precision_loss)]
        let column = ((width - self.space * (count - 1) as f64) / count as f64).max(12.0);
        #[allow(clippy::cast_precision_loss)]
        (0..count)
            .map(|index| (index as f64 * (column + self.space), column))
            .collect()
    }
}

/// Word stops at 45 columns.
const MAX_COLUMNS: usize = 45;

impl PageSetup {
    /// Keeps the page drawable and its margins on it. Returns whether
    /// anything had to change.
    pub(super) fn bound(&mut self) -> bool {
        self.fixed_top = self.margin_top < 0.0;
        self.fixed_bottom = self.margin_bottom < 0.0;
        self.margin_top = self.margin_top.abs();
        self.margin_bottom = self.margin_bottom.abs();
        let before = [
            self.width,
            self.height,
            self.margin_top,
            self.margin_right,
            self.margin_bottom,
            self.margin_left,
        ];
        self.width = self.width.clamp(1.0, MAX_PAGE_POINTS);
        self.height = self.height.clamp(1.0, MAX_PAGE_POINTS);
        let (half_width, half_height) = (self.width / 2.0, self.height / 2.0);
        self.margin_left = self.margin_left.clamp(-half_width, half_width);
        self.margin_right = self.margin_right.clamp(-half_width, half_width);
        self.margin_top = self.margin_top.clamp(0.0, half_height);
        self.margin_bottom = self.margin_bottom.clamp(0.0, half_height);
        self.header = self.header.clamp(0.0, half_height);
        self.footer = self.footer.clamp(0.0, half_height);
        before
            != [
                self.width,
                self.height,
                self.margin_top,
                self.margin_right,
                self.margin_bottom,
                self.margin_left,
            ]
    }

    /// Whether another section's pages look the same but for the text on
    /// them, so that it can start on this one's last page.
    pub(super) fn same_paper(&self, other: &Self) -> bool {
        (self.width - other.width).abs() < 0.5
            && (self.height - other.height).abs() < 0.5
            && self.flow == other.flow
    }

    /// What a `<w:sectPr>` starts from: the paper of the section before it.
    pub(super) fn next_section(&self) -> Self {
        Self {
            width: self.width,
            height: self.height,
            margin_top: self.margin_top,
            margin_right: self.margin_right,
            margin_bottom: self.margin_bottom,
            margin_left: self.margin_left,
            ..Self::default()
        }
    }

    pub(super) fn text_width(&self) -> f64 {
        (self.width - self.margin_left - self.margin_right).max(12.0)
    }
}

impl Default for PageSetup {
    fn default() -> Self {
        Self {
            width: DEFAULT_PAGE_WIDTH,
            height: DEFAULT_PAGE_HEIGHT,
            margin_top: 72.0,
            margin_right: 72.0,
            margin_bottom: 72.0,
            margin_left: 72.0,
            header: 36.0,
            footer: 36.0,
            fixed_top: false,
            fixed_bottom: false,
            flow: TextFlow::Horizontal,
            line_grid: None,
            grid_in_cells: false,
            character_space: 0.0,
            character_grid: false,
            columns: Columns::default(),
            note_numbers: Default::default(),
            note_columns: 0,
            continuous: false,
            starts_odd: None,
            mirrored: false,
            borders: Default::default(),
            borders_from_page: false,
            vertical_align: 0.0,
            number_start: None,
            number_format: None,
            line_numbers: None,
        }
    }
}

impl PageSetup {
    /// The page as the vertical layout sees it: turned a quarter
    /// anticlockwise, so that a column read top to bottom is a line read left
    /// to right and the columns follow one another down the turned page. The
    /// physical top margin is where a line starts, the right margin is where
    /// the first line sits, and the left margin is the foot of the page.
    pub(super) fn turned(&self) -> Self {
        Self {
            width: self.height,
            height: self.width,
            margin_top: self.margin_right,
            margin_right: self.margin_bottom,
            margin_bottom: self.margin_left,
            margin_left: self.margin_top,
            columns: Columns::default(),
            ..self.clone()
        }
    }

    pub(super) fn vertical(&self) -> bool {
        self.flow == TextFlow::Downward
    }

    /// The setup the body is laid out in: the page itself, or the turned page
    /// for a vertical section.
    pub(super) fn flow(&self) -> Self {
        if self.vertical() {
            self.turned()
        } else {
            self.clone()
        }
    }

    /// Carries a point of the turned page onto the physical one: the turned
    /// page's top left corner is the physical top right, its lines run down
    /// the page and its line after line runs to the left.
    pub(super) fn turn_matrix(&self) -> Matrix {
        [0.0, 1.0, -1.0, 0.0, self.width, 0.0]
    }
}

/// `<w:spacing w:line w:lineRule>`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum LineSpacing {
    /// `auto`: a multiple of the font's single line height.
    Multiple(f64),
    /// `exact`: every line is this many points tall.
    Exact(f64),
    /// `atLeast`: single spacing, but never less than this many points.
    AtLeast(f64),
}

#[derive(Clone, Debug, Default)]
pub(super) struct Paragraph {
    pub(super) runs: Vec<Run>,
    pub(super) style: ParagraphStyle,
    /// `<w:pStyle>`, which [`ParagraphStyle::contextual_spacing`] compares.
    pub(super) style_id: String,
    pub(super) page_break_before: bool,
    /// The pictures, charts and shapes that stand in the text, in the order
    /// of the [`OBJECT`] characters.
    pub(super) objects: Vec<Object>,
    /// The ones that stand at a place of their own.
    pub(super) floating: Vec<(Anchor, Object)>,
    pub(super) numbering_id: String,
    pub(super) numbering_level: usize,
    /// Whether the paragraph above, and the one below, share this one's
    /// shading and borders, which then run on without a gap.
    pub(super) joined: (bool, bool),
    /// The line to the joined paragraph above, which is that one's, with the
    /// space below it, and the space above the line to the one below.
    pub(super) between: Between,
    /// The formatting of the paragraph mark, which an empty line is as tall
    /// as.
    pub(super) mark: Run,
    /// The formatting of the paragraph's number, without its text.
    pub(super) number: Option<Run>,
    /// The mark is hidden text: an empty paragraph takes no room.
    pub(super) hidden: bool,
    /// The text goes on with that of the next paragraph.
    pub(super) joins: Option<Join>,
    /// The numbers of the paragraphs that were joined to this one, which
    /// count and do not show.
    pub(super) counted: Vec<(String, usize)>,
    /// The paragraph holds a section's properties.
    pub(super) ends_section: bool,
}

/// The line between two paragraphs in one box and its distance from the text,
/// and the room below the first of them.
pub(super) type Between = (Option<(BorderLine, f64)>, f64);

/// Why there is no line break between a paragraph and the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Join {
    /// The mark between them is hidden, or in the code of a field. The two
    /// are laid out as the first one is.
    Hidden,
    /// A revision took the mark out. The two are the second one.
    Deleted,
}

/// Counts on the characters and the page breaks of some text.
pub(super) fn past((characters, breaks): (usize, usize), text: &str) -> (usize, usize) {
    (
        characters + text.chars().count(),
        breaks + text.matches(PAGE_BREAK).count(),
    )
}

impl Paragraph {
    /// A hidden paragraph that is there for what hangs on it.
    pub(super) fn only_holds_drawings(&self) -> bool {
        self.hidden && self.runs.is_empty() && !self.floating.is_empty()
    }

    /// Puts the text of `first`, whose mark does not show, before this one's.
    pub(super) fn join(&mut self, first: Self, join: Join) {
        let before = first
            .runs
            .iter()
            .fold((0, 0), |before, run| past(before, &run.text));
        for (anchor, _) in &mut self.floating {
            anchor.after.0 += before.0;
            anchor.after.1 += before.1;
        }
        self.runs.splice(0..0, first.runs);
        self.objects.splice(0..0, first.objects);
        self.floating.splice(0..0, first.floating);
        self.counted.splice(0..0, first.counted);
        if join == Join::Deleted {
            return;
        }
        let last = std::mem::replace(&mut self.style, first.style);
        // Word takes what is below the text from the last of them.
        self.style.line_spacing = last.line_spacing;
        self.style.space_after = last.space_after;
        self.style.automatic_after = last.automatic_after;
        self.style.keep_next = last.keep_next;
        self.style.keep_lines = last.keep_lines;
        self.page_break_before = first.page_break_before;
        self.number = first.number;
        let level = std::mem::replace(&mut self.numbering_level, first.numbering_level);
        let id = std::mem::replace(&mut self.numbering_id, first.numbering_id);
        self.counted.push((id, level));
    }
}

/// A picture, a chart or a drawing.
#[derive(Clone, Debug)]
pub(super) struct Object {
    pub(super) content: Content,
    pub(super) width: f64,
    pub(super) height: f64,
    /// What an outline or a shadow takes above, below, before and after, in a
    /// line.
    pub(super) effects: [f64; 4],
    pub(super) alt_text: String,
}

impl Object {
    /// How tall a line has to be for it.
    pub(super) fn line_height(&self) -> f64 {
        self.height + self.effects[0] + self.effects[1]
    }

    /// Swaps its width and height around its middle. What is drawn in it is
    /// turned already.
    pub(super) fn lay_on_its_side(&mut self) {
        let wider = (self.height - self.width) / 2.0;
        if let Content::Drawing(drawing) = &mut self.content {
            drawing.shift(wider, -wider);
        }
        std::mem::swap(&mut self.width, &mut self.height);
        // Word counts what the turn needs as room for effects.
        let [top, bottom, left, right] = &mut self.effects;
        for side in [top, bottom] {
            *side = (*side + wider).clamp(0.0, side.max(0.0));
        }
        for side in [left, right] {
            *side = (*side - wider).clamp(0.0, side.max(0.0));
        }
    }

    /// How much of a line it takes.
    pub(super) fn line_width(&self) -> f64 {
        self.width + self.effects[2] + self.effects[3]
    }
}

#[derive(Clone, Debug)]
pub(super) enum Content {
    /// A `data:` address of the picture.
    Picture(String),
    /// Drawn from its cached values.
    Chart(Box<crate::ooxml::chart::ChartData>),
    Drawing(Box<Drawing>),
    /// A piece of an equation, which stands on the baseline like text.
    Equation(Box<Equation>),
    Rule(Rule),
    /// The box of a `FORMCHECKBOX` field, and whether it is ticked. It stands
    /// in the line as a character of its run.
    CheckBox(bool),
}

/// Word's horizontal line, a `<v:rect o:hr="t">`: it stands on a line of its
/// own, whatever is written beside it.
#[derive(Clone, Debug)]
pub(super) struct Rule {
    /// `o:hrpct`: how much of the text's width it takes, or its own width.
    pub(super) length: Result<f64, f64>,
    pub(super) thickness: f64,
    pub(super) align: TextAnchor,
    pub(super) color: String,
    /// Without `o:hrnoshade` its lower edges are lighter.
    pub(super) shaded: bool,
}

/// Wider than any line, so that nothing stands beside a rule.
pub(super) const RULE_WIDTH: f64 = 1e7;

/// Shapes, drawn with the object's top left corner at (0, 0). The text of
/// `boxes` goes where [`crate::ooxml::pptx::embedded::TextBoxPlace`] nodes
/// stand among `nodes`.
#[derive(Clone, Debug, Default)]
pub(super) struct Drawing {
    /// It is a picture, not a shape.
    pub(super) is_picture: bool,
    pub(super) nodes: Vec<Node>,
    pub(super) clips: Vec<ClipPath>,
    pub(super) masks: Vec<MaskDefinition>,
    pub(super) patterns: Vec<TilingPatternDefinition>,
    pub(super) boxes: Vec<TextBox>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct TextBox {
    pub(super) blocks: Vec<Block>,
}

/// `<wp:anchor>`: where a floating object stands and what the text does.
#[derive(Clone, Debug, Default)]
pub(super) struct Anchor {
    pub(super) horizontal: Position,
    pub(super) vertical: Position,
    /// `behindDoc`: drawn under the text and the other drawings.
    pub(super) behind: bool,
    /// `relativeHeight`: what stands on what among the drawings.
    pub(super) level: i64,
    pub(super) wrap: Wrap,
    /// How far the text keeps away: top, left, bottom, right.
    pub(super) distance: [f64; 4],
    /// `wp:wrapPolygon`: the outline that text follows instead of the box, in
    /// shares of its width and height.
    pub(super) outline: Vec<(f64, f64)>,
    /// How many characters and page breaks of its paragraph stand before it.
    pub(super) after: (usize, usize),
    /// It is turned so far that it is wide where it was high.
    pub(super) on_its_side: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Position {
    /// `relativeFrom`: `page`, `margin`, `column`, `paragraph`, ….
    pub(super) relative: String,
    pub(super) offset: f64,
    /// `<wp:align>`: `left`, `center`, `bottom`, ….
    pub(super) align: Option<String>,
    /// `<wp14:pctPosHOffset>`: the offset as a share of what it is from.
    pub(super) share: Option<f64>,
}

impl Position {
    /// Whether it is a place of the page, wherever the text stands.
    pub(super) fn is_fixed(&self) -> bool {
        !matches!(self.relative.as_str(), "paragraph" | "line" | "text" | "")
    }
}

/// `wrapText`: where the text goes on beside a floating object.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Side {
    #[default]
    Both,
    Left,
    Right,
    /// Where there is more room.
    Largest,
}

impl Side {
    pub(super) fn of(value: Option<&str>) -> Self {
        match value {
            Some("left") => Self::Left,
            Some("right") => Self::Right,
            Some("largest") => Self::Largest,
            _ => Self::Both,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Wrap {
    /// The text takes no notice of the object.
    #[default]
    None,
    /// The text goes on beside it.
    Square(Side),
    /// The text goes on below it.
    TopAndBottom,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Table {
    pub(super) rows: Vec<TableRow>,
    pub(super) grid_widths: Vec<f64>,
    /// The table's style, `<w:tblStyle>` or the document's default.
    pub(super) style: TableStyle,
    /// The style is not in the package.
    pub(super) unknown_style: bool,
    /// `<w:bidiVisual>`: the first column stands at the right.
    pub(super) right_to_left: bool,
    /// Direct `<w:tblBorders>` while parsing; the resolved borders, style
    /// included, once the table has ended.
    pub(super) borders: TableBorders,
    /// Default `<w:tblCellMar>`: top, left, bottom, right.
    pub(super) margins: [Option<f64>; 4],
    pub(super) indent: Option<f64>,
    pub(super) alignment: Option<TextAnchor>,
    /// `<w:tblW>`.
    pub(super) width: Option<TableWidth>,
    /// `<w:tblCellSpacing>`: half of what stands between two cells.
    pub(super) spacing: Option<f64>,
    /// `<w:tblpPr>`: the table stands at a place of its own.
    pub(super) anchor: Option<Anchor>,
    /// `<w:tblOverlap w:val="never">`: it stands on no other floating table.
    pub(super) apart: bool,
    /// The anchor is that of the frame that its text is in.
    pub(super) framed: bool,
    /// `<w:tblLook>`: which parts of the style count.
    pub(super) look: TableLook,
    /// `<w:tblLayout w:type="fixed">`.
    pub(super) fixed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum TableWidth {
    Points(f64),
    /// A share of the room for the table.
    Share(f64),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct TableLook {
    pub(super) first_row: bool,
    pub(super) last_row: bool,
    pub(super) first_column: bool,
    pub(super) last_column: bool,
    pub(super) row_bands: bool,
    pub(super) column_bands: bool,
}

impl Default for TableLook {
    fn default() -> Self {
        Self::of(0x04A0)
    }
}

impl TableLook {
    fn of(bits: u32) -> Self {
        Self {
            first_row: bits & 0x20 != 0,
            last_row: bits & 0x40 != 0,
            first_column: bits & 0x80 != 0,
            last_column: bits & 0x100 != 0,
            row_bands: bits & 0x200 == 0,
            column_bands: bits & 0x400 == 0,
        }
    }

    pub(super) fn read(start: &BytesStart<'_>) -> Self {
        let mut look = attribute(start, b"val")
            .and_then(|value| u32::from_str_radix(&value, 16).ok())
            .map_or_else(Self::default, Self::of);
        let set = |key: &[u8], flag: &mut bool, negated: bool| {
            if let Some(value) = attribute(start, key) {
                *flag = matches!(value.as_str(), "1" | "true" | "on") != negated;
            }
        };
        set(b"firstRow", &mut look.first_row, false);
        set(b"lastRow", &mut look.last_row, false);
        set(b"firstColumn", &mut look.first_column, false);
        set(b"lastColumn", &mut look.last_column, false);
        set(b"noHBand", &mut look.row_bands, true);
        set(b"noVBand", &mut look.column_bands, true);
        look
    }
}

/// One border edge: a colour, a width in points and the kind of line.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct BorderLine {
    pub(super) color: String,
    pub(super) width: f64,
    pub(super) kind: BorderKind,
    /// `wave` and `doubleWave`, which are as high whatever their width.
    pub(super) waves: bool,
    /// How far the line stands from what it goes around, in points.
    pub(super) space: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum BorderKind {
    #[default]
    Single,
    Double,
    Triple,
    /// Lines of which one is thick: the thin ones that stand before and
    /// after it, from the left or the top, and how far off.
    Thick {
        before: bool,
        after: bool,
        gap: Gap,
    },
    Dotted,
    Dashed,
    /// `dashSmallGap`.
    DashedClose,
    DotDash,
    DotDotDash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gap {
    Small,
    Medium,
    Large,
}

impl BorderLine {
    /// The dashes of a line this wide.
    pub(super) fn dashes(&self) -> Vec<f64> {
        let unit = self.width.max(0.5);
        match self.kind {
            BorderKind::Single
            | BorderKind::Double
            | BorderKind::Triple
            | BorderKind::Thick { .. } => Vec::new(),
            BorderKind::Dotted => vec![unit, unit],
            BorderKind::Dashed => vec![unit * 4.0, unit * 3.0],
            BorderKind::DashedClose => vec![unit * 4.0, unit],
            BorderKind::DotDash => vec![unit * 4.0, unit * 2.0, unit, unit * 2.0],
            BorderKind::DotDotDash => {
                vec![unit * 4.0, unit * 2.0, unit, unit * 2.0, unit, unit * 2.0]
            }
        }
    }

    /// How high a wave is, as Word prints it.
    pub(super) const WAVE: f64 = 3.5;

    /// How much room the line takes across.
    pub(super) fn extent(&self) -> f64 {
        match (self.waves, self.kind) {
            (true, BorderKind::Double) => Self::WAVE * 1.5,
            (true, _) => Self::WAVE,
            _ => self.stripes().iter().sum::<f64>(),
        }
    }

    /// The widths of the lines side by side and of the gaps between them, in
    /// turn, from the left or the top.
    pub(super) fn stripes(&self) -> Vec<f64> {
        /// The thin lines and small gaps of a compound line keep their width
        /// whatever its size.
        const THIN: f64 = 0.75;
        let width = self.width;
        match self.kind {
            BorderKind::Double => vec![width; 3],
            BorderKind::Triple => vec![width; 5],
            BorderKind::Thick { before, after, gap } => {
                let (thick, gap, thin) = match gap {
                    Gap::Small => (width, THIN, THIN),
                    Gap::Medium => (width, width / 2.0, width / 2.0),
                    Gap::Large => (THIN * 2.0, width, THIN),
                };
                let mut stripes = Vec::with_capacity(5);
                if before {
                    stripes.extend([thin, gap]);
                }
                stripes.push(thick);
                if after {
                    stripes.extend([gap, thin]);
                }
                stripes
            }
            _ => vec![width],
        }
    }
}

/// `<w:top>`, `<w:bdr>` and the like: `None` for no line.
pub(super) fn border_line(start: &BytesStart<'_>) -> Option<BorderLine> {
    let value = attribute(start, b"val").unwrap_or_default();
    if matches!(value.as_str(), "nil" | "none" | "") {
        return None;
    }
    let color = attribute(start, b"color")
        .filter(|color| !color.eq_ignore_ascii_case("auto"))
        .map_or_else(
            || "#000000".into(),
            |color| color_from_hex(&color, "#000000"),
        );
    // `sz` is in eighths of a point; Word draws at least a quarter.
    let width = (parse_f64(attribute(start, b"sz"), 4.0) / 8.0).clamp(0.25, 12.0);
    let kind = match value.as_str() {
        "double" | "doubleWave" => BorderKind::Double,
        "triple" => BorderKind::Triple,
        compound if compound.starts_with("thi") && compound.ends_with("Gap") => BorderKind::Thick {
            // Word sets the thick line of `thinThick` first.
            before: compound.starts_with("thickThin") || compound.starts_with("thinThickThin"),
            after: compound.starts_with("thinThick"),
            gap: match compound {
                _ if compound.ends_with("SmallGap") => Gap::Small,
                _ if compound.ends_with("LargeGap") => Gap::Large,
                _ => Gap::Medium,
            },
        },
        "dotted" => BorderKind::Dotted,
        "dashed" | "dashDotStroked" => BorderKind::Dashed,
        "dashSmallGap" => BorderKind::DashedClose,
        "dotDash" => BorderKind::DotDash,
        "dotDotDash" => BorderKind::DotDotDash,
        _ => BorderKind::Single,
    };
    Some(BorderLine {
        color,
        width,
        kind,
        waves: matches!(value.as_str(), "wave" | "doubleWave"),
        space: parse_f64(attribute(start, b"space"), 0.0).clamp(0.0, 31.0),
    })
}

/// Each edge is `None` when unspecified and `Some(None)` when the document
/// says there is no line (`w:val="nil"` or `"none"`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct TableBorders {
    pub(super) top: Option<Option<BorderLine>>,
    pub(super) left: Option<Option<BorderLine>>,
    pub(super) bottom: Option<Option<BorderLine>>,
    pub(super) right: Option<Option<BorderLine>>,
    pub(super) inside_horizontal: Option<Option<BorderLine>>,
    pub(super) inside_vertical: Option<Option<BorderLine>>,
    /// `<w:tl2br>` and `<w:tr2bl>` of a cell: lines across it.
    pub(super) falling: Option<Option<BorderLine>>,
    pub(super) rising: Option<Option<BorderLine>>,
}

impl TableBorders {
    pub(super) fn merge(&mut self, other: &Self) {
        for (target, source) in [
            (&mut self.top, &other.top),
            (&mut self.left, &other.left),
            (&mut self.bottom, &other.bottom),
            (&mut self.right, &other.right),
            (&mut self.inside_horizontal, &other.inside_horizontal),
            (&mut self.inside_vertical, &other.inside_vertical),
            (&mut self.falling, &other.falling),
            (&mut self.rising, &other.rising),
        ] {
            if source.is_some() {
                target.clone_from(source);
            }
        }
    }

    /// The thin grey grid the reader drew before borders were read, kept for
    /// a table whose named style is not in the package.
    pub(super) fn fallback_grid() -> Self {
        let line = Some(Some(BorderLine {
            color: "#808080".into(),
            width: 0.5,
            kind: BorderKind::Single,
            waves: false,
            space: 0.0,
        }));
        Self {
            top: line.clone(),
            left: line.clone(),
            bottom: line.clone(),
            right: line.clone(),
            inside_horizontal: line.clone(),
            inside_vertical: line,
            falling: None,
            rising: None,
        }
    }

    /// Records a `<w:top>`, `<w:insideH>` or similar edge element.
    pub(super) fn apply(&mut self, start: &BytesStart<'_>, name: &str) {
        let slot = match name {
            "top" => &mut self.top,
            "left" | "start" => &mut self.left,
            "bottom" => &mut self.bottom,
            "right" | "end" => &mut self.right,
            "insideH" => &mut self.inside_horizontal,
            "insideV" => &mut self.inside_vertical,
            "tl2br" => &mut self.falling,
            "tr2bl" => &mut self.rising,
            _ => return,
        };
        *slot = Some(border_line(start));
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct TableRow {
    pub(super) cells: Vec<TableCell>,
    /// `<w:trHeight>`: the row's height in points, and whether it is exact
    /// rather than a minimum.
    pub(super) height: Option<(f64, bool)>,
    /// `<w:tblHeader>`: the row repeats at the top of each page the table
    /// continues on, when it is one of the table's leading rows.
    pub(super) header: bool,
    /// `<w:cantSplit>`: the row is not split over two pages.
    pub(super) whole: bool,
    /// `<w:gridBefore>`: grid columns left out before the first cell.
    pub(super) skipped: usize,
    /// `<w:tblPrEx>`: the borders and the cell margins that the row has in
    /// place of the table's.
    pub(super) borders: TableBorders,
    pub(super) margins: [Option<f64>; 4],
}

impl TableRow {
    /// Whether the row is kept on the page of the one after it, as the text
    /// of its first cell says.
    pub(super) fn stays_with_next(&self) -> bool {
        self.cells
            .first()
            .and_then(|cell| cell.blocks.first())
            .is_some_and(|block| {
                matches!(block, Block::Paragraph(paragraph)
                    if paragraph.style.keep_next == Some(true))
            })
    }
}

/// `<w:vMerge>`: a cell merged with the cells below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VerticalMerge {
    /// The top cell of the merged block, which holds its text.
    Restart,
    /// A cell under it, which Word leaves blank.
    Continue,
}

/// `<w:vAlign>`: where the text sits in a cell taller than it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum CellAlign {
    #[default]
    Top,
    Center,
    Bottom,
}

#[derive(Clone, Debug, Default)]
pub(super) struct TableCell {
    /// `<w:hideMark>`: the mark at the end of the cell does not count for the
    /// height of the row.
    pub(super) hides_mark: bool,
    pub(super) blocks: Vec<Block>,
    /// `<w:tcW>`.
    pub(super) width: Option<TableWidth>,
    /// It asks for a width of no points, and not for one that Word finds.
    pub(super) asks_nothing: bool,
    /// `<w:noWrap>`: the column does not get narrower than the text.
    pub(super) keeps_line: bool,
    /// `<w:shd>`: `Some(None)` takes the one of the table's style off.
    pub(super) fill: Option<Option<Shading>>,
    pub(super) grid_span: usize,
    /// `<w:tcBorders>`, which win over the table's own borders.
    pub(super) borders: TableBorders,
    pub(super) vertical_merge: Option<VerticalMerge>,
    pub(super) vertical_align: CellAlign,
    /// `<w:textDirection>` of the cell, when it names one this layout sets.
    pub(super) direction: Option<TextFlow>,
    /// `<w:tcMar>`: top, left, bottom, right.
    pub(super) margins: [Option<f64>; 4],
    /// `<w:tcFitText>`: the text is squeezed or spread to fill the cell.
    pub(super) fitted: bool,
}

impl TableCell {
    pub(super) fn margin(&mut self, start: &BytesStart<'_>, name: &str) {
        apply_cell_margin(&mut self.margins, start, name);
    }
}

/// Which way the lines of a block of text run: `w:textDirection`, in the
/// Transitional names and the Strict ones that mean the same. Strict names
/// the way the lines follow one another: `tb` is `lrTb`, `rl` is `tbRl`,
/// `lr` is `btLr`, and `tbV`, `rlV` and `lrV` are `lrTbV`, `tbRlV` and
/// `tbLrV` ([MS-OI29500] 2.1.1594 on §17.18.93 ST_TextDirection;
/// LibreOffice reads them the same way).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TextFlow {
    /// `lrTb`: lines left to right, stacked top to bottom.
    #[default]
    Horizontal,
    /// `lrTbV`: lines left to right with East Asian characters turned a
    /// quarter anticlockwise (270°), as they would lie in vertical text.
    HorizontalTurnedEastAsian,
    /// `tbRl` and `tbRlV`: lines top to bottom, stacked right to left, with
    /// kana and kanji upright and Latin letters turned a quarter clockwise.
    Downward,
    /// `tbLrV`: lines top to bottom like `tbRl`, stacked left to right.
    DownwardLeftToRight,
    /// `btLr`: the text turned a quarter anticlockwise, lines bottom to top
    /// stacked left to right.
    Upward,
}

impl TextFlow {
    pub(super) fn from_value(value: &str) -> Option<Self> {
        match value {
            "lrTb" | "tb" => Some(Self::Horizontal),
            "lrTbV" | "tbV" => Some(Self::HorizontalTurnedEastAsian),
            "tbRl" | "rl" | "tbRlV" | "rlV" => Some(Self::Downward),
            "tbLrV" | "lrV" => Some(Self::DownwardLeftToRight),
            "btLr" | "lr" => Some(Self::Upward),
            _ => None,
        }
    }

    /// The direction of a section. Word sets only `tbRl` (Strict `rl`) as
    /// vertical writing and `lrTbV` (`tbV`) at section level; for `btLr`,
    /// `rlV` (`tbRlV`) and `lrV` (`tbLrV`) [MS-OI29500] says (on §17.18.93,
    /// notes b to d) that it lays such a section out horizontally. Word 365
    /// writes the last two with lines from left to right, which is not done
    /// here; a warning says so.
    pub(super) fn of_section(value: &str) -> Self {
        match value {
            "tbRl" | "rl" => Self::Downward,
            "lrTbV" | "tbV" => Self::HorizontalTurnedEastAsian,
            _ => Self::Horizontal,
        }
    }

    pub(super) fn value(self) -> &'static str {
        match self {
            Self::Horizontal => "lrTb",
            Self::HorizontalTurnedEastAsian => "lrTbV",
            Self::Downward => "tbRl",
            Self::DownwardLeftToRight => "tbLrV",
            Self::Upward => "btLr",
        }
    }

    /// The text is laid out turned on its side.
    pub(super) fn turned(self) -> bool {
        matches!(
            self,
            Self::Downward | Self::DownwardLeftToRight | Self::Upward
        )
    }

    /// Kana and kanji stand at a quarter turn back from the line: upright in
    /// vertical text, lying in `lrTbV`.
    pub(super) fn turns_east_asian(self) -> bool {
        matches!(
            self,
            Self::Downward | Self::DownwardLeftToRight | Self::HorizontalTurnedEastAsian
        )
    }

    /// The lines follow one another the other way across the turned frame.
    pub(super) fn lines_reversed(self) -> bool {
        self == Self::DownwardLeftToRight
    }

    /// Carries the cell's turned frame, laid out from (0, 0), onto the page
    /// at the cell whose top left corner is (`x`, `y`).
    pub(super) fn cell_matrix(self, x: f64, y: f64, width: f64, height: f64) -> Matrix {
        match self {
            Self::Horizontal | Self::HorizontalTurnedEastAsian => IDENTITY,
            Self::Downward | Self::DownwardLeftToRight => [0.0, 1.0, -1.0, 0.0, x + width, y],
            Self::Upward => [0.0, -1.0, 1.0, 0.0, x, y + height],
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum Block {
    Paragraph(Box<Paragraph>),
    Table(Box<Table>),
}

impl Block {
    /// Whether an object here has text around it.
    pub(super) fn holds_wrapped(&self) -> bool {
        matches!(self, Self::Paragraph(paragraph)
            if paragraph.floating.iter().any(|(anchor, _)| anchor.wrap != Wrap::None))
    }

    /// Whether something stands at a fixed place of the page here with the
    /// text around it.
    pub(super) fn holds_fixed(&self) -> bool {
        match self {
            Self::Paragraph(paragraph) => {
                paragraph
                    .floating
                    .iter()
                    .any(|(anchor, _)| anchor.wrap != Wrap::None && anchor.vertical.is_fixed())
                    || paragraph
                        .style
                        .frame
                        .as_ref()
                        .is_some_and(|frame| frame.vertical != "text")
            }
            Self::Table(table) => table
                .anchor
                .as_ref()
                .is_some_and(|anchor| anchor.vertical.is_fixed()),
        }
    }
}

/// How notes are numbered, as far as the file says so.
#[derive(Clone, Debug, Default)]
pub(crate) struct NoteNumbers {
    pub(super) format: Option<String>,
    pub(super) start: Option<usize>,
    pub(super) restart: Option<NoteRestart>,
}

impl NoteNumbers {
    /// Reads a `<w:numFmt>`, a `<w:numStart>` or a `<w:numRestart>`.
    pub(super) fn read(&mut self, name: &str, value: &str) {
        match name {
            "numFmt" => self.format = Some(value.to_owned()),
            "numStart" => self.start = value.parse().ok(),
            "numRestart" => {
                self.restart = Some(match value {
                    "eachPage" => NoteRestart::Page,
                    "eachSect" => NoteRestart::Section,
                    _ => NoteRestart::Never,
                });
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NoteRestart {
    #[default]
    Never,
    Page,
    Section,
}

#[derive(Clone, Debug)]
pub(super) struct DocumentModel {
    /// The styles that headers and footers show the text of.
    pub(super) referenced_styles: HashSet<String>,
    pub(super) blocks: Vec<Block>,
    pub(super) section_ranges: Vec<SectionRange>,
    pub(super) stories: HashMap<String, Vec<Block>>,
    /// The number of a line in the margin, as the styles have it.
    pub(super) line_number: Run,
    /// Some field shows how many pages there are.
    pub(super) counts_pages: bool,
    pub(super) background: Option<Background>,
    pub(super) warnings: Vec<String>,
}

impl DocumentModel {
    /// Whether tables may hang beside text that stands before them, as they
    /// do in vertical text.
    pub(super) fn tables_hang(&self) -> bool {
        self.section_ranges
            .iter()
            .any(|section| section.setup.vertical())
            && self
                .blocks
                .iter()
                .any(|block| matches!(block, Block::Table(_)))
    }
}

#[derive(Clone, Debug)]
pub(super) struct SectionRange {
    pub(super) end_block: usize,
    pub(super) setup: PageSetup,
    pub(super) stories: StoryReferences,
}

#[derive(Clone, Debug, Default)]
pub(super) struct StoryReferences {
    pub(super) header_default: Option<String>,
    pub(super) header_first: Option<String>,
    pub(super) header_even: Option<String>,
    pub(super) footer_default: Option<String>,
    pub(super) footer_first: Option<String>,
    pub(super) footer_even: Option<String>,
    pub(super) title_page: bool,
}

impl StoryReferences {
    pub(super) fn inherit_references(&mut self, previous: &Self) {
        macro_rules! inherit {
            ($field:ident) => {
                if self.$field.is_none() {
                    self.$field.clone_from(&previous.$field);
                }
            };
        }
        inherit!(header_default);
        inherit!(header_first);
        inherit!(header_even);
        inherit!(footer_default);
        inherit!(footer_first);
        inherit!(footer_even);
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = (&str, &'static str)> {
        [
            (self.header_default.as_deref(), "header"),
            (self.header_first.as_deref(), "header"),
            (self.header_even.as_deref(), "header"),
            (self.footer_default.as_deref(), "footer"),
            (self.footer_first.as_deref(), "footer"),
            (self.footer_even.as_deref(), "footer"),
        ]
        .into_iter()
        .filter_map(|(id, kind)| id.map(|id| (id, kind)))
    }
}
