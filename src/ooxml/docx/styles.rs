//! Word styles (`styles.xml`), the paragraph and run properties they carry,
//! tab stops and frames, and list numbering (`numbering.xml`).

use std::collections::{BTreeMap, HashMap, HashSet};

use quick_xml::Reader;
use quick_xml::events::Event;

use super::model::{Side, Wrap};
use super::run::{Fonts, Look, Stands};
use super::text_effects::is_effect;
use super::{
    BorderLine, LineSpacing, MAX_TAB_STOPS, TWIPS_PER_POINT, TableBorders, TextFlow, border_line,
    in_paragraph_mark, toggle_value, underline_value,
};
use crate::error::{Error, Result};
use crate::ir::TextAnchor;
use crate::ooxml::symbol_font::symbol_font_bullet;
use crate::ooxml::{attribute, color_from_hex, local_name, parse_i64};

#[derive(Clone, Debug, Default)]
pub(super) struct ParagraphStyle {
    pub(super) fonts: Fonts,
    pub(super) font_size: Option<f64>,
    pub(super) bold: Option<bool>,
    pub(super) italic: Option<bool>,
    /// `<w:u>`: any underline but `none`.
    pub(super) underline: Option<bool>,
    /// `<w:strike>` or `<w:dstrike>`.
    pub(super) strike: Option<bool>,
    /// `Some(None)` for `auto`: black, or white on a dark ground.
    pub(super) color: Option<Option<String>>,
    /// `<w:vertAlign>`.
    pub(super) vertical_alignment: Option<String>,
    pub(super) look: Look,
    pub(super) alignment: Option<TextAnchor>,
    /// `<w:jc w:val="both">` fills the lines but the last one of a
    /// paragraph, `distribute` that one too.
    pub(super) justified: Option<Justified>,
    pub(super) space_before: Option<f64>,
    pub(super) space_after: Option<f64>,
    /// `w:beforeAutospacing` and `w:afterAutospacing`: the space is left to
    /// Word, which goes by the rules of HTML.
    pub(super) automatic_before: Option<bool>,
    pub(super) automatic_after: Option<bool>,
    pub(super) line_spacing: Option<LineSpacing>,
    pub(super) left_indent: Option<f64>,
    pub(super) right_indent: Option<f64>,
    pub(super) first_line_indent: Option<f64>,
    /// Custom tab stops from `<w:tabs>`, sorted by position.
    pub(super) tabs: Vec<TabStop>,
    /// `<w:framePr>`: the paragraph sits in a frame at its own place.
    pub(super) frame: Option<Frame>,
    /// What `<w:framePr>` says, in the styles and then in the paragraph.
    frame_names: BTreeMap<&'static str, String>,
    /// `<w:vanish>`: hidden text, which Word does not print.
    pub(super) hidden: Option<bool>,
    /// `<w:caps>`: lower-case letters print as capitals.
    pub(super) caps: Option<bool>,
    /// `<w:bidi>`: a right-to-left paragraph, as in Arabic or Hebrew.
    bidi: Option<bool>,
    /// `<w:textDirection>` of the paragraph. Word uses it only for a
    /// paragraph in a frame ([MS-OI29500] on §17.3.1.41), and so does this
    /// layout.
    pub(super) text_direction: Option<TextFlow>,
    /// `w:leftChars`, `w:rightChars` and `w:firstLineChars` (negative for
    /// `w:hangingChars`), in characters, where the file gives no twips for
    /// the same indent. [`ParagraphStyle::settle_indents`] turns them into
    /// points.
    left_chars: Option<f64>,
    right_chars: Option<f64>,
    first_line_chars: Option<f64>,
    /// `<w:numPr>` of a style, which numbers a heading.
    pub(super) numbering_id: Option<String>,
    pub(super) numbering_level: Option<usize>,
    /// The left and the first-line indent that the styles below the one with
    /// the `<w:numPr>` give. Those of the list come before them.
    pub(super) below_list: [Option<f64>; 2],
    /// `<w:shd>` of the paragraph: `Some(None)` takes an inherited one off.
    pub(super) shading: Option<Option<Shading>>,
    /// `<w:pBdr>`.
    pub(super) borders: ParagraphBorders,
    /// `<w:sz>` of the paragraph mark, which an empty line is as tall as.
    pub(super) mark_size: Option<f64>,
    /// `<w:snapToGrid>`: whether lines keep to the section's line grid.
    pub(super) snap_to_grid: Option<bool>,
    /// `<w:keepNext>`: the paragraph stays on the page of the next one, as a
    /// heading does.
    pub(super) keep_next: Option<bool>,
    /// `<w:pageBreakBefore>`.
    pub(super) page_break_before: Option<bool>,
    /// `<w:keepLines>`: the paragraph is not split over two pages.
    pub(super) keep_lines: Option<bool>,
    /// `<w:widowControl>`: no single line of the paragraph is left alone at
    /// the foot or the top of a page. On unless the file says otherwise.
    pub(super) widow_control: Option<bool>,
    /// `<w:suppressLineNumbers>`: the paragraph's lines are not counted.
    pub(super) uncounted: Option<bool>,
    /// `<w:contextualSpacing>`: no space between paragraphs of one style.
    pub(super) contextual_spacing: Option<bool>,
    /// `<w:textAlignment>`: how the characters of a line stand to each other.
    pub(super) stands: Option<Stands>,
    /// `<w:autoSpaceDE>` and `<w:autoSpaceDN>`: whether kana and kanji stand
    /// apart from Latin letters, and from digits.
    pub(super) apart_from_letters: Option<bool>,
    pub(super) apart_from_digits: Option<bool>,
    /// `<w:overflowPunct>`: whether a full stop or a comma may stand past the
    /// end of a line.
    pub(super) overflows: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Justified {
    No,
    AllButLast,
    All,
}

/// `<w:pBdr>`: the paragraph's rules, and how far each stands from the text
/// in points (top, left, bottom, right).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ParagraphBorders {
    pub(super) lines: TableBorders,
    /// `<w:between>`: the line between two paragraphs of one box.
    between: Option<Option<BorderLine>>,
    pub(super) space: [Option<f64>; 5],
}

impl ParagraphBorders {
    fn apply(&mut self, start: &quick_xml::events::BytesStart<'_>, name: &str) {
        self.lines.apply(start, name);
        let side = match name {
            "top" => 0,
            "left" | "start" => 1,
            "bottom" => 2,
            "right" | "end" => 3,
            "between" => {
                self.between = Some(border_line(start));
                4
            }
            _ => return,
        };
        // `nil` takes the space away with the line; `none` leaves it.
        self.space[side] = Some(
            attribute(start, b"space")
                .filter(|_| attribute(start, b"val").as_deref() != Some("nil"))
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .map_or(0.0, |value| value.clamp(0.0, 31.0)),
        );
    }

    fn merge(&mut self, other: &Self) {
        self.lines.merge(&other.lines);
        if other.between.is_some() {
            self.between.clone_from(&other.between);
        }
        for (own, other) in self.space.iter_mut().zip(other.space) {
            *own = other.or(*own);
        }
    }

    /// What `none` with a space keeps free above (0) or below (2) the text.
    pub(super) fn unpainted(&self, side: usize) -> f64 {
        let line = [&self.lines.top, &None, &self.lines.bottom][side];
        if matches!(line, Some(None)) {
            self.space[side].unwrap_or(0.0)
        } else {
            0.0
        }
    }

    /// The drawn lines, in the order of `space`, with their distance.
    pub(super) fn sides(&self) -> [Option<(&BorderLine, f64)>; 5] {
        [
            &self.lines.top,
            &self.lines.left,
            &self.lines.bottom,
            &self.lines.right,
            &self.between,
        ]
        .into_iter()
        .zip(self.space)
        .map(|(line, space)| Some((line.as_ref()?.as_ref()?, space.unwrap_or(0.0))))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or_default()
    }
}

/// Where a framed paragraph sits, in points, and what the position is
/// measured from.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Frame {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    /// `w:h` with `w:hRule`: the frame's height and whether it is exact
    /// rather than a minimum, as it is without a rule. `auto` leaves it to
    /// the text.
    pub(super) height: Option<(f64, bool)>,
    pub(super) horizontal: String,
    pub(super) vertical: String,
    /// `w:xAlign` and `w:yAlign`, which win over `x` and `y`.
    pub(super) horizontal_align: Option<String>,
    pub(super) vertical_align: Option<String>,
    /// How far the text around the frame stands from it, `w:hSpace` and
    /// `w:vSpace`.
    pub(super) space: (f64, f64),
    /// Whether text goes on beside the frame.
    pub(super) wrap: Wrap,
    /// `<w:framePr w:dropCap>`: the frame holds the first letter of the next
    /// paragraph, this many lines tall.
    pub(super) drop_cap: Option<f64>,
}

impl Frame {
    /// Whether the frame has its place from the paragraph it stands before.
    pub(super) fn hangs_on_text(&self) -> bool {
        self.vertical == "text" && self.vertical_align.is_none() && self.drop_cap.is_none()
    }

    const NAMES: [&'static str; 14] = [
        "x", "y", "w", "h", "hRule", "hAnchor", "vAnchor", "xAlign", "yAlign", "wrap", "hSpace",
        "vSpace", "dropCap", "lines",
    ];

    /// Reads the attributes of a `<w:framePr>`.
    fn read(names: &BTreeMap<&'static str, String>) -> Option<Self> {
        let value = |name: &str| names.get(name).map(String::as_str);
        let twips = |name: &str| {
            value(name)
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .map_or(0.0, |value| value / TWIPS_PER_POINT)
        };
        let frame = Self {
            x: twips("x"),
            y: twips("y"),
            width: twips("w"),
            height: match value("hRule") {
                _ if twips("h") <= 0.0 => None,
                Some("exact") => Some((twips("h"), true)),
                Some("auto") => None,
                _ => Some((twips("h"), false)),
            },
            horizontal: value("hAnchor").unwrap_or("text").into(),
            vertical: value("vAnchor").unwrap_or("margin").into(),
            horizontal_align: value("xAlign").map(str::to_owned),
            vertical_align: value("yAlign")
                .filter(|value| *value != "inline")
                .map(str::to_owned),
            space: (twips("hSpace"), twips("vSpace")),
            wrap: if value("wrap") == Some("notBeside") {
                Wrap::TopAndBottom
            } else {
                Wrap::Square(Side::Both)
            },
            drop_cap: matches!(value("dropCap"), Some("drop" | "margin"))
                .then(|| parse_i64(value("lines").map(str::to_owned), 1).clamp(1, 10) as f64),
        };
        // Pages writes one that names no place and no size into the
        // defaults of its documents.
        let names_nothing = frame.x == 0.0
            && frame.y == 0.0
            && frame.width == 0.0
            && frame.height.is_none()
            && frame.drop_cap.is_none()
            && value("wrap").is_none()
            && matches!(frame.horizontal_align.as_deref(), None | Some("left"))
            && frame.vertical_align.is_none();
        // How Word writes that a paragraph is not in the frame of its style.
        let cancels = value("w") == Some("0")
            && value("hRule") == Some("auto")
            && value("wrap") == Some("auto")
            && (value("yAlign") == Some("inline") || frame.y == 0.0);
        (!names_nothing && !cancels).then_some(frame)
    }
}

/// One `<w:tab>` inside `<w:tabs>`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TabStop {
    /// Points from the start of the text column (the page margin, or a table
    /// cell's text area), not from the paragraph's own indent.
    pub(super) position: f64,
    pub(super) kind: TabKind,
    pub(super) leader: TabLeader,
}

/// The tab stop that a hanging indent gives the first line.
#[derive(Clone, Copy, Debug)]
pub(super) struct HangingStop {
    pub(super) position: f64,
    /// The default stops before it hold too.
    pub(super) after_steps: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TabKind {
    Left,
    Center,
    Right,
    Decimal,
    /// `clear` removes an inherited stop at the same position.
    Clear,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TabLeader {
    #[default]
    None,
    Dot,
    Hyphen,
    Underscore,
}

impl ParagraphStyle {
    /// Where the lines sit. Word reads `w:jc` from the start of the text, so
    /// in a right-to-left paragraph `left` and `start` mean the right side.
    pub(super) fn anchor(&self) -> TextAnchor {
        match (
            self.alignment.unwrap_or(TextAnchor::Start),
            self.right_to_left(),
        ) {
            (TextAnchor::Start, true) => TextAnchor::End,
            (TextAnchor::End, true) => TextAnchor::Start,
            (anchor, _) => anchor,
        }
    }

    /// Whether Word sets the space before, or after, the paragraph.
    pub(super) fn is_automatic(&self, after: bool) -> bool {
        let automatic = if after {
            self.automatic_after
        } else {
            self.automatic_before
        };
        automatic == Some(true)
    }

    pub(super) fn right_to_left(&self) -> bool {
        self.bidi == Some(true)
    }

    /// The properties that two kinds of style switch off together.
    fn toggles(&mut self) -> [&mut Option<bool>; 5] {
        [
            &mut self.bold,
            &mut self.italic,
            &mut self.strike,
            &mut self.hidden,
            &mut self.caps,
        ]
    }

    pub(super) fn merge(&mut self, other: &Self) {
        macro_rules! inherit {
            ($field:ident) => {
                if other.$field.is_some() {
                    self.$field.clone_from(&other.$field);
                }
            };
        }
        self.fonts.merge(&other.fonts);
        self.look.merge(&other.look);
        inherit!(font_size);
        inherit!(bold);
        inherit!(italic);
        inherit!(underline);
        inherit!(strike);
        inherit!(color);
        inherit!(vertical_alignment);
        inherit!(alignment);
        inherit!(justified);
        inherit!(space_before);
        inherit!(space_after);
        inherit!(automatic_before);
        inherit!(automatic_after);
        inherit!(line_spacing);
        if !other.frame_names.is_empty() {
            self.set_frame(other.frame_names.clone());
        }
        inherit!(hidden);
        inherit!(caps);
        inherit!(bidi);
        inherit!(text_direction);
        inherit!(numbering_id);
        inherit!(numbering_level);
        inherit!(shading);
        inherit!(mark_size);
        inherit!(snap_to_grid);
        inherit!(keep_next);
        inherit!(page_break_before);
        inherit!(keep_lines);
        inherit!(widow_control);
        inherit!(uncounted);
        inherit!(contextual_spacing);
        inherit!(stands);
        inherit!(apart_from_letters);
        inherit!(overflows);
        inherit!(apart_from_digits);
        self.borders.merge(&other.borders);
        // An indent in characters and one in points replace each other.
        for (points, characters, other_points, other_characters) in [
            (
                &mut self.left_indent,
                &mut self.left_chars,
                other.left_indent,
                other.left_chars,
            ),
            (
                &mut self.right_indent,
                &mut self.right_chars,
                other.right_indent,
                other.right_chars,
            ),
            (
                &mut self.first_line_indent,
                &mut self.first_line_chars,
                other.first_line_indent,
                other.first_line_chars,
            ),
        ] {
            if other_points.is_some() || other_characters.is_some() {
                *points = other_points;
                *characters = other_characters;
            }
        }
        for stop in &other.tabs {
            self.tabs
                .retain(|existing| (existing.position - stop.position).abs() > 0.05);
            if stop.kind != TabKind::Clear {
                self.tabs.push(stop.clone());
            }
        }
        self.tabs
            .sort_by(|left, right| left.position.total_cmp(&right.position));
    }

    /// Takes over what a `<w:framePr>` says; the rest stays as the styles
    /// have it. A place and an alignment replace each other.
    fn set_frame(&mut self, names: BTreeMap<&'static str, String>) {
        for [place, align] in [["x", "xAlign"], ["y", "yAlign"]] {
            if names.contains_key(place) || names.contains_key(align) {
                self.frame_names.remove(place);
                self.frame_names.remove(align);
            }
        }
        self.frame_names.extend(names);
        self.frame = Frame::read(&self.frame_names);
    }

    /// Whether the paragraph has shading or borders of its own to draw.
    pub(super) fn decorated(&self) -> bool {
        matches!(self.shading, Some(Some(_))) || self.borders.sides().iter().any(Option::is_some)
    }

    /// Whether its borders take room, drawn or not.
    pub(super) fn bordered(&self) -> bool {
        self.decorated() || self.borders.unpainted(0) > 0.0 || self.borders.unpainted(2) > 0.0
    }

    /// How far the shading and borders reach left and right of the page's
    /// or cell's text area: from the leftmost line to the right indent.
    pub(super) fn decorated_indents(&self) -> (f64, f64) {
        let start =
            self.left_indent.unwrap_or(0.0) + self.first_line_indent.unwrap_or(0.0).min(0.0);
        let end = self.right_indent.unwrap_or(0.0);
        if self.right_to_left() {
            (end, start)
        } else {
            (start, end)
        }
    }

    /// Whether one box stands around both. Their shading and the line between
    /// them may differ.
    pub(super) fn same_decoration(&self, other: &Self) -> bool {
        self.borders.lines == other.borders.lines
            && self.borders.space[..4] == other.borders.space[..4]
            && self.frame == other.frame
            && {
                let (one, two) = (self.decorated_indents(), other.decorated_indents());
                (one.0 - two.0).abs() < 0.01 && (one.1 - two.1).abs() < 0.01
            }
    }

    /// Whether the left indent is given in characters.
    pub(super) fn has_left_characters(&self) -> bool {
        self.left_chars.is_some()
    }

    /// Turns indents given in characters into points. The first line goes by
    /// the first characters of the text, `width` wide, the others by the
    /// paragraph's own size of text; the character grid adds to both.
    pub(super) fn settle_indents(&mut self, width: Option<f64>, grid: f64) {
        let size = self.font_size.unwrap_or(11.0) + grid;
        let (left, first) = (self.left_chars.take(), self.first_line_chars.take());
        let twips = self.first_line_indent.unwrap_or(0.0);
        if let Some(characters) = first {
            self.first_line_indent = Some(characters * width.map_or(size, |width| width + grid));
        }
        let hanging = -self.first_line_indent.unwrap_or(0.0).min(0.0);
        if let Some(characters) = left {
            // They count up to the first line where that hangs out.
            self.left_indent = Some(characters * size + hanging);
        } else if first.is_some_and(|characters| characters < 0.0)
            && let Some(left) = self.left_indent.filter(|_| twips < 0.0)
        {
            self.left_indent = Some((left - hanging).max(0.0) + hanging);
        }
        if let Some(characters) = self.right_chars.take() {
            self.right_indent = Some(characters * size);
        }
    }
}

/// `<w:sz>` in points.
fn half_points(start: &quick_xml::events::BytesStart<'_>) -> f64 {
    (parse_i64(attribute(start, b"val"), 22) as f64 / 2.0).clamp(0.5, 1_638.0)
}

fn toggle_attribute(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true" | "on"))
}

/// What a `<w:shd>` puts behind a text.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shading {
    /// Its fill, with the pattern's colour mixed in by the share of the area
    /// that the pattern covers.
    pub(super) color: String,
    pub(super) hatch: Option<Hatch>,
}

/// Stripes: eight rows of eight dots, the first dot in the highest bit.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Hatch {
    pub(super) rows: u64,
    pub(super) front: String,
    pub(super) back: Option<String>,
}

/// The stripes of a `<w:shd>`. The thin ones cover two dots of eight and the
/// others four.
fn hatch(pattern: &str) -> Option<u64> {
    const ROW: u64 = 0x0101_0101_0101_0101;
    /// Turns a row of dots by one dot for each row below.
    fn slant(row: u8, rising: bool) -> u64 {
        u64::from_be_bytes(std::array::from_fn(|index| {
            let by = u32::try_from(index).unwrap_or_default();
            if rising {
                row.rotate_left(by)
            } else {
                row.rotate_right(by)
            }
        }))
    }
    let (kind, thin) = match pattern.strip_prefix("thin") {
        Some(kind) => (kind, true),
        None => (pattern, false),
    };
    let dots: u8 = if thin { 0b11 } else { 0b1111 };
    let level = if thin {
        0xffff_0000_0000_0000
    } else {
        0xffff_ffff_0000_0000
    };
    let upright = ROW * u64::from(dots);
    let [rising, falling] = [slant(dots, true), slant(dots.reverse_bits(), false)];
    Some(match kind.to_ascii_lowercase().as_str() {
        "horzstripe" => level,
        "vertstripe" => upright,
        "diagstripe" => rising,
        "reversediagstripe" => falling,
        "horzcross" => level | upright,
        "diagcross" => rising | falling,
        _ => return None,
    })
}

/// What a `<w:shd>` says, or `None` for a clear one.
pub(super) fn shading_fill(start: &quick_xml::events::BytesStart<'_>) -> Option<Shading> {
    let color = |key: &[u8]| {
        attribute(start, key)
            .filter(|value| value != "auto")
            .and_then(|value| crate::svg::color::parse_rrggbb(value.trim()))
    };
    let hex = |[red, green, blue]: [u8; 3]| format!("#{red:02X}{green:02X}{blue:02X}");
    let pattern = attribute(start, b"val").unwrap_or_default();
    let rows = hatch(&pattern);
    let share = match rows {
        Some(rows) => f64::from(rows.count_ones()) / 64.0,
        None if pattern == "solid" => 1.0,
        None => pattern
            .strip_prefix("pct")
            .and_then(|percent| percent.parse::<f64>().ok())
            .map_or(0.0, |percent| (percent / 100.0).clamp(0.0, 1.0)),
    };
    let fill = color(b"fill");
    if share == 0.0 {
        return fill.map(|fill| Shading {
            color: hex(fill),
            hatch: None,
        });
    }
    let front = color(b"color").unwrap_or([0, 0, 0]);
    let back = fill.unwrap_or([255, 255, 255]);
    let mix = |index: usize| {
        (f64::from(back[index]) + (f64::from(front[index]) - f64::from(back[index])) * share)
            .round() as u8
    };
    Some(Shading {
        color: hex([mix(0), mix(1), mix(2)]),
        hatch: rows.map(|rows| Hatch {
            rows,
            front: hex(front),
            back: fill.map(hex),
        }),
    })
}

#[derive(Clone, Debug)]
pub(super) struct Styles {
    pub(super) default: ParagraphStyle,
    by_id: HashMap<String, ParagraphStyle>,
    /// The ids by the names, in lower case.
    ids: HashMap<String, String>,
    /// The id of the "Hyperlink" character style.
    hyperlink: Option<String>,
    /// The paragraph style marked `w:default`, usually Normal, which a
    /// paragraph without a `<w:pStyle>` has.
    default_paragraph: Option<String>,
    based_on: HashMap<String, String>,
    tables: HashMap<String, TableStyle>,
    /// The table style marked `w:default`, usually Normal Table.
    default_table: Option<String>,
    /// The file has a `<w:pPrDefault>`.
    spaced: bool,
}

/// What a `<w:style w:type="table">` gives a table, over what it says of
/// text in general.
#[derive(Clone, Debug, Default)]
pub(super) struct TableStyle {
    pub(super) borders: TableBorders,
    /// `<w:tblCellMar>` in points: top, left, bottom, right.
    pub(super) margins: [Option<f64>; 4],
    pub(super) indent: Option<f64>,
    pub(super) row_band: Option<usize>,
    pub(super) column_band: Option<usize>,
    pub(super) centered: Option<TextAnchor>,
    whole: TablePart,
    /// `<w:tblStylePr>` by its `w:type`, such as `firstRow` or `band1Horz`.
    parts: HashMap<String, TablePart>,
}

/// How some of a table's cells look.
#[derive(Clone, Debug, Default)]
pub(super) struct TablePart {
    pub(super) text: ParagraphStyle,
    /// `<w:shd>` of the cells: `Some(None)` for none.
    pub(super) fill: Option<Option<Shading>>,
    pub(super) borders: TableBorders,
}

impl TablePart {
    fn merge(&mut self, other: &Self) {
        self.text.merge(&other.text);
        if other.fill.is_some() {
            self.fill.clone_from(&other.fill);
        }
        self.borders.merge(&other.borders);
    }

    fn apply(&mut self, start: &quick_xml::events::BytesStart<'_>, name: &str, stack: &[String]) {
        match stack.last().map(String::as_str) {
            Some("tcBorders" | "tblBorders") => self.borders.apply(start, name),
            Some("tcPr" | "tblPr") if name == "shd" => self.fill = Some(shading_fill(start)),
            Some("tcPr" | "tblPr" | "trPr" | "tblCellMar" | "tcMar") => {}
            _ => apply_style_property(start, name, stack, &mut self.text),
        }
    }
}

impl TableStyle {
    fn merge(&mut self, other: &Self) {
        self.borders.merge(&other.borders);
        for (own, other) in self.margins.iter_mut().zip(other.margins) {
            *own = other.or(*own);
        }
        self.indent = other.indent.or(self.indent);
        self.row_band = other.row_band.or(self.row_band);
        self.column_band = other.column_band.or(self.column_band);
        self.centered = other.centered.or(self.centered);
        self.whole.merge(&other.whole);
        for (kind, part) in &other.parts {
            self.parts.entry(kind.clone()).or_default().merge(part);
        }
    }

    /// Reads a table property of the style itself.
    fn apply(&mut self, start: &quick_xml::events::BytesStart<'_>, name: &str, stack: &[String]) {
        match (stack.last().map(String::as_str), name) {
            (Some("tblBorders"), _) => self.borders.apply(start, name),
            (Some("tblCellMar"), _) => apply_cell_margin(&mut self.margins, start, name),
            (_, "tblInd") => self.indent = table_points(start),
            (_, "tblStyleRowBandSize") => {
                self.row_band = Some(parse_i64(attribute(start, b"val"), 1).max(0) as usize);
            }
            (_, "tblStyleColBandSize") => {
                self.column_band = Some(parse_i64(attribute(start, b"val"), 1).max(0) as usize);
            }
            (Some("tblPr"), "jc") => self.centered = table_alignment(start),
            _ => self.whole.apply(start, name, stack),
        }
    }

    /// The lines of all cells and of those that `kinds` name, in that order.
    pub(super) fn borders_of<'a>(
        &'a self,
        kinds: &'a [&str],
    ) -> impl Iterator<Item = (&'a str, &'a TableBorders)> {
        let parts = kinds
            .iter()
            .filter_map(|kind| Some((*kind, &self.parts.get(*kind)?.borders)));
        std::iter::once(("", &self.whole.borders)).chain(parts)
    }

    /// The look of the cells that `kinds` name, the first ones weakest.
    pub(super) fn cells(&self, kinds: &[&str]) -> TablePart {
        let mut result = self.whole.clone();
        for part in kinds.iter().filter_map(|kind| self.parts.get(*kind)) {
            result.merge(part);
        }
        result
    }
}

/// `<w:tblInd>` and its like in points, unless it is a share of something.
pub(super) fn table_points(start: &quick_xml::events::BytesStart<'_>) -> Option<f64> {
    if matches!(
        attribute(start, b"type").as_deref(),
        Some("pct" | "auto" | "nil")
    ) {
        return None;
    }
    attribute(start, b"w")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .map(|value| (value / TWIPS_PER_POINT).clamp(-1_584.0, 1_584.0))
}

/// `<w:jc>` of a table.
pub(super) fn table_alignment(start: &quick_xml::events::BytesStart<'_>) -> Option<TextAnchor> {
    Some(match attribute(start, b"val").as_deref()? {
        "center" => TextAnchor::Middle,
        "right" | "end" => TextAnchor::End,
        _ => TextAnchor::Start,
    })
}

/// One side of `<w:tblCellMar>` or `<w:tcMar>`: top, left, bottom, right.
pub(super) fn apply_cell_margin(
    margins: &mut [Option<f64>; 4],
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
) {
    let side = match name {
        "top" => 0,
        "left" | "start" => 1,
        "bottom" => 2,
        "right" | "end" => 3,
        _ => return,
    };
    if let Some(points) = table_points(start) {
        margins[side] = Some(points.max(0.0));
    }
}

impl Default for Styles {
    /// Today's blank document, which Word starts from where a file has no
    /// styles or names no defaults in them.
    fn default() -> Self {
        Self {
            default: ParagraphStyle {
                fonts: Fonts {
                    latin: Some("Aptos".into()),
                    ..Fonts::default()
                },
                font_size: Some(12.0),
                space_after: Some(8.0),
                line_spacing: Some(LineSpacing::Multiple(1.0)),
                look: Look {
                    kerning: Some(1.0),
                    complex_size: Some(12.0),
                    ..Look::default()
                },
                ..ParagraphStyle::default()
            },
            by_id: HashMap::new(),
            ids: HashMap::new(),
            hyperlink: None,
            default_paragraph: None,
            based_on: HashMap::new(),
            tables: HashMap::new(),
            default_table: None,
            spaced: false,
        }
    }
}

impl Styles {
    /// Gives paragraphs the spacing of today's blank document, 8 points
    /// after them and lines 1.16 times as tall. Word starts from it where the
    /// file names no `<w:pPrDefault>`.
    pub(super) fn use_blank_document(&mut self) {
        if !self.spaced {
            self.default.space_after = Some(8.0);
            self.default.line_spacing = Some(LineSpacing::Multiple(278.0 / 240.0));
        }
    }

    pub(super) fn parse(xml: &[u8], max_events: usize) -> Result<Self> {
        let mut styles = Self::default();
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut buffer = Vec::new();
        let mut stack = Vec::<String>::new();
        let mut current_id = None::<String>;
        let mut current_based_on = None::<String>;
        let mut current = ParagraphStyle::default();
        // A table style, and the `<w:tblStylePr>` in it being read.
        let mut table = None::<TableStyle>;
        let mut part = None::<(String, TablePart)>;
        let mut events = 0usize;
        loop {
            events += 1;
            if events > max_events {
                return Err(Error::LimitExceeded(
                    "styles.xml event limit exceeded".into(),
                ));
            }
            let event = reader.read_event_into(&mut buffer)?;
            let opened = matches!(event, Event::Start(_));
            match event {
                Event::Start(start) | Event::Empty(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    match name.as_str() {
                        "style" => {
                            current_id = attribute(&start, b"styleId");
                            let default =
                                toggle_attribute(attribute(&start, b"default").as_deref());
                            let kind = attribute(&start, b"type");
                            if default && kind.as_deref() == Some("paragraph") {
                                styles.default_paragraph.clone_from(&current_id);
                            }
                            table = (kind.as_deref() == Some("table")).then(TableStyle::default);
                            if default && table.is_some() {
                                styles.default_table.clone_from(&current_id);
                            }
                            current_based_on = None;
                            current = ParagraphStyle::default();
                        }
                        "docDefaults" => {
                            // A file that names its defaults starts from Word's
                            // own: 10 points and no space after a paragraph.
                            styles.default.fonts = Fonts::default();
                            styles.default.look = Look::default();
                            styles.default.font_size = Some(10.0);
                            styles.default.space_after = Some(0.0);
                        }
                        "pPrDefault" => styles.spaced = true,
                        "name"
                            if attribute(&start, b"val")
                                .is_some_and(|name| name.eq_ignore_ascii_case("hyperlink")) =>
                        {
                            styles.hyperlink.clone_from(&current_id);
                        }
                        "name" | "aliases" => {
                            if let (Some(id), Some(names)) =
                                (&current_id, attribute(&start, b"val"))
                            {
                                for name in names.split(',') {
                                    let name = name.trim().to_lowercase();
                                    styles.ids.entry(name).or_insert_with(|| id.clone());
                                }
                            }
                        }
                        "basedOn" if current_id.is_some() => {
                            current_based_on = attribute(&start, b"val");
                        }
                        // Pages of Apple writes empty ones, which never end.
                        "tblStylePr" if opened => {
                            part =
                                attribute(&start, b"type").map(|kind| (kind, TablePart::default()));
                        }
                        _ => {}
                    }
                    if let Some((_, part)) = part.as_mut() {
                        part.apply(&start, &name, &stack);
                    } else if let Some(table) = table.as_mut() {
                        table.apply(&start, &name, &stack);
                    } else {
                        apply_style_property(&start, &name, &stack, &mut current);
                    }
                    if opened {
                        stack.push(name);
                    }
                }
                Event::End(end) => {
                    match local_name(end.name().as_ref()) {
                        b"tblStylePr" => {
                            if let (Some(table), Some((kind, part))) = (table.as_mut(), part.take())
                            {
                                table.parts.insert(kind, part);
                            }
                        }
                        b"style" => {
                            if let Some(id) = current_id.take() {
                                if let Some(parent) = current_based_on.take() {
                                    styles.based_on.insert(id.clone(), parent);
                                }
                                if let Some(table) = table.take() {
                                    styles.tables.insert(id, table);
                                } else {
                                    styles.by_id.insert(id, current.clone());
                                }
                            }
                        }
                        b"docDefaults" => {
                            styles.default.merge(&current);
                            current = ParagraphStyle::default();
                        }
                        _ => {}
                    }
                    stack.pop();
                }
                Event::Eof => break,
                _ => {}
            }
            buffer.clear();
        }
        Ok(styles)
    }

    /// A table style with what the styles it is based on give, or `None`
    /// when no style of that name exists. Without a name it is the one the
    /// document uses for a table that names none.
    pub(super) fn table(&self, id: Option<&str>) -> Option<TableStyle> {
        let mut current = id.or(self.default_table.as_deref())?;
        if !self.tables.contains_key(current) {
            return None;
        }
        let mut chain = Vec::new();
        let mut visited = HashSet::new();
        while visited.insert(current.to_owned()) && chain.len() < 32 {
            chain.extend(self.tables.get(current));
            let Some(parent) = self.based_on.get(current) else {
                break;
            };
            current = parent;
        }
        let mut result = TableStyle::default();
        for style in chain.into_iter().rev() {
            result.merge(style);
        }
        Some(result)
    }

    /// The style `id` in a table whose style gives its text `table`, which
    /// stands between the document's defaults and the paragraph's style.
    pub(super) fn resolve_in(&self, id: &str, table: Option<&ParagraphStyle>) -> ParagraphStyle {
        let mut result = self.default.clone();
        if let Some(table) = table {
            result.merge(table);
        }
        let mut chain = Vec::new();
        let mut current = match &self.default_paragraph {
            Some(default) if !self.by_id.contains_key(id) => default.as_str(),
            _ => id,
        };
        let mut visited = HashSet::new();
        for _ in 0..32 {
            if !visited.insert(current.to_owned()) {
                break;
            }
            if let Some(style) = self.by_id.get(current) {
                chain.push(style);
            }
            let Some(parent) = self.based_on.get(current) else {
                break;
            };
            current = parent;
        }
        let mut own = ParagraphStyle::default();
        for style in chain.into_iter().rev() {
            if table.is_some() {
                own.merge(style);
            }
            if style.numbering_level.is_some()
                || style.numbering_id.as_ref().is_some_and(|id| id != "0")
            {
                let indents = [&mut result.left_indent, &mut result.first_line_indent];
                for (kept, indent) in result.below_list.iter_mut().zip(indents) {
                    *kept = indent.take().or(*kept);
                }
            }
            // Taken off the list of the style below it, a style loses the
            // indents too.
            let listed = |id: &String| id != "0";
            if style.numbering_id.as_deref() == Some("0")
                && result.numbering_id.as_ref().is_some_and(listed)
            {
                result.below_list = [None, None];
                result.left_indent = None;
                result.first_line_indent = None;
            }
            result.merge(style);
        }
        if let Some(table) = table {
            // What the table's style and the paragraph's both switch on is off.
            for (at, toggle) in result.toggles().into_iter().enumerate() {
                let on = |style: &ParagraphStyle| *style.clone().toggles()[at] == Some(true);
                if on(table) && on(&own) && !on(&self.default) {
                    *toggle = Some(false);
                }
            }
        }
        result
    }

    pub(super) fn is_hyperlink(&self, id: &str) -> bool {
        self.hyperlink.as_deref() == Some(id)
    }

    /// What a character style and the ones it is based on give a run.
    /// The id of the style that a field calls `name`: a number means a
    /// heading of that level.
    pub(super) fn id_of(&self, name: &str) -> Option<String> {
        let name = match name.parse::<u8>() {
            Ok(level) => format!("heading {level}"),
            Err(_) => name.to_lowercase(),
        };
        self.ids.get(&name).cloned()
    }

    pub(super) fn character(&self, id: &str) -> ParagraphStyle {
        let mut chain = Vec::new();
        let mut current = id;
        let mut visited = HashSet::new();
        while visited.insert(current.to_owned()) && chain.len() < 32 {
            chain.extend(self.by_id.get(current));
            let Some(parent) = self.based_on.get(current) else {
                break;
            };
            current = parent;
        }
        let mut result = ParagraphStyle::default();
        for style in chain.into_iter().rev() {
            result.merge(style);
        }
        result
    }

    /// The style of a paragraph that names none.
    pub(super) fn normal(&self) -> Option<&str> {
        self.default_paragraph.as_deref()
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Numbering {
    instances: HashMap<String, String>,
    levels: HashMap<(String, usize), NumberLevel>,
    /// `<w:lvlOverride><w:lvl>` of a `<w:num>`: levels of its own.
    own_levels: HashMap<(String, usize), NumberLevel>,
    /// `<w:startOverride>` of a `<w:num>`, by number and level.
    restarts: HashMap<(String, usize), usize>,
    /// `<w:pStyle>` of a level: the level a style's `<w:numPr>` stands for
    /// when it names none.
    style_levels: HashMap<(String, String), usize>,
    /// `<w:numPicBullet>`, by its number.
    pub(super) pictures: HashMap<String, PictureBullet>,
}

/// A picture that stands before the paragraphs of a list.
#[derive(Clone, Debug, Default)]
pub(super) struct PictureBullet {
    pub(super) relationship: String,
    /// Its width over its height.
    pub(super) ratio: f64,
    /// Once it is read.
    pub(super) href: String,
}

/// Where each list stands while a document is laid out.
#[derive(Clone, Debug, Default)]
pub(super) struct NumberingCounters {
    /// The last value of each level, by abstract list: two `<w:num>` of the
    /// same list go on counting from each other.
    values: HashMap<(String, usize), usize>,
    /// The levels of each `<w:num>` met so far; one with a start of its own
    /// restarts the level where it first comes up, and leaves those above.
    met: HashSet<(String, usize)>,
}

#[derive(Clone, Debug)]
pub(super) struct NumberLevel {
    format: String,
    text: String,
    start: usize,
    pub(super) left_indent: Option<f64>,
    /// Negative for `w:hanging`.
    pub(super) first_line_indent: Option<f64>,
    /// `<w:isLgl>`: every number in the text is a plain figure.
    legal: bool,
    /// The font of the level's `<w:rPr>`, which draws a bullet such as
    /// Word's default Symbol `U+F0B7`.
    font: Option<String>,
    /// The level's `<w:rPr>`, which formats the number.
    pub(super) text_style: ParagraphStyle,
    /// `<w:suff>`: what follows the number. Word's default is a tab, which
    /// takes the text to the hanging indent.
    pub(super) suffix: &'static str,
    /// `<w:lvlJc>`: how much of the number stands left of the indent, from 0
    /// to 1.
    pub(super) back: f64,
    /// `<w:lvlPicBulletId>`.
    picture: Option<String>,
    /// `<w:lvlRestart>`: a number counts anew after one of this many levels
    /// from the first. Without it, it does after one of any level before it.
    restart: Option<usize>,
}

impl Default for NumberLevel {
    fn default() -> Self {
        Self {
            format: "decimal".into(),
            text: "%1.".into(),
            start: 1,
            left_indent: None,
            first_line_indent: None,
            legal: false,
            font: None,
            text_style: ParagraphStyle::default(),
            suffix: "\t",
            back: 0.0,
            picture: None,
            restart: None,
        }
    }
}

impl PictureBullet {
    fn read(&mut self, start: &quick_xml::events::BytesStart<'_>) {
        let id = match local_name(start.name().as_ref()) {
            b"imagedata" => attribute(start, b"id"),
            b"blip" => attribute(start, b"embed"),
            b"shape" => {
                let style = attribute(start, b"style").unwrap_or_default();
                let length = |name: &str| {
                    style.split(';').find_map(|part| {
                        let (key, value) = part.split_once(':')?;
                        let value = value.trim().strip_suffix("pt")?;
                        (key.trim() == name).then(|| value.parse::<f64>().ok())?
                    })
                };
                if let (Some(width), Some(height)) = (length("width"), length("height"))
                    && width > 0.0
                    && height > 0.0
                {
                    self.ratio = (width / height).clamp(0.05, 20.0);
                }
                None
            }
            _ => None,
        };
        if let Some(id) = id
            && self.relationship.is_empty()
        {
            self.relationship = id;
        }
    }
}

impl Numbering {
    /// The picture that stands before a paragraph at this level.
    pub(super) fn picture(&self, number_id: &str, level: usize) -> Option<&PictureBullet> {
        let id = self.level(number_id, level)?.picture.as_ref()?;
        self.pictures
            .get(id)
            .filter(|picture| !picture.href.is_empty())
    }

    pub(super) fn parse(xml: &[u8], max_events: usize) -> Result<Self> {
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut buffer = Vec::new();
        let mut result = Self::default();
        let mut abstract_id = None::<String>;
        let mut level = None::<(usize, NumberLevel)>;
        let mut number_id = None::<String>;
        let mut override_level = 0usize;
        // `<w:numStyleLink>`: a list that has the levels of the one whose
        // `<w:styleLink>` names the same numbering style.
        let mut linked = HashMap::<String, String>::new();
        let mut styled = HashMap::<String, String>::new();
        let mut in_run_properties = false;
        let mut picture = None::<(String, PictureBullet)>;
        let mut events = 0usize;
        loop {
            events += 1;
            if events > max_events {
                return Err(Error::LimitExceeded(
                    "DOCX numbering.xml event limit exceeded".into(),
                ));
            }
            match reader.read_event_into(&mut buffer)? {
                Event::Start(start) | Event::Empty(start) => {
                    if in_run_properties && let Some((_, level)) = level.as_mut() {
                        let name =
                            String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                        apply_style_property(
                            &start,
                            &name,
                            &["lvl".to_owned(), "rPr".to_owned()],
                            &mut level.text_style,
                        );
                    }
                    if let Some((_, picture)) = picture.as_mut() {
                        picture.read(&start);
                    }
                    match local_name(start.name().as_ref()) {
                        b"rPr" => in_run_properties = true,
                        b"numPicBullet" => {
                            picture = attribute(&start, b"numPicBulletId")
                                .map(|id| (id, PictureBullet::default()));
                        }
                        b"lvlPicBulletId" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.picture = attribute(&start, b"val");
                            }
                        }
                        b"abstractNum" => abstract_id = attribute(&start, b"abstractNumId"),
                        b"lvl" => {
                            level = Some((
                                parse_i64(attribute(&start, b"ilvl"), 0).max(0) as usize,
                                NumberLevel::default(),
                            ));
                        }
                        b"start" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.start =
                                    parse_i64(attribute(&start, b"val"), 1).max(0) as usize;
                            }
                        }
                        b"numFmt" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.format =
                                    attribute(&start, b"val").unwrap_or_else(|| "decimal".into());
                            }
                        }
                        b"lvlText" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.text =
                                    attribute(&start, b"val").unwrap_or_else(|| "%1.".into());
                            }
                        }
                        b"ind" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.left_indent = attribute(&start, b"left")
                                    .or_else(|| attribute(&start, b"start"))
                                    .and_then(|value| value.parse::<f64>().ok())
                                    .map(|value| value / TWIPS_PER_POINT);
                                level.first_line_indent = first_line_twips(&start);
                            }
                        }
                        b"rFonts" => {
                            if let Some((_, level)) = level.as_mut() {
                                let fonts = [b"ascii".as_slice(), b"hAnsi".as_slice()]
                                    .map(|name| attribute(&start, name));
                                let [ascii, beyond] = fonts;
                                // A bullet like “·” is no letter of ASCII.
                                let is_beyond =
                                    |character| ('\u{a1}'..='\u{ff}').contains(&character);
                                level.font = if level.text.chars().any(is_beyond) {
                                    beyond.or(ascii)
                                } else {
                                    ascii.or(beyond)
                                };
                            }
                        }
                        b"lvlJc" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.back = match attribute(&start, b"val").as_deref() {
                                    Some("center") => 0.5,
                                    Some("right" | "end") => 1.0,
                                    _ => 0.0,
                                };
                            }
                        }
                        b"lvlRestart" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.restart =
                                    attribute(&start, b"val").and_then(|value| value.parse().ok());
                            }
                        }
                        b"suff" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.suffix = match attribute(&start, b"val").as_deref() {
                                    Some("space") => " ",
                                    Some("nothing") => "",
                                    _ => "\t",
                                };
                            }
                        }
                        b"pStyle" => {
                            if let (Some(id), Some((index, _)), Some(style)) =
                                (&abstract_id, &level, attribute(&start, b"val"))
                            {
                                result.style_levels.insert((id.clone(), style), *index);
                            }
                        }
                        b"isLgl" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.legal = toggle_value(&start);
                            }
                        }
                        b"lvlOverride" => {
                            override_level =
                                parse_i64(attribute(&start, b"ilvl"), 0).max(0) as usize;
                        }
                        b"startOverride" => {
                            if let Some(number_id) = &number_id {
                                result.restarts.insert(
                                    (number_id.clone(), override_level),
                                    parse_i64(attribute(&start, b"val"), 1).max(0) as usize,
                                );
                            }
                        }
                        b"numStyleLink" | b"styleLink" => {
                            if let (Some(id), Some(style)) =
                                (&abstract_id, attribute(&start, b"val"))
                            {
                                if local_name(start.name().as_ref()) == b"styleLink" {
                                    styled.insert(style, id.clone());
                                } else {
                                    linked.insert(id.clone(), style);
                                }
                            }
                        }
                        b"num" => number_id = attribute(&start, b"numId"),
                        b"abstractNumId" if number_id.is_some() => {
                            if let (Some(number_id), Some(target)) =
                                (number_id.as_ref(), attribute(&start, b"val"))
                            {
                                result.instances.insert(number_id.clone(), target);
                            }
                        }
                        _ => {}
                    }
                }
                Event::End(end) => match local_name(end.name().as_ref()) {
                    b"rPr" => in_run_properties = false,
                    b"numPicBullet" => result.pictures.extend(picture.take()),
                    b"lvl" => {
                        if let Some((index, level)) = level.take() {
                            if let Some(id) = &abstract_id {
                                result.levels.insert((id.clone(), index), level);
                            } else if let Some(id) = &number_id {
                                result.own_levels.insert((id.clone(), index), level);
                            }
                        }
                    }
                    b"abstractNum" => abstract_id = None,
                    b"num" => number_id = None,
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
            buffer.clear();
        }
        // It counts by itself.
        for (list, style) in linked {
            let Some(target) = styled.get(&style) else {
                continue;
            };
            let levels = result.levels.iter();
            let levels = levels
                .filter(|((id, _), _)| id == target)
                .map(|((_, index), level)| ((list.clone(), *index), level.clone()))
                .collect::<Vec<_>>();
            result.levels.extend(levels);
            let styles = result.style_levels.iter();
            let styles = styles
                .filter(|((id, _), _)| id == target)
                .map(|((_, style), level)| ((list.clone(), style.clone()), *level))
                .collect::<Vec<_>>();
            result.style_levels.extend(styles);
        }
        Ok(result)
    }

    /// Whether two numbers count in the same list.
    pub(super) fn is_same_list(&self, one: &str, other: &str) -> bool {
        let list = |id: &str| self.instances.get(id);
        list(one).is_some() && list(one) == list(other)
    }

    pub(super) fn level(&self, number_id: &str, level: usize) -> Option<&NumberLevel> {
        let abstract_id = self.instances.get(number_id)?;
        self.own_levels
            .get(&(number_id.to_owned(), level))
            .or_else(|| self.levels.get(&(abstract_id.clone(), level)))
            .or_else(|| self.levels.get(&(abstract_id.clone(), 0)))
    }

    /// The level a style numbers its paragraphs with when its `<w:numPr>`
    /// names none.
    pub(super) fn style_level(&self, number_id: &str, style_id: &str) -> Option<usize> {
        let list = self.instances.get(number_id)?;
        self.style_levels
            .get(&(list.clone(), style_id.to_owned()))
            .copied()
    }

    pub(super) fn marker(
        &self,
        number_id: &str,
        level: usize,
        counters: &mut NumberingCounters,
    ) -> Option<String> {
        let specification = self.level(number_id, level)?;
        let list = self.instances.get(number_id)?;
        let counted = (number_id.to_owned(), level);
        if let Some(start) = self.restarts.get(&counted)
            && counters.met.insert(counted)
        {
            counters
                .values
                .insert((list.clone(), level), start.wrapping_sub(1));
        }
        let counters = &mut counters.values;
        counters.retain(|(id, item_level), _| {
            let restart = self
                .level(number_id, *item_level)
                .and_then(|item| item.restart);
            id != list || *item_level <= level || restart.is_some_and(|levels| level >= levels)
        });
        let counter = counters
            .entry((list.clone(), level))
            .or_insert(specification.start.wrapping_sub(1));
        *counter = counter.wrapping_add(1);
        if specification.format == "bullet" {
            return Some(symbol_font_bullet(
                specification.font.as_deref(),
                &specification.text,
            ));
        }
        let mut marker = specification.text.clone();
        for referenced_level in 0..9 {
            let placeholder = format!("%{}", referenced_level + 1);
            if !marker.contains(&placeholder) {
                continue;
            }
            let referenced = self.level(number_id, referenced_level)?;
            let value = counters
                .get(&(list.clone(), referenced_level))
                .copied()
                .unwrap_or(referenced.start);
            let format = if specification.legal {
                "decimal"
            } else {
                referenced.format.as_str()
            };
            marker = marker.replace(&placeholder, &format_list_number(value, format));
        }
        Some(marker)
    }
}

pub(crate) fn format_list_number(value: usize, format: &str) -> String {
    match format {
        "lowerLetter" => alphabetic_number(value, false),
        "upperLetter" => alphabetic_number(value, true),
        "lowerRoman" => roman_number(value).to_ascii_lowercase(),
        "upperRoman" => roman_number(value),
        "none" => String::new(),
        "ideographTraditional" => cycle(value, "甲乙丙丁戊己庚辛壬癸"),
        "ideographZodiac" => cycle(value, "子丑寅卯辰巳午未申酉戌亥"),
        "numberInDash" => format!("- {value} -"),
        "ordinal" => ordinal(value),
        "japaneseLegal" => legal_number(value),
        "koreanCounting" | "koreanDigital" => value.to_string(),
        "chicago" => ["*", "†", "‡", "§"][value.saturating_sub(1) % 4]
            .repeat(value.saturating_sub(1) / 4 + 1),
        "decimalZero" => format!("{value:02}"),
        "decimalFullWidth" | "decimalFullWidth2" => full_width_number(value),
        "decimalEnclosedCircle" | "decimalEnclosedCircleChinese" => enclosed_number(
            value,
            &[(1, 20, 0x2460), (21, 35, 0x3251), (36, 50, 0x32B1)],
        ),
        "decimalEnclosedParen" => enclosed_number(value, &[(1, 20, 0x2474)]),
        "decimalEnclosedFullstop" => enclosed_number(value, &[(1, 20, 0x2488)]),
        "ideographEnclosedCircle" => enclosed_number(value, &[(1, 10, 0x3280)]),
        "aiueo" | "aiueoFullWidth" => letter_of(value, AIUEO),
        "iroha" | "irohaFullWidth" => letter_of(value, IROHA),
        "ideographDigital"
        | "japaneseDigitalTenThousand"
        | "taiwaneseDigital"
        | "koreanDigital2" => value
            .to_string()
            .bytes()
            .filter_map(|digit| IDEOGRAPHS.chars().nth(usize::from(digit - b'0')))
            .collect(),
        "japaneseCounting"
        | "chineseCounting"
        | "chineseCountingThousand"
        | "taiwaneseCounting"
        | "taiwaneseCountingThousand" => counting_number(value),
        _ => value.to_string(),
    }
}

const AIUEO: &str =
    "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワヲン";
const IROHA: &str = "イロハニホヘトチリヌルヲワカヨタレソツネナラムウヰノオクヤマケフコエテアサキユメミシヱヒモセスン";
const IDEOGRAPHS: &str = "〇一二三四五六七八九";

/// The value's letter, round again after the last one.
fn letter_of(value: usize, letters: &str) -> String {
    let Some(index) = value.checked_sub(1) else {
        return String::new();
    };
    letters
        .chars()
        .nth(index % letters.chars().count())
        .into_iter()
        .collect()
}

/// The value's sign in a cycle of them; plain figures past its end.
fn cycle(value: usize, signs: &str) -> String {
    value
        .checked_sub(1)
        .and_then(|index| signs.chars().nth(index))
        .map_or_else(|| value.to_string(), String::from)
}

fn ordinal(value: usize) -> String {
    let suffix = match (value % 10, value % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{value}{suffix}")
}

/// 壱, 弐, 参, 壱拾, 弐拾壱: the numbers of contracts, up to 9,999.
fn legal_number(value: usize) -> String {
    if value == 0 || value > 9_999 {
        return value.to_string();
    }
    let digits: Vec<char> = "壱弐参四伍六七八九".chars().collect();
    let mut output = String::new();
    for (unit, name) in [(1_000, "阡"), (100, "百"), (10, "拾"), (1, "")] {
        let count = value / unit % 10;
        if count > 0 {
            output.extend(digits.get(count - 1));
            output.push_str(name);
        }
    }
    output
}

fn full_width_number(value: usize) -> String {
    value
        .to_string()
        .bytes()
        .filter_map(|digit| char::from_u32(0xFF10 + u32::from(digit - b'0')))
        .collect()
}

/// A number drawn as one character, from Unicode's runs of them (first
/// value, last value, first character); plain figures outside those.
fn enclosed_number(value: usize, runs: &[(usize, usize, u32)]) -> String {
    runs.iter()
        .find(|(first, last, _)| (*first..=*last).contains(&value))
        .and_then(|(first, _, character)| char::from_u32(character + (value - first) as u32))
        .map_or_else(|| value.to_string(), String::from)
}

/// 一, 十, 十一, 二十, 百二十三: up to 9,999, and digit by digit past it.
fn counting_number(value: usize) -> String {
    let digit = |digit: usize| IDEOGRAPHS.chars().nth(digit).into_iter();
    if value == 0 || value > 9_999 {
        return format_list_number(value, "ideographDigital");
    }
    let mut output = String::new();
    for (unit, name) in [(1_000, "千"), (100, "百"), (10, "十"), (1, "")] {
        let count = value / unit % 10;
        if count > 1 || (count == 1 && unit == 1) {
            output.extend(digit(count));
        }
        if count > 0 {
            output.push_str(name);
        }
    }
    output
}

/// `w:firstLine`, or `w:hanging` as a negative indent, in points.
fn first_line_twips(start: &quick_xml::events::BytesStart<'_>) -> Option<f64> {
    let points = |key: &[u8]| {
        attribute(start, key)
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .map(|value| value / TWIPS_PER_POINT)
    };
    points(b"hanging")
        .map(|value| -value)
        .or_else(|| points(b"firstLine"))
}

fn alphabetic_number(mut value: usize, uppercase: bool) -> String {
    if value == 0 {
        return String::new();
    }
    let mut output = Vec::new();
    while value > 0 {
        value -= 1;
        let base = if uppercase { b'A' } else { b'a' };
        output.push((base + (value % 26) as u8) as char);
        value /= 26;
    }
    output.into_iter().rev().collect()
}

fn roman_number(mut value: usize) -> String {
    let mut output = String::new();
    for (number, numeral) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while value >= number {
            output.push_str(numeral);
            value -= number;
        }
    }
    output
}

/// Reads a child of `<w:rPr>`.
fn apply_text_property(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    style: &mut ParagraphStyle,
) {
    // The properties of the paragraph mark do not reach the text; an empty
    // line is as tall as its mark.
    if in_paragraph_mark(stack) {
        if name == "sz" {
            style.mark_size = Some(half_points(start));
        }
        return;
    }
    match name {
        "rFonts" => style.fonts.merge(&Fonts::read(start)),
        "sz" => style.font_size = Some(half_points(start)),
        "b" => style.bold = Some(toggle_value(start)),
        "i" => style.italic = Some(toggle_value(start)),
        "u" => {
            style.underline = underline_value(start).or(style.underline);
            style.look.apply(start, name);
        }
        "strike" | "dstrike" => style.strike = Some(toggle_value(start)),
        "vanish" => style.hidden = Some(toggle_value(start)),
        "caps" => style.caps = Some(toggle_value(start)),
        "vertAlign" => style.vertical_alignment = attribute(start, b"val"),
        "color" => {
            if let Some(value) = attribute(start, b"val") {
                style.color = Some((value != "auto").then(|| color_from_hex(&value, "#000000")));
            }
        }
        _ => {
            style.look.apply(start, name);
        }
    }
}

pub(super) fn apply_style_property(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    style: &mut ParagraphStyle,
) {
    if stack.last().is_some_and(|item| item == "rPr") {
        apply_text_property(start, name, stack, style);
        return;
    }
    // What is inside of `<w14:textOutline>` and the others.
    if stack.iter().any(|item| item == "rPr") && is_effect(start) {
        if !in_paragraph_mark(stack) {
            style.look.effects.apply(start, name);
        }
        return;
    }
    match name {
        "jc" => {
            let (alignment, justified) = match attribute(start, b"val").as_deref() {
                Some("center") => (TextAnchor::Middle, Justified::No),
                Some("right" | "end") => (TextAnchor::End, Justified::No),
                Some("distribute" | "thaiDistribute") => (TextAnchor::Start, Justified::All),
                Some("both" | "lowKashida" | "mediumKashida" | "highKashida") => {
                    (TextAnchor::Start, Justified::AllButLast)
                }
                _ => (TextAnchor::Start, Justified::No),
            };
            style.alignment = Some(alignment);
            style.justified = Some(justified);
        }
        // A `<w:bidi>` in a section break's `<w:sectPr>` orders the columns,
        // not the text.
        "bidi"
            if stack.iter().any(|item| item == "pPr")
                && !stack.iter().any(|item| item == "sectPr") =>
        {
            style.bidi = Some(toggle_value(start));
        }
        "tab" if stack.iter().any(|item| item == "tabs") => {
            // Word keeps at most 64 stops a paragraph; a hostile list of
            // thousands would make every merge below quadratic.
            if style.tabs.len() >= MAX_TAB_STOPS {
                return;
            }
            let kind = match attribute(start, b"val").as_deref() {
                Some("center") => TabKind::Center,
                Some("right" | "end") => TabKind::Right,
                Some("decimal") => TabKind::Decimal,
                Some("clear") => TabKind::Clear,
                // A bar tab draws a rule rather than stopping text; it is
                // not drawn, and text does not stop at it.
                Some("bar") => return,
                _ => TabKind::Left,
            };
            let leader = match attribute(start, b"leader").as_deref() {
                Some("dot" | "middleDot") => TabLeader::Dot,
                Some("hyphen") => TabLeader::Hyphen,
                Some("underscore" | "heavy") => TabLeader::Underscore,
                _ => TabLeader::None,
            };
            let position = parse_i64(attribute(start, b"pos"), 0) as f64 / TWIPS_PER_POINT;
            style.merge(&ParagraphStyle {
                tabs: vec![TabStop {
                    position,
                    kind,
                    leader,
                }],
                ..ParagraphStyle::default()
            });
            // `merge` drops a `clear` stop once it has removed its target, but
            // a style's own `clear` must still reach the styles it is merged
            // into later, so keep it in this style's list.
            if kind == TabKind::Clear {
                style.tabs.push(TabStop {
                    position,
                    kind,
                    leader,
                });
            }
        }
        "spacing" => {
            let space = |key: &[u8]| {
                attribute(start, key)
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite())
                    .map(|value| (value / TWIPS_PER_POINT).clamp(0.0, 1_584.0))
            };
            if let Some(space) = space(b"before") {
                style.space_before = Some(space);
            }
            if let Some(space) = space(b"after") {
                style.space_after = Some(space);
            }
            let automatic = |key: &[u8]| {
                attribute(start, key).map(|value| toggle_attribute(Some(value.as_str())))
            };
            style.automatic_before = automatic(b"beforeAutospacing").or(style.automatic_before);
            style.automatic_after = automatic(b"afterAutospacing").or(style.automatic_after);
            let rule = attribute(start, b"lineRule");
            let line = attribute(start, b"line")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .map(|value| match rule.as_deref() {
                    Some("exact") => LineSpacing::Exact((value / TWIPS_PER_POINT).max(1.0)),
                    Some("atLeast") => LineSpacing::AtLeast((value / TWIPS_PER_POINT).max(0.0)),
                    _ => LineSpacing::Multiple((value / 240.0).max(0.06)),
                });
            if line.is_some() {
                style.line_spacing = line;
            }
        }
        "textDirection" if stack.iter().any(|item| item == "pPr") => {
            style.text_direction =
                attribute(start, b"val").and_then(|value| TextFlow::from_value(&value));
        }
        "framePr" => {
            let names = Frame::NAMES
                .iter()
                .filter_map(|name| Some((*name, attribute(start, name.as_bytes())?)))
                .collect();
            style.set_frame(names);
        }
        "numId" if stack.last().is_some_and(|item| item == "numPr") => {
            style.numbering_id = attribute(start, b"val");
        }
        "ilvl" if stack.last().is_some_and(|item| item == "numPr") => {
            style.numbering_level = Some(parse_i64(attribute(start, b"val"), 0).max(0) as usize);
        }
        "shd" if stack.last().is_some_and(|item| item == "pPr") => {
            style.shading = Some(shading_fill(start));
        }
        _ if stack.last().is_some_and(|item| item == "pBdr") => style.borders.apply(start, name),
        "keepNext" if stack.last().is_some_and(|item| item == "pPr") => {
            style.keep_next = Some(toggle_value(start));
        }
        "pageBreakBefore" if stack.last().is_some_and(|item| item == "pPr") => {
            style.page_break_before = Some(toggle_value(start));
        }
        "keepLines" if stack.last().is_some_and(|item| item == "pPr") => {
            style.keep_lines = Some(toggle_value(start));
        }
        "suppressLineNumbers" if stack.last().is_some_and(|item| item == "pPr") => {
            style.uncounted = Some(toggle_value(start));
        }
        "widowControl" if stack.last().is_some_and(|item| item == "pPr") => {
            style.widow_control = Some(toggle_value(start));
        }
        "contextualSpacing" if stack.last().is_some_and(|item| item == "pPr") => {
            style.contextual_spacing = Some(toggle_value(start));
        }
        "textAlignment" if stack.last().is_some_and(|item| item == "pPr") => {
            style.stands = Some(match attribute(start, b"val").as_deref() {
                Some("top") => Stands::Top,
                Some("center") => Stands::Center,
                Some("bottom") => Stands::Bottom,
                _ => Stands::Baseline,
            });
        }
        "overflowPunct" => style.overflows = Some(toggle_value(start)),
        "autoSpaceDE" => style.apart_from_letters = Some(toggle_value(start)),
        "autoSpaceDN" => style.apart_from_digits = Some(toggle_value(start)),
        "snapToGrid" if stack.last().is_some_and(|item| item == "pPr") => {
            style.snap_to_grid = Some(toggle_value(start));
        }
        "ind" => {
            // Word writes 22 inches where the indent hangs on the characters.
            const UNKNOWN: f64 = 31_680.0 / TWIPS_PER_POINT;
            let left = attribute(start, b"left")
                .or_else(|| attribute(start, b"start"))
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value / TWIPS_PER_POINT);
            style.left_indent = left.filter(|value| *value < UNKNOWN);
            style.right_indent = attribute(start, b"right")
                .or_else(|| attribute(start, b"end"))
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value / TWIPS_PER_POINT);
            style.first_line_indent = first_line_twips(start).filter(|value| value.abs() < UNKNOWN);
            // Word writes an indent in characters beside the twips it came
            // to, and goes by the characters. They are in hundredths, and 0
            // stands for "not in characters".
            let characters = |key: &[u8]| {
                attribute(start, key)
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite() && *value != 0.0)
                    .map(|value| value / 100.0)
            };
            style.left_chars = characters(b"leftChars").or_else(|| characters(b"startChars"));
            style.right_chars = characters(b"rightChars").or_else(|| characters(b"endChars"));
            style.first_line_chars = characters(b"hangingChars")
                .map(|value| -value)
                .or_else(|| characters(b"firstLineChars"));
            if left.is_some()
                && style.left_indent.is_none()
                && style.left_chars.is_none()
                && style.first_line_chars.is_some_and(|value| value < 0.0)
            {
                // The first line starts at the margin then.
                style.left_chars = Some(0.0);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::format_list_number;

    #[test]
    fn list_numbers_take_the_forms_japanese_documents_use() {
        for (format, value, expected) in [
            ("decimalEnclosedCircle", 1, "①"),
            ("decimalEnclosedCircle", 21, "㉑"),
            ("decimalEnclosedCircle", 50, "㊿"),
            ("decimalEnclosedCircle", 51, "51"),
            ("decimalFullWidth", 12, "１２"),
            ("aiueoFullWidth", 1, "ア"),
            ("aiueoFullWidth", 46, "ン"),
            ("iroha", 3, "ハ"),
            ("japaneseCounting", 10, "十"),
            ("japaneseCounting", 21, "二十一"),
            ("japaneseCounting", 110, "百十"),
            ("ideographDigital", 10, "一〇"),
            ("decimalZero", 3, "03"),
            ("none", 3, ""),
            ("lowerLetter", 27, "aa"),
            ("ideographTraditional", 2, "乙"),
            ("ideographZodiac", 12, "亥"),
            ("japaneseLegal", 21, "弐拾壱"),
        ] {
            assert_eq!(format_list_number(value, format), expected, "{format}");
        }
    }
}
