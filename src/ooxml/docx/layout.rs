//! Lays a Word document out on pages.

mod feet;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::ops::Range;

use self::feet::{FootNote, MOST_TRIES, NoteColumns, NoteCounts, count_by_page, filled, learn};
use super::background::Background;
use super::drawing::{shift_masks, shift_node};
use super::equation::{Equation, Ink, Step};
use super::model::{
    Anchor, Between, Block, BorderKind, BorderLine, COLUMN_BREAK, Content, DocumentModel, Drawing,
    LineRestart, LineSpacing, OBJECT, Object, PAGE_BREAK, PageSetup, Paragraph, Position, Rule,
    Side, StoryReferences, TextFlow, Wrap,
};
use super::references::StyleTexts;
use super::run::{Run, Stands, is_private, is_symbol_font};
use super::styles::{
    Frame, Justified, Numbering, NumberingCounters, ParagraphStyle, Shading, TabLeader,
    format_list_number,
};
use super::text::{
    Beside, Glyphs, Line, LineEnd, LinePlace, LineRoom, LineSegment, distribute,
    embed_right_to_left, is_tab, justify, line_metrics, line_room, place_line, run_width,
    runs_width, split_at_rubies, squeeze_into, text_runs, without_last_underline,
};
use super::{
    COUNT_FIELD_END, COUNT_FIELD_START, MAX_PAGE_POINTS, NOTE_FIELD_END, NOTE_FIELD_START,
    NOTE_NUMBER, PAGE_FIELD_MARKER, STYLE_FIELD_START, Settings, deduplicate, fmt,
};
use crate::convert::PageConsumer;
use crate::error::{Error, Result};
use crate::ir::{
    ClipPath, IDENTITY, LineCap, MaskDefinition, Matrix, Node, Page, Paint, SourceMeta, Stroke,
    TextAnchor, TilingPatternDefinition, compose,
};
use crate::ooxml::font_metrics::{is_cjk, is_known};
use crate::ooxml::pptx::embedded::TextBoxPlace;
use crate::ooxml::pptx::pattern_dots;
use crate::ooxml::vertical_text::{
    HORIZONTAL_IN_VERTICAL_START, settle_horizontal_in_vertical, turn_node,
};

/// The narrowest gap beside a picture that Word sets text in, an inch.
pub(super) const NARROWEST_GAP: f64 = 72.0;
/// What the paragraph with the rule over the footnotes goes by among them.
pub(super) const NOTE_SEPARATOR: &str = "separator";

/// And what stands below a part of a note that goes on on the next page.
pub(super) const NOTE_GOES_ON: &str = "continuationNotice";

/// The notes of a document by their ids.
#[derive(Default)]
pub(super) struct Notes {
    pub(super) footnotes: HashMap<String, Vec<Block>>,
    pub(super) endnotes: HashMap<String, Vec<Block>>,
    pub(super) comments: HashMap<String, Vec<Block>>,
}

impl Notes {
    fn get(&self, reference: &NoteReference) -> Option<&Vec<Block>> {
        match reference.kind {
            'E' => &self.endnotes,
            'C' => &self.comments,
            _ => &self.footnotes,
        }
        .get(&reference.id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct NoteReference {
    kind: char,
    id: String,
}

impl NoteReference {
    fn name(&self) -> &'static str {
        match self.kind {
            'E' => "endnote",
            'C' => "comment",
            _ => "footnote",
        }
    }
}

/// The kind of place text is laid out in, for the ids and names of its nodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Body,
    Story {
        footer: bool,
    },
    Cell {
        story: Option<bool>,
    },
    /// A text box, in the body or in a header or footer.
    TextBox {
        story: Option<bool>,
    },
    Note(NoteReference),
}

impl Kind {
    pub(super) fn story(&self) -> Option<&'static str> {
        match self {
            Self::Story { footer }
            | Self::Cell {
                story: Some(footer),
            }
            | Self::TextBox {
                story: Some(footer),
            } => Some(if *footer { "footer" } else { "header" }),
            _ => None,
        }
    }

    /// The kind of a text box that hangs here.
    fn text_box(&self) -> Self {
        Self::TextBox {
            story: self.story().map(|story| story == "footer"),
        }
    }

    fn id(&self, page: usize) -> String {
        match self {
            Self::Body => "docx-text".into(),
            Self::Story { footer: true } => format!("docx-footer-{page}"),
            Self::Story { footer: false } => format!("docx-header-{page}"),
            Self::Cell { story: None } => "docx-table-text".into(),
            Self::Cell { story: Some(_) } => "docx-story-table-text".into(),
            Self::TextBox { .. } => "docx-text-box-text".into(),
            Self::Note(note) => format!("docx-note-{}", note.id),
        }
    }

    fn meta(&self) -> SourceMeta {
        let (kind, role) = match self {
            Self::Body => ("text", "paragraph"),
            Self::Story { footer: true } => ("footer", "repeating-story"),
            Self::Story { footer: false } => ("header", "repeating-story"),
            Self::Cell { story: None } => ("table-text", "cell"),
            Self::Cell { story: Some(true) } => ("footer-table-text", "repeating-story-cell"),
            Self::Cell { story: Some(false) } => ("header-table-text", "repeating-story-cell"),
            Self::TextBox { .. } => ("text-box-text", "text-box"),
            Self::Note(note) => (note.name(), "note"),
        };
        SourceMeta {
            kind: kind.into(),
            semantic_role: role.into(),
            ..SourceMeta::default()
        }
    }

    /// The id and the kind of a picture's node.
    fn picture(&self, page: usize, counter: usize, floating: bool) -> (String, String) {
        match self {
            Self::TextBox { .. } => (
                format!("docx-text-box-image-{counter}"),
                "text-box-image".into(),
            ),
            _ => match self.story() {
                Some(story) => (
                    format!("docx-{story}-image-{page}-{counter}"),
                    format!("{story}-image"),
                ),
                None => (
                    format!("docx-image-{counter}"),
                    if floating { "floating-image" } else { "image" }.into(),
                ),
            },
        }
    }
}

/// Where text goes: a column of the page, or a box that grows with it.
#[derive(Clone, Debug)]
pub(super) struct Region {
    pub(super) left: f64,
    pub(super) width: f64,
    pub(super) kind: Kind,
    /// Text that does not fit goes on in the next column or page.
    pub(super) breaks: bool,
    /// Where, in the text of a table cell, pages end: a row of a table in it
    /// splits there.
    pub(super) cuts: Vec<f64>,
    /// The lines run down the page, with the characters on their middle.
    pub(super) downward: bool,
    /// How far text may stand out of the end of a line before it wraps.
    pub(super) slack: f64,
}

/// The room a floating object takes from the text around it.
#[derive(Clone, Debug, PartialEq)]
struct Exclusion {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
    wrap: Wrap,
    /// How much of its width at the left and the right only keeps the text
    /// away.
    away: (f64, f64),
    /// A floating table takes it.
    table: bool,
    /// A text frame takes it. A line above it needs room for all of its line
    /// spacing, and above anything else only for the text.
    frame: bool,
    /// The corners of the outline that the text follows, if it does.
    outline: Vec<(f64, f64)>,
    /// What takes it stands further on in the text.
    ahead: bool,
}

impl Exclusion {
    /// How far it reaches to the left and the right between `top` and
    /// `bottom`.
    fn reach(&self, top: f64, bottom: f64) -> Option<(f64, f64)> {
        if self.outline.is_empty() {
            return Some((self.left, self.right));
        }
        let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
        let ends = self.outline.iter().cycle().skip(1);
        for (&(x0, y0), &(x1, y1)) in self.outline.iter().zip(ends) {
            if y0.max(y1) < top || y0.min(y1) > bottom {
                continue;
            }
            let at = |y: f64| {
                if (y1 - y0).abs() < 1e-9 {
                    x0
                } else {
                    x0 + (x1 - x0) * ((y - y0) / (y1 - y0)).clamp(0.0, 1.0)
                }
            };
            for x in [at(top), at(bottom)] {
                left = left.min(x);
                right = right.max(x);
            }
            if (y1 - y0).abs() < 1e-9 {
                left = left.min(x1);
                right = right.max(x1);
            }
        }
        (left < right).then_some((left - self.away.0, right + self.away.1))
    }
}

/// What was laid out apart from the page, from (0, 0) on.
#[derive(Clone, Debug, Default)]
pub(super) struct Buffer {
    nodes: Vec<Node>,
    pub(super) clips: Vec<ClipPath>,
    masks: Vec<MaskDefinition>,
    patterns: Vec<TilingPatternDefinition>,
    /// The lines and other pieces between which it may be split.
    marks: Vec<Mark>,
    notes: Vec<NoteReference>,
    pub(super) height: f64,
    /// Where the lowest drawing that hangs on the text ends, whether or not
    /// the text keeps clear of it.
    pub(super) reach: f64,
    /// Whether it goes on over the page.
    pub(super) broken: bool,
    /// Whether it is what went over the page.
    pub(super) goes_on: bool,
    /// How far below the top of all the text this part of it started.
    pub(super) offset: f64,
}

#[derive(Clone, Copy, Debug)]
struct Mark {
    top: f64,
    bottom: f64,
    /// The space after the paragraph that it ends, and before the one that it
    /// starts.
    after: f64,
    before: f64,
    /// How much of the piece, a row of a table, a page has to have room for.
    least: Option<f64>,
    /// Where the piece's nodes, clips and notes end.
    nodes: usize,
    clips: usize,
    notes: usize,
    /// The next piece stays with it.
    keeps: bool,
}

impl Buffer {
    pub(super) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Whether it has no paragraphs, not even empty ones.
    pub(super) fn has_no_pieces(&self) -> bool {
        self.marks.is_empty()
    }

    /// How tall the first piece is.
    pub(super) fn first_height(&self) -> f64 {
        self.marks
            .iter()
            .find(|mark| !mark.keeps)
            .map_or(self.height, |mark| {
                mark.least.map_or(mark.bottom, |least| mark.top + least)
            })
    }

    /// How much room the first piece takes, where the space after it may stand
    /// in `margin`.
    pub(super) fn first_room(&self, margin: f64) -> f64 {
        let after = self
            .marks
            .iter()
            .find(|mark| !mark.keeps)
            .filter(|mark| mark.least.is_none())
            .map_or(0.0, |mark| (mark.after - margin).max(0.0));
        self.first_height() + after
    }

    /// Splits off the pieces that end within `height`. `None` for either part
    /// that would be empty.
    pub(super) fn split(self, height: f64) -> (Option<Self>, Option<Self>) {
        self.split_above(height, f64::INFINITY)
    }

    /// Splits off the pieces that end within `height`, as [`Self::split`]
    /// does. The space after a paragraph has to end within it too, but may
    /// stand in the room of `margin` below.
    pub(super) fn split_above(self, height: f64, margin: f64) -> (Option<Self>, Option<Self>) {
        let count = self
            .marks
            .iter()
            .take_while(|mark| mark.bottom + (mark.after - margin).max(0.0) <= height + 0.05)
            .count();
        let held = |count: usize| count < self.marks.len() && self.marks[count - 1].keeps;
        let count = (1..=count).rev().find(|count| !held(*count)).unwrap_or(0);
        if count == self.marks.len() {
            return (Some(self), None);
        }
        if count == 0 {
            return (None, Some(self));
        }
        let cut = self.marks[count - 1];
        let start = self.marks[count].top - self.marks[count].before;
        let mut first = self;
        let mut rest = Self {
            nodes: first.nodes.split_off(cut.nodes.min(first.nodes.len())),
            clips: first.clips.split_off(cut.clips.min(first.clips.len())),
            masks: Vec::new(),
            patterns: Vec::new(),
            marks: first.marks.split_off(count),
            notes: first.notes.split_off(cut.notes.min(first.notes.len())),
            height: first.height - start,
            reach: 0.0,
            broken: false,
            goes_on: true,
            offset: first.offset + start,
        };
        first.broken = true;
        first.height = cut.bottom;
        for mark in &mut rest.marks {
            mark.top -= start;
            mark.bottom -= start;
            mark.nodes -= cut.nodes;
            mark.clips -= cut.clips;
            mark.notes -= cut.notes;
        }
        // A table in the cell has one clip for all its rows.
        for clip in &first.clips {
            let cuts = |node: &Node| node_clip(node) == Some(clip.id.as_str());
            if clip.id.starts_with(TABLE_CLIP) && rest.nodes.iter().any(cuts) {
                rest.clips.insert(0, clip.clone());
                for mark in &mut rest.marks {
                    mark.clips += 1;
                }
            }
        }
        rest.shift(0.0, -start);
        (Some(first), Some(rest))
    }

    /// Puts another one below.
    fn append(&mut self, mut other: Self) {
        other.shift(0.0, self.height);
        for mark in &mut other.marks {
            mark.top += self.height;
            mark.bottom += self.height;
            mark.nodes += self.nodes.len();
            mark.clips += self.clips.len();
            mark.notes += self.notes.len();
        }
        self.nodes.append(&mut other.nodes);
        self.clips.append(&mut other.clips);
        self.masks.append(&mut other.masks);
        self.patterns.append(&mut other.patterns);
        self.marks.append(&mut other.marks);
        self.notes.append(&mut other.notes);
        self.height += other.height;
    }

    /// Takes out the pieces that start below `limit`, and says how far the
    /// last of the others goes past it.
    fn keep_above(&mut self, limit: f64) -> (f64, Vec<Node>) {
        let count = self.marks.partition_point(|mark| mark.top < limit - 0.5);
        let Some(last) = count.checked_sub(1).map(|last| self.marks[last]) else {
            return (0.0, Vec::new());
        };
        let mut below = Vec::new();
        if count < self.marks.len() {
            self.marks.truncate(count);
            below = self.nodes.split_off(last.nodes.min(self.nodes.len()));
        }
        (last.bottom - limit, below)
    }

    pub(super) fn shift(&mut self, x: f64, y: f64) {
        for node in &mut self.nodes {
            shift_node(node, x, y);
        }
        for clip in &mut self.clips {
            clip.transform = compose([1.0, 0.0, 0.0, 1.0, x, y], clip.transform);
        }
        shift_masks(&mut self.masks, x, y);
    }
}

/// One line of a paragraph with its height, and how far below its top the
/// baseline sits.
struct Planned {
    line: Line,
    /// The left edge and the width of the room it was broken for.
    span: (f64, f64),
    top: f64,
    height: f64,
    /// The height without what a multiple of the line spacing adds, which
    /// may stand past the foot of a page.
    least: f64,
    ascent: f64,
    /// Where the next line starts in the text.
    next: usize,
}

pub(super) struct Layout<'a> {
    /// The page the body is laid out in: the section's page, or that page
    /// turned on its side for a vertical section.
    pub(super) setup: PageSetup,
    /// The section's page as it is printed.
    pub(super) physical: PageSetup,
    /// Nodes of the page already in place on the printed page, which a
    /// vertical section does not turn: headers, footers, pictures and text
    /// boxes.
    upright: Vec<Range<usize>>,
    numbering: &'a Numbering,
    notes: &'a Notes,
    pub(super) settings: &'a Settings,
    stories: &'a HashMap<String, Vec<Block>>,
    story_references: StoryReferences,
    section_first_page: usize,
    sink: &'a mut dyn PageConsumer,
    max_pages: usize,
    page: Page,
    pub(super) y: f64,
    pub(super) region: Region,
    /// The body's columns: their left edges and widths, the one being
    /// filled, and where they start and end on this page.
    columns: Vec<(f64, f64)>,
    column: usize,
    pub(super) column_top: f64,
    column_bottom: f64,
    /// How many pages on the columns of this section come out even, and how
    /// tall they are there.
    balanced: Option<(usize, f64)>,
    /// How far down the columns so far reach.
    deepest: f64,
    /// The text area of this page, between the header and the footer.
    body: (f64, f64),
    /// How far the text of the cell around stands from its left edge.
    pub(super) cell_margin: f64,
    /// See [`Buffer::reach`].
    reach: f64,
    exclusions: Vec<Exclusion>,
    /// Text goes on at the top of a page it was not told to start on.
    continued: bool,
    /// The nodes of floating drawings, which stand in front of all the text
    /// or behind it, and in which order.
    layers: HashMap<String, (bool, i64)>,
    /// How many nodes the header and the footer have. All of the body stands
    /// in front of them.
    story_nodes: usize,
    /// The line that is being set is as tall as it says, whatever is in it.
    exact_line: bool,
    background: Option<&'a Background>,
    /// Objects of this page that are placed on it, not by the text.
    on_page: HashSet<String>,
    /// How many clips, masks and patterns they have.
    story_parts: [usize; 3],
    /// Something of the body is on the page.
    used: bool,
    /// What `STYLEREF` fields in headers and footers show.
    style_texts: StyleTexts,
    warnings: Vec<String>,
    /// What `NUMPAGES` and `SECTIONPAGES` show, and the count for the next time.
    totals: PageCounts,
    counts: PageCounts,
    /// The sections that the page has something of.
    page_sections: Vec<usize>,
    node_counter: usize,
    numbering_counters: NumberingCounters,
    /// The notes at the foot of this page.
    page_notes: Vec<FootNote>,
    /// What is left of the notes that go on at the foot of the next page.
    note_rest: Vec<FootNote>,
    /// How far down the lines reach that stay with the paragraph before them.
    kept_until: f64,
    /// How many of the last lines of this paragraph go to the next page with
    /// what follows.
    held_lines: usize,
    /// In a vertical section, how many characters the number of the paragraph
    /// has, and how wide its first line is.
    in_line: (usize, f64),
    /// Laid out for a line that did not fit any more.
    note_buffers: HashMap<NoteReference, Buffer>,
    note_numbers: NoteCounts,
    endnotes: Vec<NoteReference>,
    /// The number of the note being laid out.
    current_note: String,
    page_offset: isize,
    /// The number that the pages are to be counted from, for a section that
    /// starts on this page, and how much stands above it.
    counts_from: Option<(usize, usize)>,
    /// Whether the first sheet of the document is an even one, because its
    /// pages are numbered from an even number.
    starts_even: bool,
    /// The colour of text that names none, in a shape that gives one.
    text_color: Option<String>,
    /// What is behind the text: a cell's shading.
    pub(super) ground: Option<String>,
    marks: Option<Vec<Mark>>,
    pending_notes: Vec<NoteReference>,
    depth: usize,
    pages_emitted: usize,
    /// The section is one empty paragraph, and the next goes on below it.
    goes_on: bool,
    /// The section after this one starts on the page this one ends on.
    joined: bool,
    /// What a line's number looks like, and the number of the line before.
    line_number: Run,
    line_count: usize,
    /// The room that objects of a header or footer take from its text above
    /// the paragraph that they hang on.
    story_ahead: Vec<Exclusion>,
    /// The table row drawn last, and where it ended.
    pub(super) drawn_row: Option<(usize, f64)>,
}

/// What laying text out counts, to do it once more.
#[derive(Clone)]
pub(super) struct Counters {
    numbering: NumberingCounters,
    notes: NoteCounts,
    endnotes: Vec<NoteReference>,
}

/// Text boxes in tables in text boxes, and so on.
const MAX_REGION_DEPTH: usize = 24;
/// The longest path that the waves of a border are written to, in bytes.
const MOST_WAVES: usize = 200_000;
/// How many paragraphs that are kept with the next are looked at.
const LONGEST_KEPT: usize = 40;

/// How many pages the document has, and how many each of its sections.
#[derive(Clone, Debug, Default)]
struct PageCounts {
    all: usize,
    sections: Vec<usize>,
    /// The room that objects at fixed places of a page take from text before
    /// the paragraph that they hang on.
    ahead: Vec<(usize, Exclusion)>,
    /// The objects that do so, by where they are in memory.
    ahead_of: Vec<usize>,
    /// Those that would push the paragraph that they hang on off their page:
    /// both stand on the next one.
    pushed: HashSet<usize>,
    /// The page that each object at a fixed place is on, in their order.
    stands: Vec<(usize, usize)>,
    /// How much room the notes of a page need that stand in columns.
    feet: BTreeMap<usize, f64>,
    /// The pages where that was not known yet.
    crowded: Vec<(usize, f64)>,
    /// The notes at the foot of pages that start to count anew, and the number
    /// of each.
    numbers: HashMap<NoteReference, usize>,
}

/// Takes the pages of a document that is laid out to count them.
struct NoPages;

impl PageConsumer for NoPages {
    fn consume(&mut self, _: Page) -> Result<()> {
        Ok(())
    }
}

pub(super) fn render_document(
    document: &DocumentModel,
    numbering: &Numbering,
    notes: &Notes,
    settings: &Settings,
    sink: &mut dyn PageConsumer,
    max_pages: usize,
) -> Result<Vec<String>> {
    let render = |known: PageCounts, sink: &mut dyn PageConsumer| {
        lay_out(document, numbering, notes, settings, sink, max_pages, known)
    };
    let mut known = PageCounts::default();
    // Text goes round an object that hangs on a later paragraph too, where
    // that stands at a fixed place of the page. Once the text has made room,
    // the paragraph can stand on another page, and so on.
    let tries = if document.blocks.iter().any(Block::holds_fixed) || document.tables_hang() {
        6
    } else {
        usize::from(document.counts_pages)
    };
    let mut left = tries;
    let notes_in_columns = settings.compatibility_mode >= 15
        && !notes.footnotes.is_empty()
        && document.section_ranges.iter().any(|section| {
            section
                .setup
                .columns
                .places(section.setup.text_width())
                .len()
                > 1
        });
    let most = if notes_in_columns { MOST_TRIES } else { 0 };
    let notes_by_page = !notes.footnotes.is_empty() && count_by_page(document, settings);
    if notes_by_page {
        left = left.max(6);
    }
    let tries = if notes_by_page { tries.max(3) } else { tries };
    for _ in 0..most.max(3 * tries) {
        // What cannot be laid out fails once more below, with its pages.
        let Ok((_, mut found)) = render(known.clone(), &mut NoPages) else {
            break;
        };
        let page_of = |counts: &PageCounts, object: usize| {
            let at = counts.ahead_of.iter().position(|other| *other == object)?;
            Some(counts.ahead.get(at)?.0)
        };
        let stands = |object: usize| {
            let (_, page) = found.stands.iter().find(|(other, _)| *other == object)?;
            Some(*page)
        };
        // The objects come onto a page one after the other, and the last one
        // is what pushed the text on.
        let crowded = known.ahead_of.iter().find_map(|object| {
            let before = page_of(&known, *object)?;
            (!known.pushed.contains(object) && stands(*object)? > before).then_some(before)
        });
        let pushed = crowded.and_then(|page| {
            known.ahead_of.iter().copied().rfind(|object| {
                page_of(&known, *object) == Some(page) && !known.pushed.contains(object)
            })
        });
        found.feet = std::mem::take(&mut known.feet);
        learn(&mut found.feet, &found.crowded);
        let settled = found.ahead == known.ahead
            && found.crowded.is_empty()
            && found.numbers == known.numbers;
        found.pushed.clone_from(&known.pushed);
        known = found;
        if let Some(pushed) = pushed {
            // What comes after it has to find its page again.
            let order = |object: usize| known.stands.iter().position(|(other, _)| *other == object);
            let at = order(pushed);
            let later = known
                .pushed
                .iter()
                .copied()
                .filter(|object| order(*object) > at)
                .collect::<Vec<_>>();
            for object in later {
                known.pushed.remove(&object);
            }
            known.pushed.insert(pushed);
            let keeps = known
                .ahead_of
                .iter()
                .map(|object| *object != pushed)
                .collect::<Vec<_>>();
            let mut keep = keeps.iter().copied();
            known.ahead.retain(|_| keep.next().unwrap_or(true));
            known.ahead_of.retain(|object| *object != pushed);
            continue;
        }
        if settled {
            break;
        }
        if !known.crowded.is_empty() {
            continue;
        }
        left = left.saturating_sub(1);
        if left == 0 {
            known.ahead.clear();
            known.ahead_of.clear();
            break;
        }
    }
    render(known, sink).map(|(warnings, _)| warnings)
}

fn lay_out(
    document: &DocumentModel,
    numbering: &Numbering,
    notes: &Notes,
    settings: &Settings,
    sink: &mut dyn PageConsumer,
    max_pages: usize,
    totals: PageCounts,
) -> Result<(Vec<String>, PageCounts)> {
    let Some(first) = document.section_ranges.first() else {
        return Ok((document.warnings.clone(), PageCounts::default()));
    };
    let setup = first.setup.flow();
    let mut layout = Layout {
        physical: first.setup.clone(),
        upright: Vec::new(),
        numbering,
        notes,
        settings,
        stories: &document.stories,
        story_references: first.stories.clone(),
        section_first_page: 1,
        sink,
        max_pages,
        page: Page::new(1, first.setup.width, first.setup.height, "docx"),
        y: 0.0,
        region: Region {
            left: setup.margin_left,
            width: setup.text_width(),
            kind: Kind::Body,
            breaks: true,
            cuts: Vec::new(),
            downward: first.setup.vertical(),
            slack: 0.0,
        },
        columns: Vec::new(),
        column: 0,
        column_top: 0.0,
        column_bottom: 0.0,
        balanced: None,
        deepest: 0.0,
        body: (0.0, 0.0),
        cell_margin: 0.0,
        reach: 0.0,
        exclusions: Vec::new(),
        continued: false,
        layers: HashMap::new(),
        story_nodes: 0,
        on_page: HashSet::new(),
        exact_line: false,
        background: document.background.as_ref(),
        story_parts: [0; 3],
        used: false,
        style_texts: StyleTexts::new(document.referenced_styles.clone()),
        warnings: document.warnings.clone(),
        totals,
        counts: PageCounts::default(),
        page_sections: vec![0],
        node_counter: 0,
        numbering_counters: NumberingCounters::default(),
        page_notes: Vec::new(),
        note_rest: Vec::new(),
        kept_until: 0.0,
        held_lines: 0,
        in_line: (0, 0.0),
        note_buffers: HashMap::new(),
        note_numbers: HashMap::new(),
        endnotes: Vec::new(),
        current_note: String::new(),
        starts_even: first
            .setup
            .number_start
            .is_some_and(|start| start.is_multiple_of(2)),
        counts_from: None,
        page_offset: first.setup.number_start.map_or(0, |start| {
            isize::try_from(start).unwrap_or(0).saturating_sub(1)
        }),
        text_color: None,
        ground: None,
        marks: None,
        pending_notes: Vec::new(),
        depth: 0,
        pages_emitted: 0,
        goes_on: false,
        joined: false,
        line_number: document.line_number.clone(),
        line_count: first.setup.line_numbers.map_or(0, |numbers| numbers.start),
        story_ahead: Vec::new(),
        drawn_row: None,
        setup,
    };
    layout.page.description = "DOCX page approximated with deterministic Rust layout".into();
    layout.start_page()?;
    let mut block_start = 0usize;
    for (index, section) in document.section_ranges.iter().enumerate() {
        if index > 0 {
            layout.switch_section(index, &section.setup, &section.stories)?;
        }
        let block_end = section
            .end_block
            .min(document.blocks.len())
            .max(block_start);
        let blocks = &document.blocks[block_start..block_end];
        let continues = document
            .section_ranges
            .get(index + 1)
            .is_some_and(|next| next.setup.continuous && next.setup.same_paper(&section.setup));
        layout.joined = continues;
        layout.goes_on = continues
            && match blocks {
                [_] => true,
                // Since Word 2013, a paragraph always stands under a table.
                [.., Block::Table(table), _] => {
                    table.anchor.is_none() && settings.compatibility_mode >= 15
                }
                _ => false,
            };
        if continues && layout.columns.len() > 1 {
            layout.balance_columns(blocks)?;
        }
        layout.blocks(blocks)?;
        block_start = block_end;
    }
    layout.add_endnotes()?;
    layout.finish_document()?;
    Ok((deduplicate(layout.warnings), layout.counts))
}

/// The first piece that does not go into this many columns of this height.
/// The first column starts at `start`. Pieces that stay together do not go
/// into columns that are not as high as they are, unless it is `loose`.
fn past_columns(
    marks: &[Mark],
    columns: usize,
    height: f64,
    (start, loose): (f64, bool),
) -> Option<usize> {
    let (mut column, mut first, mut start) = (0, 0, start);
    let mut at = 0;
    while let Some(mark) = marks.get(at) {
        if mark.bottom - start > height + 0.01 {
            // The pieces that stay together go on together, unless they fill
            // a column.
            let held = (first + 1..=at).rev().find(|at| !marks[at - 1].keeps);
            if held.is_none() && at > first && !loose {
                return Some(at);
            }
            first = held.unwrap_or(at);
            start = marks[first].top;
            column += 1;
            if column == columns {
                return Some(first);
            }
            // One that is taller than a column stands in one all the same.
            at = first.max(at);
            if marks[at].bottom - start > height + 0.01 && at == first {
                at += 1;
            }
            continue;
        }
        at += 1;
    }
    None
}

impl Layout<'_> {
    pub(super) fn warn_once(&mut self, warning: String) {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    pub(super) fn next_id(&mut self) -> usize {
        self.node_counter += 1;
        self.node_counter
    }

    pub(super) fn push(&mut self, node: Node) {
        self.page.nodes.push(node);
    }

    /// Ends a piece of what is being laid out, from `top` to where it is now.
    pub(super) fn mark(&mut self, top: f64) {
        let mark = Mark {
            top,
            bottom: self.y,
            after: 0.0,
            before: 0.0,
            least: None,
            nodes: self.page.nodes.len(),
            clips: self.page.clips.len(),
            notes: self.pending_notes.len(),
            keeps: false,
        };
        if let Some(marks) = &mut self.marks {
            marks.push(mark);
        }
    }

    /// Tells how much of the last piece a page has to have room for.
    pub(super) fn needs(&mut self, least: Option<f64>) {
        if let Some(mark) = self.marks.as_mut().and_then(|marks| marks.last_mut()) {
            mark.least = least.map(|least| least.min(mark.bottom - mark.top));
        }
    }

    /// Keeps the lines of a paragraph that is laid out apart together, from
    /// the mark `from` on. Word 2010 and earlier split those in a cell anywhere
    /// when a page ends in its row.
    fn hold_lines(&mut self, from: usize, style: &ParagraphStyle) {
        let in_cell = matches!(self.region.kind, Kind::Cell { .. });
        if self.settings.compatibility_mode < 15 && in_cell {
            return;
        }
        let Some(marks) = self.marks.as_mut().map(|marks| &mut marks[from..]) else {
            return;
        };
        let last = marks.len().saturating_sub(1);
        let height = match (marks.first(), marks.last()) {
            (Some(first), Some(last)) => last.bottom - first.top,
            _ => 0.0,
        };
        let whole = style.keep_lines == Some(true) && height < (self.body.1 - self.body.0) / 2.0;
        if !whole && style.widow_control == Some(false) {
            return;
        }
        for (index, mark) in marks.iter_mut().enumerate().take(last) {
            mark.keeps = whole || index == 0 || index + 1 == last;
        }
    }

    /// Lays something out in a region of its own, from the top at 0 on, and
    /// takes it off the page.
    pub(super) fn capture(
        &mut self,
        region: Region,
        lay_out: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<Buffer> {
        if self.depth >= MAX_REGION_DEPTH {
            self.warn_once("DOCX boxes are nested too deeply; the inner ones are left out".into());
            return Ok(Buffer::default());
        }
        self.depth += 1;
        let region = std::mem::replace(&mut self.region, region);
        let nodes = std::mem::take(&mut self.page.nodes);
        let clips = std::mem::take(&mut self.page.clips);
        let masks = std::mem::take(&mut self.page.masks);
        let patterns = std::mem::take(&mut self.page.patterns);
        let marks = self.marks.replace(Vec::new());
        let notes = std::mem::take(&mut self.pending_notes);
        let exclusions = std::mem::take(&mut self.exclusions);
        let upright = std::mem::take(&mut self.upright);
        let y = std::mem::replace(&mut self.y, 0.0);
        let continued = std::mem::replace(&mut self.continued, false);
        let used = self.used;
        let reach = std::mem::take(&mut self.reach);
        let result = lay_out(self);
        let floor = self
            .exclusions
            .iter()
            .map(|exclusion| exclusion.bottom)
            .fold(0.0, f64::max);
        let mut buffer = Buffer {
            nodes: std::mem::replace(&mut self.page.nodes, nodes),
            clips: std::mem::replace(&mut self.page.clips, clips),
            masks: std::mem::replace(&mut self.page.masks, masks),
            patterns: std::mem::replace(&mut self.page.patterns, patterns),
            marks: std::mem::replace(&mut self.marks, marks).unwrap_or_default(),
            notes: std::mem::replace(&mut self.pending_notes, notes),
            height: self.y.max(floor),
            reach: std::mem::replace(&mut self.reach, reach),
            broken: false,
            goes_on: false,
            offset: 0.0,
        };
        self.region = region;
        self.exclusions = exclusions;
        self.upright = upright;
        self.y = y;
        self.continued = continued;
        self.used = used;
        self.depth -= 1;
        result?;
        // Nodes after the last piece, such as a paragraph's rules, go with it.
        if let Some(last) = buffer.marks.last_mut() {
            last.nodes = buffer.nodes.len();
            last.clips = buffer.clips.len();
            last.notes = buffer.notes.len();
        }
        Ok(buffer)
    }

    /// Puts what [`Self::capture`] took off the page back on it.
    pub(super) fn place(&mut self, mut buffer: Buffer, x: f64, y: f64) {
        buffer.shift(x, y);
        self.page.nodes.append(&mut buffer.nodes);
        self.page.clips.append(&mut buffer.clips);
        self.page.masks.append(&mut buffer.masks);
        self.page.patterns.append(&mut buffer.patterns);
        self.take_notes(buffer.notes);
    }

    /// As [`Self::place`], at a place of the sheet that a vertical section
    /// does not turn.
    pub(super) fn place_upright(&mut self, buffer: Buffer, x: f64, y: f64) {
        let start = self.page.nodes.len();
        self.place(buffer, x, y);
        self.keep_upright(start);
    }

    /// As [`Self::place`], turned by `matrix`, with East Asian characters
    /// stood upright again where `upright` asks for it.
    pub(super) fn place_turned(&mut self, mut buffer: Buffer, matrix: Matrix, upright: bool) {
        for node in std::mem::take(&mut buffer.nodes) {
            self.page.nodes.extend(turn_node(node, matrix, upright));
        }
        for clip in &mut buffer.clips {
            clip.transform = compose(matrix, clip.transform);
        }
        for node in buffer.masks.iter_mut().flat_map(|mask| &mut mask.nodes) {
            if let Node::Path { transform, .. } = node {
                *transform = compose(matrix, *transform);
            }
        }
        self.page.clips.append(&mut buffer.clips);
        self.page.masks.append(&mut buffer.masks);
        self.page.patterns.append(&mut buffer.patterns);
        self.take_notes(buffer.notes);
    }

    /// As [`Self::place`], cut off outside of a box.
    pub(super) fn place_clipped(
        &mut self,
        buffer: Buffer,
        (x, y): (f64, f64),
        [left, top, width, height]: [f64; 4],
    ) {
        let start = self.page.nodes.len();
        self.place(buffer, x, y);
        let nodes = self.page.nodes.split_off(start);
        let id = format!("docx-cell-clip-{}", self.next_id());
        self.page.clips.push(ClipPath {
            id: id.clone(),
            d: rectangle(left, top, width, height),
            transform: IDENTITY,
            fill_rule: "nonzero".into(),
            parent_id: None,
            additional_paths: Vec::new(),
        });
        self.push(Node::Group {
            id: format!("{id}-group"),
            nodes,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: Some(id),
            meta: SourceMeta::default(),
        });
    }

    /// Takes the notes that a piece of text refers to onto the page, or
    /// passes them on to the text around the box it is in.
    fn take_notes(&mut self, notes: Vec<NoteReference>) {
        for note in notes {
            if self.marks.is_some() {
                self.pending_notes.push(note);
            } else if !self.page_notes.iter().any(|known| known.note == note)
                && let Ok(Some(buffer)) = self.note_buffer(&note)
            {
                self.note_buffers.remove(&note);
                self.number_on_page(&note);
                let columns = self.note_columns();
                // What was split already has room here.
                let room = if buffer.broken {
                    f64::INFINITY
                } else {
                    filled((self.body.1 - self.body.0) * 0.8, columns.len())
                };
                self.add_note(note, buffer, columns, (room, false));
            }
        }
    }

    /// Puts a note, or as much of it as `room` is there for, at the foot of
    /// the page, and the rest of it at the foot of the next.
    fn add_note(
        &mut self,
        note: NoteReference,
        buffer: Buffer,
        columns: NoteColumns,
        (room, goes_on): (f64, bool),
    ) {
        let part = |buffer: Buffer| FootNote {
            note: note.clone(),
            buffer,
            columns: columns.clone(),
            goes_on,
        };
        if buffer.height <= room + 0.05 {
            self.page_notes.push(part(buffer));
            return;
        }
        match self.split_note(buffer, room) {
            // What fits on no page is cut off by this one.
            (None, Some(rest)) if self.page_notes.is_empty() => self.page_notes.push(part(rest)),
            (first, rest) => {
                self.page_notes.extend(first.map(part));
                self.note_rest.extend(rest.map(part));
            }
        }
    }

    /// Goes on with the notes that the page before had no room for.
    fn go_on_with_notes(&mut self) {
        let height = self.body.1 - self.body.0 - self.separator_room(false).0;
        let mut taken = 0.0;
        for rest in std::mem::take(&mut self.note_rest) {
            let room = filled(height, rest.columns.len()) - taken;
            taken += rest.buffer.height;
            self.add_note(rest.note, rest.buffer, rest.columns, (room, true));
        }
    }

    // Pages, headers and footers.

    /// Puts the header and the footer on a new page and finds the room that
    /// they leave for the body.
    fn start_page(&mut self) -> Result<()> {
        self.mirror_margins();
        if let Some(numbers) = self.setup.line_numbers
            && numbers.restart == LineRestart::Page
        {
            self.line_count = numbers.start;
        }
        let flow = std::mem::replace(&mut self.setup, self.physical.clone());
        let start = self.page.nodes.len();
        let result = self.add_page_stories();
        self.setup = flow;
        self.keep_upright(start);
        self.story_nodes = self.page.nodes.len();
        self.story_parts = [
            self.page.clips.len(),
            self.page.masks.len(),
            self.page.patterns.len(),
        ];
        let (top, bottom) = result?;
        // In a vertical section the lines do not run towards them.
        self.body = if self.physical.vertical() {
            (
                self.setup.margin_top,
                self.setup.height - self.setup.margin_bottom,
            )
        } else {
            (top, bottom.max(top + 24.0))
        };
        self.columns = self.section_columns();
        self.column = 0;
        self.column_top = self.body.0;
        self.column_bottom = self.body.1;
        self.balanced = self.balanced.and_then(|(pages, height)| {
            if pages > 1 {
                return Some((pages - 1, height));
            }
            self.column_bottom = (self.column_top + height + 0.1).min(self.body.1);
            None
        });
        self.deepest = self.body.0;
        self.y = self.body.0;
        self.used = false;
        // The rest of a note is something on the page.
        self.go_on_with_notes();
        self.used = !self.page_notes.is_empty();
        self.enter_column();
        let number = self.page.number;
        self.exclusions.extend(
            self.totals
                .ahead
                .iter()
                .filter(|(page, _)| *page == number)
                .map(|(_, exclusion)| exclusion.clone()),
        );
        Ok(())
    }

    /// Whether this is the back of a sheet that is printed on both sides.
    /// Sheets count on through the document whatever numbers they show.
    fn on_even_sheet(&self) -> bool {
        self.page.number.is_multiple_of(2) != self.starts_even
    }

    /// `<w:mirrorMargins>`: the left margin is the inner one, which is on the
    /// right of an even page. Word has it the other way round for pages that
    /// are wider than high.
    fn mirror_margins(&mut self) {
        let wide = self.physical.width > self.physical.height;
        let mirrored = self.settings.mirror_margins && self.on_even_sheet() != wide;
        if self.physical.mirrored != mirrored {
            let setup = &mut self.physical;
            std::mem::swap(&mut setup.margin_left, &mut setup.margin_right);
            setup.mirrored = mirrored;
            self.setup = setup.flow();
        }
    }

    fn section_columns(&self) -> Vec<(f64, f64)> {
        let left = self.setup.margin_left;
        let width = self.setup.text_width();
        if self.physical.vertical() {
            return vec![(left, width)];
        }
        self.physical
            .columns
            .places(width)
            .into_iter()
            .map(|(offset, width)| (left + offset, width))
            .collect()
    }

    fn enter_column(&mut self) {
        let (left, width) = self
            .columns
            .get(self.column)
            .copied()
            .unwrap_or((self.setup.margin_left, self.setup.text_width()));
        self.region = Region {
            left,
            width,
            kind: Kind::Body,
            breaks: true,
            cuts: Vec::new(),
            downward: self.physical.vertical(),
            slack: 0.0,
        };
    }

    /// Goes on in the next column, or on the next page.
    pub(super) fn next_column(&mut self) -> Result<()> {
        if !self.region.breaks {
            return Ok(());
        }
        self.deepest = self.deepest.max(self.y);
        let kind = self.region.kind.clone();
        if self.column + 1 < self.columns.len() {
            self.column += 1;
            self.y = self.column_top;
            self.enter_column();
        } else {
            self.emit_page(true)?;
        }
        self.region.kind = kind;
        self.continued = true;
        Ok(())
    }

    fn next_page(&mut self) -> Result<()> {
        if self.region.breaks {
            self.deepest = self.deepest.max(self.y);
            self.emit_page(true)?;
        }
        Ok(())
    }

    /// Whether nothing stands above in this column.
    pub(super) fn at_top(&self) -> bool {
        self.y <= self.column_top + 0.01
    }

    /// Whether nothing stands above on this page either, so that what does
    /// not fit here fits nowhere. Below another section, a column starts
    /// further down than on the next page.
    pub(super) fn at_page_top(&self) -> bool {
        self.at_top() && self.column_top <= self.body.0 + 0.01
    }

    pub(super) fn bottom(&self) -> f64 {
        if !self.region.breaks {
            return f64::INFINITY;
        }
        let notes = self.foot(&[]);
        // What the columns were not made for stays on the page.
        let bottom = if self.column + 1 == self.columns.len() {
            self.body.1
        } else {
            self.column_bottom
        };
        bottom.min(self.body.1 - notes)
    }

    fn page_value(&self, ahead: usize) -> usize {
        isize::try_from(self.page.number + ahead)
            .unwrap_or(isize::MAX)
            .saturating_add(self.page_offset)
            .max(0)
            .unsigned_abs()
    }

    /// The number of the page, or of the one `ahead` pages after it.
    fn page_label(&self, ahead: usize) -> String {
        let number = self.page_value(ahead);
        match &self.physical.number_format {
            Some(format) => format_list_number(number, format),
            None => number.to_string(),
        }
    }

    fn count_page(&mut self) {
        self.counts.all += 1;
        for section in &self.page_sections {
            if self.counts.sections.len() <= *section {
                self.counts.sections.resize(section + 1, 0);
            }
            self.counts.sections[*section] += 1;
        }
        self.page_sections.drain(..self.page_sections.len() - 1);
    }

    /// The text with the numbers that its fields show.
    fn page_numbers(&self, text: &str, ahead: &mut usize) -> String {
        let mut output = String::with_capacity(text.len());
        let mut characters = text.chars();
        while let Some(character) = characters.next() {
            match character {
                PAGE_FIELD_MARKER => output.push_str(&self.page_label(*ahead)),
                COUNT_FIELD_START => {
                    let field = characters
                        .by_ref()
                        .take_while(|character| *character != COUNT_FIELD_END)
                        .collect::<String>();
                    output.push_str(&self.count_label(&field, *ahead));
                }
                _ => {
                    // Text after a page break is on the next page.
                    *ahead += usize::from(character == PAGE_BREAK && self.region.breaks);
                    output.push(character);
                }
            }
        }
        output
    }

    /// What a field between [`COUNT_FIELD_START`] and [`COUNT_FIELD_END`]
    /// shows.
    fn count_label(&self, field: &str, ahead: usize) -> String {
        let (kind, format) = field.split_at(field.len().min(1));
        // A header belongs to the section that its page starts with.
        let section = if self.region.kind.story().is_some() {
            self.page_sections.first()
        } else {
            self.page_sections.last()
        };
        let number = match (kind, section) {
            ("N", _) => self.totals.all,
            ("S", Some(section)) => self.totals.sections.get(*section).copied().unwrap_or(0),
            _ => self.page_value(ahead),
        };
        if format.is_empty() {
            number.max(1).to_string()
        } else {
            format_list_number(number.max(1), format)
        }
    }

    fn add_page_stories(&mut self) -> Result<(f64, f64)> {
        // What floats in the body of the page before does not stand here.
        self.exclusions.clear();
        let first_page = self.page.number == self.section_first_page;
        let even_page = self.on_even_sheet();
        let references = &self.story_references;
        let choose = |first: &Option<String>, even: &Option<String>, default: &Option<String>| {
            if first_page && references.title_page {
                first.clone()
            } else if even_page {
                even.clone().or_else(|| default.clone())
            } else {
                default.clone()
            }
        };
        let header = choose(
            &references.header_first,
            &references.header_even,
            &references.header_default,
        );
        let footer = choose(
            &references.footer_first,
            &references.footer_even,
            &references.footer_default,
        );
        let stories = self.stories;
        let story = |id: Option<String>| {
            id.and_then(|id| stories.get(&id))
                .map_or(&[][..], Vec::as_slice)
        };
        let (header, footer) = (story(header), story(footer));
        let setup = self.setup.clone();
        let region = |footer: bool| Region {
            left: setup.margin_left,
            width: setup.text_width(),
            kind: Kind::Story { footer },
            breaks: false,
            cuts: Vec::new(),
            downward: false,
            slack: 0.0,
        };
        let mut top = setup.margin_top;
        let mut bottom = setup.height - setup.margin_bottom;
        if !header.is_empty() {
            self.room_in_story(header, &region(false), setup.header)?;
            self.region = region(false);
            self.y = setup.header;
            self.blocks(header)?;
            self.exclusions.retain(|exclusion| !exclusion.ahead);
            if !setup.fixed_top {
                top = top.max(self.y.min(setup.height * 0.75));
            }
        }
        if !footer.is_empty() {
            let counters = self.save_counters();
            // What floats has a place of its own and takes no room.
            let mut height = 0.0;
            self.capture(region(true), |layout| {
                layout.blocks(footer)?;
                height = layout.y;
                Ok(())
            })?;
            self.restore_counters(counters);
            let foot = setup.height - setup.footer - height;
            self.room_in_story(footer, &region(true), foot)?;
            self.region = region(true);
            self.y = foot;
            if !setup.fixed_bottom {
                bottom = bottom.min(self.y.max(setup.height * 0.25));
            }
            self.blocks(footer)?;
            self.exclusions.retain(|exclusion| !exclusion.ahead);
        }
        self.pending_notes.clear();
        Ok((top, bottom))
    }

    /// Keeps the room free that objects of a header or footer take from its
    /// text above the paragraph that they hang on.
    fn room_in_story(&mut self, blocks: &[Block], region: &Region, top: f64) -> Result<()> {
        if !blocks.iter().skip(1).any(Block::holds_wrapped) {
            return Ok(());
        }
        let counters = self.save_counters();
        let mut known: Vec<Exclusion> = Vec::new();
        // Text that makes room can move the objects themselves.
        for _ in 0..3 {
            self.story_ahead.clear();
            self.capture(region.clone(), |layout| {
                layout.exclusions.clone_from(&known);
                layout.y = top;
                layout.blocks(blocks)
            })?;
            let found = std::mem::take(&mut self.story_ahead);
            if found == known {
                break;
            }
            known = found;
        }
        self.restore_counters(counters);
        self.exclusions.append(&mut known);
        Ok(())
    }

    /// Sets the header and the footer once more where they show text of the
    /// page, now that the page is full.
    fn refresh_stories(&mut self) -> Result<()> {
        if !self.style_texts.is_wanted() || self.physical.vertical() {
            return Ok(());
        }
        let nodes = self.page.nodes.split_off(self.story_nodes);
        let [clips, masks, patterns] = self.story_parts;
        let clips = self.page.clips.split_off(clips);
        let masks = self.page.masks.split_off(masks);
        let patterns = self.page.patterns.split_off(patterns);
        self.page.nodes.clear();
        self.page.clips.clear();
        self.page.masks.clear();
        self.page.patterns.clear();
        let counters = self.save_counters();
        let (region, y) = (self.region.clone(), self.y);
        let notes = std::mem::take(&mut self.pending_notes);
        self.style_texts.settled = true;
        let stories = self.add_page_stories();
        self.style_texts.settled = false;
        stories?;
        self.restore_counters(counters);
        self.pending_notes = notes;
        self.region = region;
        self.y = y;
        self.story_nodes = self.page.nodes.len();
        self.page.nodes.extend(nodes);
        self.page.clips.extend(clips);
        self.page.masks.extend(masks);
        self.page.patterns.extend(patterns);
        self.style_texts.end_page();
        Ok(())
    }

    /// Leaves the nodes from `start` on, placed on the printed page already,
    /// where they are when a vertical section turns the page.
    fn keep_upright(&mut self, start: usize) {
        if self.physical.flow != TextFlow::Horizontal && start < self.page.nodes.len() {
            self.upright.push(start..self.page.nodes.len());
        }
    }

    /// A vertical section's page is laid out turned on its side; this turns
    /// it back, standing its kana and kanji upright.
    fn turn_page(&mut self) {
        let flow = self.physical.flow;
        if flow == TextFlow::Horizontal {
            return;
        }
        let matrix = if flow == TextFlow::Downward {
            self.physical.turn_matrix()
        } else {
            IDENTITY
        };
        let nodes = std::mem::take(&mut self.page.nodes);
        let mut turned = Vec::with_capacity(nodes.len());
        for (index, node) in nodes.into_iter().enumerate() {
            if self.upright.iter().any(|range| range.contains(&index)) {
                turned.push(node);
            } else {
                turned.extend(turn_node(node, matrix, true));
            }
        }
        self.page.nodes = turned;
        self.upright.clear();
    }

    /// Takes the marks of horizontal-in-vertical runs out of the page,
    /// turning those not set in vertical text a quarter back, as Word does.
    fn settle_horizontal_in_vertical(&mut self) {
        if !self.page.nodes.iter().any(|node| {
            matches!(node, Node::Text { runs, .. } if runs.iter().any(|run| run.text.contains(HORIZONTAL_IN_VERTICAL_START)))
        }) {
            return;
        }
        let nodes = std::mem::take(&mut self.page.nodes);
        self.page.nodes = nodes
            .into_iter()
            .flat_map(settle_horizontal_in_vertical)
            .collect();
    }

    fn switch_section(
        &mut self,
        index: usize,
        setup: &PageSetup,
        story_references: &StoryReferences,
    ) -> Result<()> {
        self.balanced = None;
        if let Some(numbers) = setup.line_numbers
            && (numbers.restart == LineRestart::Section || self.setup.line_numbers.is_none())
        {
            self.line_count = numbers.start;
        }
        let goes_on =
            setup.continuous && setup.same_paper(&self.physical) && !setup.vertical() && self.used;
        self.column_separators();
        if goes_on {
            self.page_sections.push(index);
            self.y = self.deepest.max(self.y);
            self.physical = PageSetup {
                // What is on the page already keeps its place.
                margin_top: self.physical.margin_top,
                ..setup.clone()
            };
            self.setup = self.physical.flow();
            self.mirror_margins();
            self.story_references.clone_from(story_references);
            self.columns = self.section_columns();
            if let Some(start) = setup.number_start {
                self.counts_from = Some((start, self.page.nodes.len()));
            }
            self.column = 0;
            self.column_top = self.y;
            self.column_bottom = self.body.1;
            self.deepest = self.y;
            self.enter_column();
            self.physical.margin_top = setup.margin_top;
            self.setup = self.physical.flow();
            return Ok(());
        }
        // A page that nothing stands on yet is the first of the new section.
        let takes_over = setup.continuous && setup.same_paper(&self.physical) && !self.used;
        if !takes_over {
            self.finish_notes()?;
            self.flush_page()?;
        }
        // Where odd and even pages have headers or margins of their own, two odd pages
        // do not follow one another: Word leaves the back of the sheet
        // between them blank.
        let last = isize::try_from(self.page.number).unwrap_or(0) - 1 + self.page_offset;
        // A section that starts on an odd page has an odd number there, the next
        // one where the number that it names is even, and so for even pages.
        let number_start = setup.number_start.map(|start| match setup.starts_odd {
            Some(odd) if odd == start.is_multiple_of(2) => start.saturating_add(1),
            _ => start,
        });
        let odd = match number_start {
            Some(start) => self
                .settings
                .two_sided()
                .then_some(!start.is_multiple_of(2)),
            None => setup.starts_odd,
        };
        if self.pages_emitted > 0 && odd == Some(last.rem_euclid(2) == 1) {
            self.blank_page()?;
        }
        self.page_sections = vec![index];
        let page_number = self.page.number;
        self.setup = setup.flow();
        self.physical = setup.clone();
        self.upright.clear();
        self.story_references.clone_from(story_references);
        self.section_first_page = page_number;
        if let Some(start) = number_start {
            self.page_offset = isize::try_from(start)
                .unwrap_or(0)
                .saturating_sub(isize::try_from(page_number).unwrap_or(0));
        }
        self.page = Page::new(
            page_number,
            self.physical.width,
            self.physical.height,
            "docx",
        );
        self.page.description =
            "DOCX section page approximated with deterministic Rust layout".into();
        self.continued = false;
        self.start_page()
    }

    /// A note can go on past the page that the text of its section ends on.
    fn finish_notes(&mut self) -> Result<()> {
        while !self.note_rest.is_empty() {
            self.next_page()?;
            self.used = true;
        }
        Ok(())
    }

    /// Writes the page unless nothing is on it. One with a header alone counts
    /// where it is all there is of its section.
    fn flush_page(&mut self) -> Result<()> {
        let blank = !self.used && self.section_first_page != self.page.number;
        if blank || (self.page.nodes.is_empty() && self.page_notes.is_empty()) {
            return Ok(());
        }
        self.emit_page(false)
    }

    /// Word shows a document whose body is empty as one blank page. Dropping
    /// that page like any other empty trailing page left nothing to write, so
    /// a blank document failed with "input contains no renderable pages".
    fn finish_document(&mut self) -> Result<()> {
        self.finish_notes()?;
        self.column_separators();
        if self.pages_emitted == 0 {
            return self.emit_page(false);
        }
        if self.used {
            return self.emit_page(false);
        }
        Ok(())
    }

    fn emit_page(&mut self, create_next: bool) -> Result<()> {
        self.within_limit()?;
        self.count_page();
        self.refresh_stories()?;
        self.column_separators();
        self.align_page();
        self.tell_crowded_foot();
        self.add_page_notes();
        self.turn_page();
        if !self.layers.is_empty() {
            let level = |node: &Node| match self.layers.get(node_id(node)) {
                Some((true, level)) => (0, *level),
                None => (1, 0),
                Some((false, level)) => (2, *level),
            };
            let nodes = &mut self.page.nodes;
            let own = self.story_nodes.min(nodes.len());
            let (stories, body) = nodes.split_at_mut(own);
            stories.sort_by_key(level);
            body.sort_by_key(level);
        }
        self.add_page_borders();
        self.settle_horizontal_in_vertical();
        self.warn_of_fonts();
        if let Some(background) = self.background {
            background.draw(&mut self.page);
        }
        self.page.warnings.clone_from(&self.warnings);
        let next_number = self.page.number + 1;
        if let Some((start, nodes)) = self.counts_from.take() {
            // The page that the section starts on has its number, though it
            // shows that of the section before. Where nothing of it found
            // room there, it starts on the next page.
            let first = self.page.number + usize::from(self.page.nodes.len() <= nodes);
            self.page_offset = isize::try_from(start)
                .unwrap_or(0)
                .saturating_sub(isize::try_from(first).unwrap_or(0));
        }
        let finished = std::mem::replace(
            &mut self.page,
            Page::new(
                next_number,
                self.physical.width,
                self.physical.height,
                "docx",
            ),
        );
        self.upright.clear();
        self.on_page.clear();
        self.sink.consume(finished)?;
        self.pages_emitted += 1;
        if create_next {
            self.start_page()?;
        }
        Ok(())
    }

    /// Moves the text of a page that it does not fill to the middle or the
    /// foot, `<w:vAlign>`, and leaves what has its place on the page.
    fn align_page(&mut self) {
        let share = self.physical.vertical_align;
        if share == 0.0 || self.physical.vertical() {
            return;
        }
        let free = (self.bottom().min(self.body.1) - self.deepest.max(self.y)) * share;
        if free < 0.01 {
            return;
        }
        let start = self.story_nodes.min(self.page.nodes.len());
        for node in &mut self.page.nodes[start..] {
            if !self.on_page.contains(node_id(node)) {
                shift_node(node, 0.0, free);
            }
        }
        let clips = self.story_parts[0].min(self.page.clips.len());
        for clip in &mut self.page.clips[clips..] {
            clip.transform = compose([1.0, 0.0, 0.0, 1.0, 0.0, free], clip.transform);
        }
        let masks = self.story_parts[1].min(self.page.masks.len());
        shift_masks(&mut self.page.masks[masks..], 0.0, free);
    }

    /// Names the fonts of the page whose widths are not known, as the lines
    /// of their text can end elsewhere than in Word.
    fn warn_of_fonts(&mut self) {
        let mut unknown = BTreeSet::new();
        for node in &self.page.nodes {
            let Node::Text { runs, .. } = node else {
                continue;
            };
            for run in runs {
                let name = run.font_family.split(',').next().unwrap_or_default();
                let name = name.trim().trim_matches(['\'', '"']);
                let letters = |character: char| character.is_alphanumeric() && !is_cjk(character);
                if run.text.chars().any(letters) && !name.is_empty() && !is_known(name) {
                    unknown.insert(name.to_owned());
                }
            }
        }
        for name in unknown {
            self.warn_once(format!(
                "DOCX font {name:?} is laid out with the widths of common fonts, so its lines, and pages after them, can end elsewhere than in Word"
            ));
        }
    }

    /// Writes a page with nothing on it, no header either.
    fn blank_page(&mut self) -> Result<()> {
        self.page.nodes.clear();
        self.page.clips.clear();
        self.within_limit()?;
        self.page.warnings.clone_from(&self.warnings);
        let next = Page::new(
            self.page.number + 1,
            self.physical.width,
            self.physical.height,
            "docx",
        );
        self.sink.consume(std::mem::replace(&mut self.page, next))?;
        self.pages_emitted += 1;
        Ok(())
    }

    fn within_limit(&self) -> Result<()> {
        if self.page.number > self.max_pages {
            return Err(Error::LimitExceeded(format!(
                "DOCX pagination exceeds {} pages",
                self.max_pages
            )));
        }
        Ok(())
    }

    /// `<w:cols w:sep="1">`: a rule between the columns.
    fn column_separators(&mut self) {
        if !self.physical.columns.separator || self.columns.len() < 2 {
            return;
        }
        let bottom = self.deepest.max(self.y);
        if bottom <= self.column_top + 1.0 {
            return;
        }
        let places = self.columns.clone();
        for pair in places.windows(2) {
            let x = (pair[0].0 + pair[0].1 + pair[1].0) / 2.0;
            self.rule(
                (x, self.column_top, x, bottom),
                &BorderLine {
                    color: "#000000".into(),
                    width: 0.5,
                    kind: BorderKind::Single,
                    waves: false,
                    space: 0.0,
                },
                "column-separator",
                "",
            );
        }
    }

    fn add_page_borders(&mut self) {
        let setup = self.physical.clone();
        if setup.borders.iter().all(Option::is_none) {
            return;
        }
        let space = |side: usize| {
            setup.borders[side]
                .as_ref()
                .map_or(0.0, |(_, space)| *space)
        };
        let half = |side: usize| {
            setup.borders[side]
                .as_ref()
                .map_or(0.0, |(line, _)| line.extent() / 2.0)
        };
        // The space is what lies between the line and the edge of the page
        // or the text.
        let (left, top, right, bottom) = if setup.borders_from_page {
            (
                space(1) + half(1),
                space(0) + half(0),
                setup.width - space(3) - half(3),
                setup.height - space(2) - half(2),
            )
        } else {
            (
                setup.margin_left - space(1) - half(1),
                setup.margin_top - space(0) - half(0),
                setup.width - setup.margin_right + space(3) + half(3),
                setup.height - setup.margin_bottom + space(2) + half(2),
            )
        };
        let line = |side: usize| setup.borders[side].as_ref().map(|(line, _)| line.clone());
        self.push_edges(
            [line(0), line(3), line(2), line(1)],
            [left, top, right - left, bottom - top],
            "page-border",
            "",
        );
    }

    // Notes.

    /// The number a note goes by.
    /// Lays a note out for the foot of the page. `None` when the file lacks
    /// it.
    fn note_buffer(&mut self, note: &NoteReference) -> Result<Option<Buffer>> {
        if let Some(buffer) = self.note_buffers.get(note) {
            return Ok(Some(buffer.clone()));
        }
        let Some(blocks) = self.notes.get(note) else {
            self.warn_once(format!(
                "DOCX {} {} is referenced but missing",
                note.name(),
                note.id
            ));
            return Ok(None);
        };
        let label = if note.id == NOTE_GOES_ON {
            String::new()
        } else {
            self.note_label(note)
        };
        let previous = std::mem::replace(&mut self.current_note, label);
        let region = Region {
            left: 0.0,
            width: self
                .note_columns()
                .first()
                .map_or(self.setup.text_width(), |(_, width)| *width),
            kind: Kind::Note(note.clone()),
            breaks: false,
            cuts: Vec::new(),
            downward: self.physical.vertical(),
            slack: 0.0,
        };
        let ground = self.ground.take();
        let color = self.text_color.take();
        let buffer = self.capture(region, |layout| layout.blocks(blocks));
        self.ground = ground;
        self.text_color = color;
        self.current_note = previous;
        let mut buffer = buffer?;
        buffer.notes.clear();
        self.note_buffers.insert(note.clone(), buffer.clone());
        Ok(Some(buffer))
    }

    /// How tall the paragraph is that holds the rule over the notes, and how
    /// far down the rule stands in it, which is where a dash would.
    fn separator_room(&self, endnotes: bool) -> (f64, f64) {
        let (notes, listed) = if endnotes {
            (&self.notes.endnotes, self.settings.own_separators.1)
        } else {
            (&self.notes.footnotes, self.settings.own_separators.0)
        };
        let paragraph = notes
            .get(NOTE_SEPARATOR)
            .and_then(|blocks| blocks.first())
            .and_then(|block| match block {
                Block::Paragraph(paragraph) => Some(paragraph),
                Block::Table(_) => None,
            });
        let Some(paragraph) = paragraph else {
            return (13.8, 11.5);
        };
        let style = &paragraph.style;
        let mark = &paragraph.mark;
        let dash = mark.dash_height();
        // Word takes the paragraph from the file only where the settings name
        // it, and else one of its own without any spacing.
        if !listed {
            let (height, ascent) = mark.line_height(false);
            return (height, ascent - dash);
        }
        let (height, ascent) = line_metrics(
            style.line_spacing.unwrap_or(LineSpacing::Multiple(1.0)),
            mark.line_height(false),
            None,
        );
        let before = style.space_before.unwrap_or(0.0);
        (
            before + height + style.space_after.unwrap_or(0.0),
            before + ascent - dash,
        )
    }

    fn note_separator(&mut self, left: f64, width: f64, y: f64) {
        let id = self.next_id();
        self.push(Node::Path {
            id: format!("docx-note-separator-{id}"),
            d: format!(
                "M {} {} H {}",
                fmt(left),
                fmt(y),
                fmt(left + width.min(144.0))
            ),
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint: Paint::solid("#000000"),
                width: 0.5,
                miter_limit: 10.0,
                ..Stroke::default()
            },
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta {
                kind: "note-separator".into(),
                ..SourceMeta::default()
            },
        });
    }

    /// The endnotes follow the text of the document.
    fn add_endnotes(&mut self) -> Result<()> {
        let endnotes = std::mem::take(&mut self.endnotes);
        if endnotes.is_empty() {
            return Ok(());
        }
        let (room, rule) = self.separator_room(true);
        if self.y + room * 2.0 > self.bottom() {
            self.next_column()?;
        }
        self.note_separator(self.region.left, self.region.width, self.y + rule);
        self.used = true;
        self.y += room;
        for note in endnotes {
            let Some(blocks) = self.notes.get(&note) else {
                self.warn_once(format!(
                    "DOCX endnote {} is referenced but missing",
                    note.id
                ));
                continue;
            };
            self.current_note = self.note_label(&note);
            self.region.kind = Kind::Note(note);
            self.blocks(blocks)?;
        }
        self.region.kind = Kind::Body;
        Ok(())
    }

    /// How much room the notes of a piece of text need that are not on the
    /// page yet.
    pub(super) fn notes_room(&mut self, buffer: &Buffer) -> Result<f64> {
        Ok(self.room_for(&buffer.notes)?.0)
    }

    /// How much room notes need at the foot of the page, but for the ones
    /// that stand there, and the last of them.
    fn room_for(&mut self, notes: &[NoteReference]) -> Result<(f64, Option<Buffer>)> {
        let mut more = Vec::new();
        for note in notes {
            if !self.page_notes.iter().any(|known| known.note == *note)
                && let Some(buffer) = self.note_buffer(note)?
            {
                more.push(buffer);
            }
        }
        if more.iter().all(|buffer| buffer.height <= 0.0) {
            return Ok((0.0, more.pop()));
        }
        Ok((self.foot(&more) - self.foot(&[]), more.pop()))
    }

    pub(super) fn save_counters(&self) -> Counters {
        Counters {
            numbering: self.numbering_counters.clone(),
            notes: self.note_numbers.clone(),
            endnotes: self.endnotes.clone(),
        }
    }

    pub(super) fn restore_counters(&mut self, counters: Counters) {
        self.numbering_counters = counters.numbering;
        self.note_numbers = counters.notes;
        self.endnotes = counters.endnotes;
    }

    /// Something of the body is on the page now.
    pub(super) fn note_use(&mut self) {
        self.used |= self.region.kind == Kind::Body;
    }

    /// What follows starts here because it did not fit above, not because
    /// the text runs on.
    pub(super) fn clear_continued(&mut self) {
        self.continued = false;
    }

    /// The height of an empty page.
    pub(super) fn page_room(&self) -> f64 {
        if self.region.breaks {
            self.body.1 - self.body.0
        } else {
            f64::INFINITY
        }
    }

    /// The longest that a column of vertical text grows before it wraps.
    pub(super) fn longest_column(&self) -> f64 {
        (self.setup.height - self.setup.margin_top - self.setup.margin_bottom).max(12.0)
    }

    // Blocks.

    pub(super) fn blocks(&mut self, blocks: &[Block]) -> Result<()> {
        let mut index = 0usize;
        while let Some(block) = blocks.get(index) {
            self.keep_with_next(&blocks[index..])?;
            match block {
                Block::Paragraph(paragraph) => {
                    // Word knows no frames in a text box.
                    let in_box = matches!(self.region.kind, Kind::TextBox { .. });
                    if let Some(frame) = paragraph.style.frame.as_ref().filter(|_| !in_box) {
                        let count = blocks[index..]
                            .iter()
                            .take_while(|block| {
                                matches!(block, Block::Paragraph(next)
                                    if next.style.frame.as_ref() == Some(frame))
                            })
                            .count();
                        let framed = blocks[index..index + count]
                            .iter()
                            .filter_map(|block| match block {
                                Block::Paragraph(paragraph) => Some(paragraph.as_ref()),
                                Block::Table(_) => None,
                            })
                            .collect::<Vec<_>>();
                        self.frame(frame, &framed)?;
                        index += count;
                        continue;
                    }
                    let last = index + 1 == blocks.len();
                    self.paragraph(paragraph, last)?;
                }
                Block::Table(table) => self.table(table)?,
            }
            index += 1;
        }
        Ok(())
    }

    /// Finds how tall the columns of a section must be to come out even,
    /// where another section goes on below them.
    fn balance_columns(&mut self, blocks: &[Block]) -> Result<()> {
        let has_break = blocks.iter().any(|block| {
            matches!(block, Block::Paragraph(paragraph)
            if paragraph.page_break_before
                || paragraph.runs.iter().any(|run| {
                    run.text.contains([super::model::COLUMN_BREAK, PAGE_BREAK])
                }))
        });
        if has_break {
            return Ok(());
        }
        let counters = self.save_counters();
        let region = Region {
            left: 0.0,
            breaks: false,
            ..self.region.clone()
        };
        let buffer = self.capture(region, |layout| layout.blocks(blocks))?;
        self.restore_counters(counters);
        let columns = self.columns.len();
        // The pages that the section fills before its last one.
        let mut room = self.bottom() - self.y;
        let (mut pages, mut first) = (0usize, 0usize);
        loop {
            let marks = &buffer.marks[first..];
            // The space before the first paragraph of the section counts.
            let start = match marks.first() {
                Some(mark) if first > 0 => mark.top,
                _ => 0.0,
            };
            match past_columns(marks, columns, room, (start, true)) {
                None => break,
                // A piece taller than the page.
                Some(0) => return Ok(()),
                Some(passed) => first += passed,
            }
            pages += 1;
            room = self.body.1 - self.body.0;
        }
        let marks = &buffer.marks[first..];
        let (Some(start), Some(end)) = (marks.first(), marks.last()) else {
            return Ok(());
        };
        let start = if first > 0 { start.top } else { 0.0 };
        #[allow(clippy::cast_precision_loss)]
        let mut low = (end.bottom - start) / columns as f64;
        let mut high = room;
        for _ in 0..24 {
            let middle = (low + high) / 2.0;
            if past_columns(marks, columns, middle, (start, false)).is_none() {
                high = middle;
            } else {
                low = middle;
            }
        }
        if pages == 0 {
            self.column_bottom = (self.column_top + high + 0.1).min(self.column_bottom);
        } else {
            self.balanced = Some((pages, high));
        }
        Ok(())
    }

    /// Starts a new page where a heading would otherwise stand alone at the
    /// foot of this one: `<w:keepNext>` paragraphs go with the first line of
    /// what follows them.
    fn keep_with_next(&mut self, blocks: &[Block]) -> Result<()> {
        if !self.region.breaks {
            return Ok(());
        }
        self.kept_until = 0.0;
        self.held_lines = 0;
        let kept = blocks
            .iter()
            .take_while(|block| {
                matches!(block, Block::Paragraph(paragraph)
                    if (paragraph.style.keep_next == Some(true) || paragraph.only_holds_drawings())
                        && paragraph.style.frame.is_none()
                        && !paragraph.page_break_before)
            })
            .take(LONGEST_KEPT)
            .count();
        if kept == 0 || kept == blocks.len() {
            return Ok(());
        }
        // A page may end inside a paragraph that is kept with the next: what
        // stands above it needs its first lines only, and its last lines go
        // along with what follows.
        let mut parts = |block: &Block| match block {
            Block::Paragraph(paragraph) if paragraph.style.keep_lines != Some(true) => {
                let least = if paragraph.style.widow_control == Some(false) {
                    1
                } else {
                    2
                };
                (self.line_heights(paragraph).len() >= 2 * least).then_some(least)
            }
            _ => None,
        };
        let tail = parts(&blocks[0]);
        let kept = (1..kept)
            .find(|index| parts(&blocks[*index]).is_some())
            .unwrap_or(kept);
        let mut height = 0.0;
        let mut references = Vec::new();
        let mut over_notes = 0.0;
        for (index, block) in blocks[..=kept].iter().enumerate() {
            let paragraph = match block {
                // It takes no room, and what hangs on it stands beside the
                // text that follows.
                Block::Paragraph(paragraph) if index < kept && paragraph.only_holds_drawings() => {
                    continue;
                }
                Block::Paragraph(paragraph) => paragraph,
                Block::Table(table) => {
                    if table.anchor.is_none() {
                        height += self.table_start(table)?;
                    }
                    continue;
                }
            };
            if paragraph.page_break_before {
                return Ok(());
            }
            if let Some(frame) = &paragraph.style.frame {
                // The whole frame has to fit.
                if frame.hangs_on_text() {
                    let text = blocks[index..]
                        .iter()
                        .map_while(|block| match block {
                            Block::Paragraph(next) if next.style.frame.as_ref() == Some(frame) => {
                                Some(next)
                            }
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    let mut tall = 0.0;
                    for next in text {
                        let style = &next.style;
                        tall += style.space_before.unwrap_or(0.0)
                            + style.space_after.unwrap_or(0.0)
                            + self
                                .line_heights(next)
                                .iter()
                                .map(|line| line.0)
                                .sum::<f64>();
                    }
                    height += frame.y
                        + match frame.height {
                            Some((given, true)) => given,
                            Some((given, false)) => tall.max(given),
                            None => tall,
                        };
                }
                continue;
            }
            let mut lines = self.line_heights(paragraph);
            let border = |side| {
                let style = &paragraph.style;
                border_room(style, paragraph.joined, &paragraph.between, side)
            };
            height += paragraph.style.space_before.unwrap_or(0.0) + border(0);
            if index == kept {
                // As many lines as may stand alone at the foot of a page.
                let count = match lines.len() {
                    count if paragraph.style.keep_lines == Some(true) => count,
                    _ if paragraph.style.widow_control == Some(false) => 1,
                    count if count <= 3 => count,
                    _ => 2,
                };
                let after = paragraph.style.space_after.unwrap_or(0.0);
                over_notes = lines[count - 1].1 + if count == lines.len() { after } else { 0.0 };
                lines.truncate(count);
                height += lines.iter().map(|line| line.0).sum::<f64>() - lines[count - 1].1;
            } else {
                // The text goes on below an object that leaves it no room
                // beside it.
                let (mut top, mut bottom) = (height, height);
                for (anchor, object) in &paragraph.floating {
                    let place = &anchor.vertical;
                    if anchor.wrap == Wrap::TopAndBottom
                        && place.align.is_none()
                        && matches!(place.relative.as_str(), "paragraph" | "line" | "")
                    {
                        let from = height + place.offset - anchor.distance[0];
                        let to = height + place.offset + object.height + anchor.distance[2];
                        if from < top + 1.0 && to > top {
                            top = to;
                        }
                        bottom = bottom.max(to);
                    }
                }
                let text = lines.iter().map(|line| line.0).sum::<f64>();
                height = (top + text).max(bottom)
                    + border(2)
                    + paragraph.style.space_after.unwrap_or(0.0);
            }
            references.extend(lines.into_iter().flat_map(|line| line.2));
        }
        // The notes that these lines refer to need room too, the last of them
        // for its first lines only.
        let (mut notes, last) = self.room_for(&references)?;
        if let Some(last) = last {
            notes = (notes - last.height + last.first_height()).max(0.0);
        }
        if notes > 0.0 || !self.page_notes.is_empty() {
            height += over_notes;
        }
        if self.y + height + notes > self.bottom()
            && height + notes < self.body.1 - self.body.0
            && !self.at_page_top()
        {
            if let Some(lines) = tail {
                self.held_lines = lines;
                return Ok(());
            }
            self.next_column()?;
        }
        self.kept_until = self.y + height;
        Ok(())
    }

    /// The line grid that a paragraph's lines stand on.
    fn grid(&self, style: &ParagraphStyle) -> Option<f64> {
        let grid = match self.region.kind {
            Kind::Body | Kind::TextBox { story: None } => true,
            Kind::Cell { story: None } => self.settings.grid_in_tables || self.setup.grid_in_cells,
            _ => false,
        };
        self.setup
            .line_grid
            .filter(|_| grid && style.snap_to_grid != Some(false))
    }

    fn glyphs(&self, runs: &[Run], paragraph: &Paragraph) -> Glyphs {
        let style = &paragraph.style;
        let kept;
        let runs = if self.region.breaks
            || !runs
                .iter()
                .any(|run| run.text.contains([PAGE_BREAK, COLUMN_BREAK]))
        {
            runs
        } else {
            // A page does not break in a cell or a text box, nor does a line.
            kept = runs
                .iter()
                .map(|run| run.with_text(run.text.replace([PAGE_BREAK, COLUMN_BREAK], "")))
                .collect::<Vec<_>>();
            &kept
        };
        // Narrow characters count as half an em where the file balances them.
        let extra = match self.region.kind.story() {
            // The grid is not for headers and footers.
            Some(_) => 0.0,
            None => self.physical.character_space,
        };
        let balanced = self.settings.balances_widths;
        let mut glyphs = Glyphs::new(
            runs,
            &paragraph.objects,
            (extra, if balanced { extra / 2.0 } else { extra }),
            !self.settings.spares_punctuation,
            (
                style.apart_from_letters.unwrap_or(true),
                style.apart_from_digits.unwrap_or(true),
            ),
        );
        glyphs.set_strict(self.settings.strict_line_ends);
        glyphs
    }

    /// How tall a paragraph's lines will be, without its number, and how
    /// much of that may reach past the foot of a page.
    fn line_heights(&mut self, paragraph: &Paragraph) -> Vec<(f64, f64, Vec<NoteReference>)> {
        let style = &paragraph.style;
        let runs = self.materialize_fields(&paragraph.runs);
        let glyphs = self.glyphs(&runs, paragraph);
        if glyphs.is_empty() {
            return vec![(self.blank_line(paragraph).0, 0.0, Vec::new())];
        }
        let (_, width) = self.text_span(style);
        let mut heights = Vec::new();
        let mut at = 0usize;
        loop {
            let room = line_room(style, width, glyphs.is_first(at), self.settings);
            let (line, next) = glyphs.line(at, &room);
            let (height, _, extra) = self.line_size(&glyphs, &line, paragraph);
            heights.push((height, extra, note_references(&glyphs, &line, self)));
            let end = line.end;
            at = next;
            if end == LineEnd::Paragraph || heights.len() > 200 {
                return heights;
            }
        }
    }

    /// The left edge and the width between a paragraph's indents.
    fn text_span(&self, style: &ParagraphStyle) -> (f64, f64) {
        let (mut left, mut right) = (
            style.left_indent.unwrap_or(0.0),
            style.right_indent.unwrap_or(0.0),
        );
        if style.right_to_left() {
            // `w:left` means the side where the lines start.
            std::mem::swap(&mut left, &mut right);
        }
        (
            self.region.left + left,
            (self.region.width - self.beside_grid() - left - right).max(12.0),
        )
    }

    /// The room at the right of the body that is too narrow for one more
    /// character of the grid, which Word 2010 and those before it leave empty.
    fn beside_grid(&self) -> f64 {
        let cell = self.settings.character_size + self.setup.character_space;
        if self.settings.compatibility_mode > 14
            || !self.setup.character_grid
            || !matches!(self.region.kind, Kind::Body)
            || cell < 1.0
        {
            return 0.0;
        }
        let width = self.region.width;
        width - ((width / cell + 0.001).floor() * cell)
    }

    /// How tall a line is, how far down its baseline stands, and how much of
    /// the height is there only for a multiple of the line spacing.
    fn line_size(&self, glyphs: &Glyphs, line: &Line, paragraph: &Paragraph) -> (f64, f64, f64) {
        let style = &paragraph.style;
        let spacing = style.line_spacing.unwrap_or(LineSpacing::Multiple(1.0));
        let (mut above, mut below) = (0.0f64, 0.0f64);
        let mut object = 0.0f64;
        // How far a lowered object reaches below the line.
        let mut sunk = 0.0f64;
        // How far the equations of the line reach up and down.
        let mut tall = (0.0f64, 0.0f64);
        // How far the text reaches up without the number of a list item.
        let mut text = 0.0f64;
        let stands = self.stands(style);
        for (run, character) in glyphs.heights(line) {
            if let Some(shown) = run
                .object
                .and_then(|(index, _)| paragraph.objects.get(index))
                .filter(|shown| !matches!(shown.content, Content::CheckBox(_)))
            {
                if let Content::Equation(equation) = &shown.content {
                    for reach in [equation.reach(), equation.text_reach()] {
                        tall = (tall.0.max(reach.0), tall.1.max(reach.1));
                    }
                } else {
                    let raised = if stands == Stands::Baseline {
                        run.raised()
                    } else {
                        0.0
                    };
                    object = object.max(shown.line_height() + raised);
                    sunk = sunk.max(-raised);
                }
                continue;
            }
            // A tab does not make its line taller, as the ones in a table of
            // contents show, which Word writes in another font and size.
            if is_tab(character) {
                continue;
            }
            let reach = run.reach_of(character, stands);
            let rise = run.ruby.as_ref().map_or(0.0, |ruby| ruby.rise());
            // A number makes its line taller above the text alone.
            if !run.is_number {
                text = text.max(reach.0).max(rise);
                below = below.max(reach.1);
            }
            above = above.max(reach.0).max(rise);
        }
        if above > 0.0 && text <= 0.0 {
            // Behind a number alone stands the paragraph's mark.
            let reach = paragraph.mark.reach(false, stands);
            text = reach.0;
            above = above.max(reach.0);
            below = below.max(reach.1);
        }
        if tall != (0.0, 0.0) {
            if above + below <= 0.0 {
                (above, below) = paragraph.mark.reach(false, stands);
                text = above;
            }
            above = above.max(object);
            return match (spacing, self.grid(style)) {
                (LineSpacing::Multiple(multiple), None) => {
                    // It makes the line taller without being multiplied.
                    let (up, down) = (above.max(tall.0), below.max(tall.1));
                    let extra = (text + below) * (multiple - 1.0);
                    (up + down + extra, up + extra.min(0.0), extra.max(0.0))
                }
                (LineSpacing::Exact(_), _) => {
                    let (height, ascent) = line_metrics(spacing, (above + below, above), None);
                    (height, ascent, 0.0)
                }
                (_, grid) => {
                    let (up, down) = (above.max(tall.0), below.max(tall.1));
                    let (height, ascent) = line_metrics(spacing, (up + down, up), grid);
                    (height, ascent, 0.0)
                }
            };
        }
        // A multiple of the line spacing adds a share of the text's height, not
        // of the picture's.
        let extra = |text: f64| match spacing {
            LineSpacing::Multiple(multiple) => text * (multiple - 1.0).max(0.0),
            _ => 0.0,
        };
        if object > 0.0
            && let Some(rule) = glyphs.rule_on(line, &paragraph.objects)
            && !matches!(spacing, LineSpacing::Exact(_))
        {
            // Nothing else counts where a horizontal line stands.
            let extra = extra(rule.height);
            return (rule.height + extra, rule.height, extra);
        }
        if above + below <= 0.0 {
            // At the end of the paragraph, its mark stands behind the spaces.
            let run = glyphs
                .run_at(line)
                .filter(|_| line.end != LineEnd::Paragraph)
                .unwrap_or(&paragraph.mark);
            let (mut height, mut ascent) = run.line_height(false);
            if line.end == LineEnd::Page && glyphs.ends_with(line) {
                // The mark of the paragraph stands behind the page break.
                let mark = paragraph.mark.line_height(false);
                if mark.0 > height {
                    (height, ascent) = mark;
                }
            }
            (above, below) = (ascent, height - ascent);
            text = above;
            let tallest = object;
            let object = if object > 0.0 {
                // It is no lower than the text that could stand there.
                glyphs
                    .heights(line)
                    .filter(|(run, _)| run.object.is_some())
                    .map(|(run, _)| run.line_height(false).0)
                    .fold((object + sunk).max(height), f64::max)
            } else {
                object
            };
            if object > 0.0 && !matches!(spacing, LineSpacing::Exact(_)) {
                // A picture with a line to itself is as high as the line. Up
                // to Word 2010, only the mark at the end of the paragraph
                // counts as text there.
                // However the text stands beside one, it takes the whole line.
                let lowered = sunk + stands.offset(tallest, 0.0);
                if let Some(grid) = self.grid(style) {
                    let (height, ascent) = line_metrics(spacing, (object, object), Some(grid));
                    return (height, ascent - lowered, 0.0);
                }
                if let LineSpacing::AtLeast(minimum) = spacing {
                    let height = object.max(minimum);
                    return (height, height - lowered, 0.0);
                }
                let extra =
                    if line.end == LineEnd::Paragraph || self.settings.compatibility_mode >= 15 {
                        extra(height)
                    } else {
                        0.0
                    };
                return (object + extra, object - lowered, extra);
            }
        }
        if sunk > below && !matches!(spacing, LineSpacing::Exact(_)) {
            let (up, extra) = (above.max(object), extra(above + below));
            return match (spacing, self.grid(style)) {
                (LineSpacing::Multiple(_), None) => (up + sunk + extra, up, extra),
                (_, grid) => {
                    let (height, ascent) = line_metrics(spacing, (up + sunk, up), grid);
                    (height, ascent, 0.0)
                }
            };
        }
        if stands != Stands::Baseline && object > 0.0 {
            let lowered = stands.offset(object, 0.0);
            let extra = extra(above + below);
            let above = above.max(object - lowered);
            let height = above + below.max(lowered);
            if matches!(spacing, LineSpacing::Exact(_)) || self.grid(style).is_some() {
                let (height, ascent) = line_metrics(spacing, (height, above), self.grid(style));
                return (height, ascent, 0.0);
            }
            let taller = match spacing {
                LineSpacing::AtLeast(minimum) => (minimum - height).max(0.0),
                _ => 0.0,
            };
            return (height + taller + extra, above + taller, extra);
        }
        if object > above {
            // A picture stands on the baseline, and the line grows with it.
            // An exact line cuts it off.
            if let LineSpacing::Exact(_) = spacing {
                let (height, ascent) = line_metrics(spacing, (above + below, above), None);
                return (height, ascent, 0.0);
            }
            if let Some(grid) = self.grid(style) {
                let (height, ascent) = line_metrics(spacing, (object + below, object), Some(grid));
                return (height, ascent, 0.0);
            }
            if let LineSpacing::AtLeast(_) = spacing {
                let (height, ascent) = line_metrics(spacing, (object + below, object), None);
                return (height, ascent, 0.0);
            }
            let extra = extra(above + below);
            return (object + below + extra, object, extra);
        }
        let grid = self.grid(style);
        if let (LineSpacing::Multiple(_), None) = (spacing, grid) {
            // The number is not multiplied.
            let more = (above - text).max(0.0);
            let (height, ascent) = line_metrics(spacing, (text + below, text), None);
            return (height + more, ascent + more, extra(text + below));
        }
        let (height, ascent) = line_metrics(spacing, (above + below, above), grid);
        // The room that the grid leaves under the text may stand past the foot
        // of the page too.
        let under = grid.map_or(0.0, |_| height - ascent - below);
        (height, ascent, extra(above + below).max(under))
    }

    /// What the characters of a line have at one height: their baseline, or
    /// their middle in vertical text, unless the paragraph says otherwise.
    fn stands(&self, style: &ParagraphStyle) -> Stands {
        style.stands.unwrap_or(if self.region.downward {
            Stands::Center
        } else {
            Stands::Baseline
        })
    }

    /// The height of an empty paragraph's line.
    fn blank_line(&self, paragraph: &Paragraph) -> (f64, f64) {
        let style = &paragraph.style;
        line_metrics(
            style.line_spacing.unwrap_or(LineSpacing::Multiple(1.0)),
            self.reach_of_mark(paragraph),
            self.grid(style),
        )
    }

    /// The height of the paragraph's mark and how far of it is above the line.
    fn reach_of_mark(&self, paragraph: &Paragraph) -> (f64, f64) {
        let style = &paragraph.style;
        let mark = &paragraph.mark;
        let japanese = mark.fonts.prefers_east_asian == Some(true)
            && mark.fonts.east_asian.is_some()
            && self.setup.line_grid.is_some()
            && style.snap_to_grid != Some(false);
        let (above, below) = mark.reach(japanese, self.stands(style));
        (above + below, above)
    }

    /// The gaps between floating objects that a line `height` tall at `y`
    /// goes on through, from left to right, and the `y` at which there are
    /// any. `text` is its height without the room below that its line spacing
    /// adds, and `step` is how far down it is tried next beside an outline.
    /// A line `without_text` stands in a narrower one. One of them takes the
    /// first `word`, with the indent before it.
    fn free_spans(
        &self,
        y: f64,
        (height, text, step): (f64, f64, f64),
        (left, width): (f64, f64),
        without_text: bool,
        word: f64,
    ) -> (f64, Vec<(f64, f64)>) {
        let mut y = y;
        for _ in 0..1_024 {
            let end = |exclusion: &Exclusion| y - 0.5 + if exclusion.frame { height } else { text };
            // Word keeps a line clear of an outline that it only touches.
            let touch = |exclusion: &Exclusion| {
                if exclusion.outline.is_empty() {
                    0.01
                } else {
                    -0.01
                }
            };
            let near = self.exclusions.iter().filter(|exclusion| {
                exclusion.top < end(exclusion)
                    && exclusion.bottom > y + touch(exclusion)
                    && exclusion.left < left + width
                    && exclusion.right > left
            });
            let mut gaps = vec![(left, left + width)];
            let mut next = f64::INFINITY;
            // Beside a table in a cell, less will do.
            let mut tables = matches!(self.region.kind, Kind::Cell { .. });
            for exclusion in near {
                let Some((from_left, to_right)) =
                    exclusion.reach(y + touch(exclusion), end(exclusion))
                else {
                    continue;
                };
                tables &= exclusion.table;
                // Past an outline, Word tries one line after the other.
                next = next.min(if exclusion.outline.is_empty() {
                    exclusion.bottom + 0.01
                } else {
                    y + step.max(1.0)
                });
                let Wrap::Square(side) = exclusion.wrap else {
                    gaps.clear();
                    continue;
                };
                let more_on_the_left = from_left - left >= left + width - to_right;
                let (before, after) = match side {
                    Side::Both => (true, true),
                    Side::Left => (true, false),
                    Side::Right => (false, true),
                    Side::Largest => (more_on_the_left, !more_on_the_left),
                };
                gaps = gaps
                    .into_iter()
                    .flat_map(|(from, to)| {
                        [
                            before.then_some((from, to.min(from_left))),
                            after.then_some((from.max(to_right), to)),
                        ]
                    })
                    .flatten()
                    .filter(|(from, to)| to > from)
                    .collect();
            }
            if next.is_infinite() {
                return (y, vec![(left, width)]);
            }
            let narrowest = if tables || without_text {
                NARROWEST_GAP / 4.0
            } else {
                NARROWEST_GAP
            };
            if !gaps
                .iter()
                .any(|(from, to)| to - from + 0.01 >= word.min(width))
            {
                gaps.clear();
            }
            gaps.retain(|(from, to)| to - from >= narrowest.min(width));
            if !gaps.is_empty() {
                gaps.sort_by(|one, other| one.0.total_cmp(&other.0));
                let spans = gaps.iter().map(|(from, to)| (*from, to - from));
                return (y, spans.collect());
            }
            y = next;
        }
        (y, vec![(left, width)])
    }

    /// Where the text goes on after a line from `top` to `bottom` that ends
    /// with a break past the floating objects beside it, or past those on one
    /// `side` of the place that the line has.
    fn below_floats(&self, top: f64, bottom: f64, place: (f64, f64), side: Option<Beside>) -> f64 {
        let middle = place.0 + place.1 / 2.0;
        let (left, right) = (self.region.left, self.region.left + self.region.width);
        self.exclusions
            .iter()
            .filter(|exclusion| {
                exclusion.top < bottom
                    && exclusion.bottom > top
                    && exclusion.left < right
                    && exclusion.right > left
                    && match side {
                        None => true,
                        Some(Beside::Left) => exclusion.left < middle,
                        Some(Beside::Right) => exclusion.right > middle,
                    }
            })
            .map(|exclusion| exclusion.bottom)
            .fold(bottom, f64::max)
    }

    fn paragraph(&mut self, paragraph: &Paragraph, last: bool) -> Result<()> {
        // The mark of a section break starts no page.
        let section_mark = paragraph.ends_section
            && !self.goes_on
            && paragraph.runs.is_empty()
            && paragraph.floating.is_empty();
        if self.region.breaks && paragraph.page_break_before && self.used && !section_mark {
            self.next_page()?;
            // Up to Word 2010, the space before it stayed.
            self.continued = self.settings.compatibility_mode >= 15;
        }
        let style = &paragraph.style;
        let mut runs = self.numbered_runs(paragraph);
        let numbers = runs.len() - paragraph.runs.len();
        // A hidden mark that stands alone counts in its list and shows
        // nothing, its number included.
        if paragraph.hidden && paragraph.runs.is_empty() && paragraph.floating.is_empty() {
            return Ok(());
        }
        let with_picture = (numbers > 0)
            .then(|| self.with_picture_bullet(paragraph, &mut runs[0]))
            .flatten();
        let paragraph = with_picture.as_ref().unwrap_or(paragraph);
        let runs = self.materialize_fields(&runs);
        let mut glyphs = self.glyphs(&runs, paragraph);
        if numbers > 0 && !style.right_to_left() {
            let level = self
                .numbering
                .level(&paragraph.numbering_id, paragraph.numbering_level);
            glyphs.set_label(level.map_or(0.0, |level| level.back));
        }
        // Word leaves the space before a paragraph out at the top of a page
        // that the text runs on to.
        let continued = std::mem::take(&mut self.continued) && self.at_top();
        let mut before = if continued || (style.is_automatic(false) && self.at_top()) {
            0.0
        } else {
            style.space_before.unwrap_or(0.0)
        };
        let blank = glyphs.is_empty();
        let mut single = blank;
        // Over notes nothing stands past the foot of the text.
        let noted = self.region.breaks && !self.page_notes.is_empty();
        let first_height = if blank {
            // What a multiple adds may stand past the foot of the page.
            let height = self.blank_line(paragraph).0;
            match style.line_spacing {
                Some(LineSpacing::Multiple(multiple)) if self.grid(style).is_none() && !noted => {
                    height / multiple.max(1.0)
                }
                _ => height,
            }
        } else {
            let room = LineRoom::even(self.text_span(style).1);
            let (line, _) = glyphs.line(0, &room);
            single = line.end == LineEnd::Paragraph;
            // A page break finds room at the foot of any page.
            if line.is_page_break() {
                0.0
            } else {
                let (height, _, extra) = self.line_size(&glyphs, &line, paragraph);
                height - if noted { 0.0 } else { extra }
            }
        };
        // The mark of a section break takes no line of its own, unless it
        // is all there is of a section that the next one goes on below.
        let no_line = blank && paragraph.ends_section && !self.goes_on;
        if blank && (paragraph.hidden || no_line) && paragraph.floating.is_empty() {
            return Ok(());
        }
        // Nor does a hidden one that only holds drawings.
        let no_line = no_line || (blank && paragraph.hidden);
        let first_height = if no_line { 0.0 } else { first_height };
        // An empty paragraph at the very end makes a page of its own only
        // where its mark has no room, whatever the line around it would take.
        let carried = !(blank && last && paragraph.floating.is_empty())
            || self.y + before + self.reach_of_mark(paragraph).0 > self.bottom() + 0.01;
        if self.region.breaks
            && !self.at_page_top()
            && self.y + before + first_height > self.bottom() + 0.01
            && carried
        {
            self.next_column()?;
            self.continued = false;
            before = 0.0;
        }
        if self.region.kind == Kind::Body && self.marks.is_none() && self.style_texts.is_wanted() {
            let number = (numbers > 0).then(|| runs[0].text.as_str());
            self.style_texts.note(paragraph, number.unwrap_or_default());
        }
        // An object that is aligned with the paragraph takes it along to the
        // next page where it does not fit on this one.
        let aligned = |(anchor, object): &(Anchor, Object)| {
            matches!(anchor.vertical.relative.as_str(), "paragraph" | "line")
                && anchor.wrap != Wrap::None
                && self.y + anchor.vertical.offset + object.height > self.body.1 + 0.05
                && object.height <= self.body.1 - self.body.0
        };
        let pushed = |(anchor, _): &(Anchor, Object)| {
            !self.totals.pushed.is_empty()
                && self
                    .totals
                    .pushed
                    .contains(&(std::ptr::from_ref(&anchor.vertical) as usize))
        };
        if self.region.breaks
            && !self.at_page_top()
            && paragraph
                .floating
                .iter()
                .any(|floating| aligned(floating) || pushed(floating))
        {
            self.next_column()?;
            self.continued = false;
            before = 0.0;
        }
        // What hangs on the paragraph counts from above the space before it.
        let paragraph_top = self.y;
        self.in_line = if self.physical.vertical() {
            (numbers, first_height)
        } else {
            (0, 0.0)
        };
        self.floating_objects(paragraph, &glyphs, 0)?;
        if no_line {
            return Ok(());
        }
        self.y += before;
        if !self.exclusions.is_empty() && first_height > 0.0 {
            // A paragraph of one line stands above a table or an object
            // without text beside it only with the space after it, and any starts below
            // one with its own space before it.
            let band = |exclusion: &Exclusion| {
                exclusion.table || !matches!(exclusion.wrap, Wrap::Square(_))
            };
            let after = style
                .space_after
                .filter(|_| single && self.exclusions.iter().any(band))
                .unwrap_or(0.0);
            let free = self
                .free_spans(
                    self.y,
                    (first_height + after, first_height + after, first_height),
                    self.text_span(style),
                    glyphs.is_without_text(0),
                    0.0,
                )
                .0;
            if free > self.y + 0.01 {
                self.y = free + before;
            }
        }
        let mut band = Band {
            style,
            joined: paragraph.joined,
            between: &paragraph.between,
            first: true,
            node: self.page.nodes.len(),
            clip: self.page.clips.len(),
            above: paragraph_top,
            top: if paragraph.joined.0 {
                paragraph_top
            } else {
                self.y
            },
            left: self.region.left,
            width: self.region.width,
        };
        self.y += band.room(0);
        let from = self.marks.as_ref().map_or(0, Vec::len);
        if blank {
            self.used |= self.region.kind == Kind::Body;
            let (height, ascent) = self.blank_line(paragraph);
            self.y = self
                .free_spans(
                    self.y,
                    (height, height, height),
                    self.text_span(style),
                    true,
                    0.0,
                )
                .0;
            let top = self.y;
            self.number_line(style, 0.0, top + ascent);
            let bottom = self.bottom();
            self.y = if carried {
                self.y + height
            } else {
                (self.y + height).min(bottom.max(self.y))
            };
            self.mark(top);
        } else {
            self.lines(paragraph, &glyphs, &mut band)?;
            self.hold_lines(from, style);
            if self.region.breaks && self.at_top() {
                // It ended in a page break, and its mark stayed there. The
                // next one starts at the top as if the text ran on to it.
                self.continued = true;
                return Ok(());
            }
        }
        if let Some(mark) = self.marks.as_mut().and_then(|marks| marks.get_mut(from)) {
            mark.before = before;
        }
        let line_end = self.y;
        self.y += band.room(2);
        let text_end = self.y;
        // The border below stands on the page of the last line.
        if let Some(mark) = self.marks.as_mut().and_then(|marks| marks.last_mut())
            && mark.bottom.to_bits() == line_end.to_bits()
        {
            mark.bottom = text_end;
            mark.after = style.space_after.unwrap_or(0.0);
        }
        self.y += style.space_after.unwrap_or(0.0);
        if self.region.breaks && self.y > self.bottom() {
            // The space after the last paragraph of balanced columns stands
            // above the next section.
            let foot = if self.column_bottom < self.body.1 {
                self.y.min(self.body.1)
            } else {
                self.bottom()
            };
            self.y = foot.max(text_end);
        }
        let end = if band.joined.1 { self.y } else { text_end };
        self.decorate(&band, end, true);
        Ok(())
    }

    /// Lays out the lines of a paragraph, over as many pages as they take.
    fn lines(&mut self, paragraph: &Paragraph, glyphs: &Glyphs, band: &mut Band<'_>) -> Result<()> {
        let style = &paragraph.style;
        let mut at = 0usize;
        let mut breaks = 0usize;
        loop {
            let planned = self.plan(paragraph, glyphs, at);
            let Some(end) = planned
                .last()
                .map(|planned| (planned.next, planned.line.end))
            else {
                return Ok(());
            };
            // How many of these lines fit here, with the notes they refer to.
            let mut fit = 0usize;
            let mut references = Vec::new();
            // The line whose last note goes on at the foot of the next page.
            let mut cut = None;
            if self.region.breaks {
                for planned in &planned {
                    let own = note_references(glyphs, &planned.line, self);
                    let refers = !own.is_empty();
                    references.extend(own);
                    let (notes, last) = self.room_for(&references)?;
                    // Over notes nothing stands past the foot of the text,
                    // not even the space after the paragraph.
                    let foot = planned.top
                        + if notes == 0.0 && self.page_notes.is_empty() {
                            planned.least
                        } else if planned.line.end == LineEnd::Paragraph {
                            planned.height + style.space_after.unwrap_or(0.0)
                        } else {
                            planned.height
                        }
                        + if planned.line.end == LineEnd::Paragraph {
                            band.room(2)
                        } else {
                            0.0
                        };
                    let over = |foot: f64| foot + notes > self.bottom() + 0.002;
                    // A page break without any text goes past the foot, though on a
                    // page that is quite full it stands on the next one, which
                    // stays empty.
                    let room = self.bottom() + style.space_before.unwrap_or(0.0) - planned.top;
                    let stays = !over(foot)
                        || planned.line.is_page_break()
                            && (room > 0.05 || planned.next < glyphs.len());
                    if let Some(last) = last.filter(|_| refers && over(foot.max(self.kept_until))) {
                        let left = self.bottom() - foot.max(self.kept_until);
                        let room = self.room_for_last(&references, (notes, left), &last)?;
                        let notice = self
                            .continuation_notice()
                            .map_or(0.0, |notice| notice.height);
                        if last.first_height() + notice <= room {
                            fit += 1;
                            cut = references.pop().map(|note| (fit, note, last, room));
                            break;
                        }
                    }
                    if !stays {
                        break;
                    }
                    fit += 1;
                }
                let ends = matches!(end.1, LineEnd::Paragraph);
                let held = std::mem::take(&mut self.held_lines);
                if held > 0 && ends && at == 0 && fit == planned.len() && fit >= 2 * held {
                    fit -= held;
                }
                if fit < planned.len() && ends {
                    let left_over = planned.len() - fit;
                    let controlled = style.widow_control != Some(false);
                    if style.keep_lines == Some(true) && at == 0 {
                        fit = 0;
                    } else if controlled {
                        if left_over == 1 && fit > 0 {
                            fit -= 1;
                        }
                        if at == 0 && fit == 1 {
                            fit = 0;
                        }
                    }
                }
                if fit == 0 && (self.at_page_top() || (at == 0 && self.alone(style))) {
                    fit = 1;
                }
            } else {
                fit = planned.len();
            }
            if let Some((_, note, buffer, room)) = cut.filter(|cut| cut.0 == fit)
                && let (Some(first), Some(rest)) = self.split_note(buffer, room)
            {
                self.note_buffers.insert(note.clone(), first);
                self.note_rest.push(FootNote {
                    note,
                    buffer: rest,
                    columns: self.note_columns(),
                    goes_on: true,
                });
            }
            let done = fit == planned.len();
            let mut numbered = None;
            for planned in planned.into_iter().take(fit) {
                at = planned.next;
                let end = planned.line.end;
                self.y = planned.top;
                self.place_text(paragraph, glyphs, &planned);
                // The pieces of a line beside a floating object are one line.
                if numbered.replace(planned.top) != Some(planned.top) {
                    let shift = planned.span.0 - self.text_span(style).0;
                    self.number_line(style, shift, planned.top + planned.ascent);
                }
                self.y = planned.top + planned.height;
                self.mark(planned.top);
                self.used |= self.region.kind == Kind::Body;
                match end {
                    // A page break right before the end of a section does
                    // nothing where the next section starts on the page.
                    LineEnd::Page
                        if self.joined && paragraph.ends_section && at >= glyphs.len() =>
                    {
                        return Ok(());
                    }
                    LineEnd::Page | LineEnd::Column if self.region.breaks => {
                        self.decorate(band, self.y, false);
                        if end == LineEnd::Page {
                            self.next_page()?;
                        } else {
                            self.next_column()?;
                        }
                        self.continued = false;
                        band.restart(self);
                        // The paragraph's mark stays with the break: it makes
                        // no line of its own on the next page.
                        if at >= glyphs.len() && !self.settings.break_before_mark {
                            return Ok(());
                        }
                        if end == LineEnd::Page {
                            breaks += 1;
                            self.floating_objects(paragraph, glyphs, breaks)?;
                        }
                    }
                    _ => {}
                }
            }
            if done && end.1 == LineEnd::Paragraph {
                return Ok(());
            }
            if !done {
                self.decorate(band, self.y, false);
                self.next_column()?;
                self.continued = false;
                band.restart(self);
            }
        }
    }

    /// Whether only the paragraph's own space stands above it.
    fn alone(&self, style: &ParagraphStyle) -> bool {
        self.y - style.space_before.unwrap_or(0.0) <= self.body.0 + 0.01
    }

    /// Breaks the text from `at` on into lines and gives them their places
    /// below one another. Beside a floating object, and at a break that the
    /// text asks for, it stops so that what follows is planned anew.
    fn plan(&self, paragraph: &Paragraph, glyphs: &Glyphs, at: usize) -> Vec<Planned> {
        let style = &paragraph.style;
        let span = self.text_span(style);
        let mut planned = Vec::new();
        let mut y = self.y;
        let mut at = at;
        loop {
            let (mut top, mut place) = (y, span);
            let mut room = line_room(style, place.1, glyphs.is_first(at), self.settings);
            room.width += self.region.slack;
            let (mut line, mut next) = glyphs.line(at, &room);
            let mut size = self.line_size(glyphs, &line, paragraph);
            if !self.exclusions.is_empty() {
                let (free_y, spans) = self.free_spans(
                    y,
                    (size.0, size.0 - size.2, size.0 - size.2),
                    span,
                    glyphs.is_without_text(at),
                    span.1 - room.width + glyphs.word_from(at),
                );
                if free_y != y || spans[0] != span {
                    top = free_y;
                    // The text goes on past an object on the same line. The
                    // last piece is the one that the code below ends with.
                    for (index, free) in spans.iter().enumerate() {
                        place = *free;
                        room = line_room(style, place.1, glyphs.is_first(at), self.settings);
                        room.start += place.0 - span.0;
                        room.width += self.region.slack;
                        (line, next) = glyphs.line(at, &room);
                        size = self.line_size(glyphs, &line, paragraph);
                        let Some(beyond) = spans.get(index + 1) else {
                            break;
                        };
                        match line.end {
                            LineEnd::Full => {}
                            // With nothing to go past on the left, the text
                            // goes on past the object on its right.
                            LineEnd::Clear(Some(side @ Beside::Left))
                                if self.below_floats(top, top + size.0, place, Some(side))
                                    == top + size.0 => {}
                            _ => break,
                        }
                        if glyphs.breaks_word(next) {
                            // The first word is too long for the gap.
                            continue;
                        }
                        next = glyphs.past_tabs(&line, next, &room, beyond.0 - span.0);
                        planned.push(Planned {
                            line: line.clone(),
                            span: place,
                            top,
                            height: size.0,
                            least: size.0 - size.2,
                            ascent: size.1,
                            next,
                        });
                        at = next;
                    }
                }
            }
            let end = line.end;
            planned.push(Planned {
                line,
                span: place,
                top,
                height: size.0,
                least: size.0 - size.2,
                ascent: size.1,
                next,
            });
            y = top + size.0;
            if let LineEnd::Clear(side) = end {
                y = self.below_floats(top, y, place, side);
            }
            at = next;
            if !matches!(end, LineEnd::Full | LineEnd::Break | LineEnd::Clear(_)) {
                return planned;
            }
        }
    }

    /// Counts a line of the body, and puts its number in the margin where the
    /// section asks for one.
    fn number_line(&mut self, style: &ParagraphStyle, shift: f64, y: f64) {
        let counts = self.region.kind == Kind::Body && self.region.breaks && self.marks.is_none();
        let Some(numbers) = self.setup.line_numbers.filter(|_| counts) else {
            return;
        };
        if style.uncounted == Some(true) {
            return;
        }
        self.line_count += 1;
        if !self.line_count.is_multiple_of(numbers.step) {
            return;
        }
        let x = self.region.left + shift - numbers.distance;
        let segments = place_line(
            vec![self.line_number.with_text(self.line_count.to_string())],
            &LinePlace {
                x,
                anchor: TextAnchor::End,
                start: None,
                span: (0.0, x),
                origin: 0.0,
                margin: x,
                stops: &[],
                hanging: None,
                default_tab: self.settings.default_tab,
            },
        );
        for segment in segments {
            let (x, anchor, runs) = text_runs(&segment);
            let id = self.next_id();
            self.push(Node::Text {
                id: format!("docx-line-number-{id}"),
                x,
                y,
                runs,
                anchor,
                transform: IDENTITY,
                opacity: 1.0,
                stroke: Stroke::default(),
                clip_id: None,
                meta: SourceMeta {
                    kind: "line-number".into(),
                    semantic_role: "line-number".into(),
                    ..SourceMeta::default()
                },
            });
        }
    }

    /// Draws one line.
    fn place_text(&mut self, paragraph: &Paragraph, glyphs: &Glyphs, planned: &Planned) {
        let style = &paragraph.style;
        self.exact_line = matches!(style.line_spacing, Some(LineSpacing::Exact(_)));
        let runs = glyphs.runs(&planned.line);
        let (left, width) = planned.span;
        let first_indent = if planned.line.first {
            style.first_line_indent.unwrap_or(0.0)
        } else {
            0.0
        };
        let anchor = style.anchor();
        let back = glyphs.line_start(usize::from(!planned.line.first));
        // A right-to-left paragraph indents its first line from the right.
        let x = match anchor {
            TextAnchor::Start => left + first_indent + back,
            TextAnchor::Middle => left + (width + first_indent) / 2.0,
            TextAnchor::End if style.right_to_left() => left + width - first_indent,
            TextAnchor::End => left + width,
        };
        let backwards = anchor == TextAnchor::End && style.right_to_left();
        let mirrored = backwards && runs.iter().any(|run| run.text.contains(is_tab));
        let across = 2.0 * self.region.left + self.region.width;
        let (x, anchor_here, start) = if mirrored {
            // Tab stops are measured from the right.
            (across - x, TextAnchor::Start, across - left - width)
        } else {
            (x, anchor, left)
        };
        let runs = if self.settings.underlines_last_spaces {
            runs
        } else {
            without_last_underline(runs)
        };
        let mut segments = place_line(
            runs,
            &LinePlace {
                x,
                anchor: anchor_here,
                start: (!style.right_to_left()).then_some(left + first_indent + back),
                span: (start, start + width),
                origin: self.region.left,
                margin: self.region.left + self.region.width,
                stops: &style.tabs,
                // A hanging indent is also a tab stop for the first line,
                // which is how a list number's tab reaches the text column.
                hanging: (first_indent < 0.0).then(|| self.settings.hanging_stop(style, start)),
                default_tab: self.settings.default_tab,
            },
        );
        if mirrored {
            for segment in &mut segments {
                segment.mirror(across);
            }
        }
        if !matches!(
            style.justified,
            Some(Justified::AllButLast | Justified::All)
        ) && self.settings.squeezes_punctuation(None)
        {
            squeeze_into(&mut segments, width - first_indent);
        }
        if backwards || (anchor == TextAnchor::Start && !style.right_to_left()) {
            let room = width - first_indent;
            match style.justified {
                Some(Justified::AllButLast) => {
                    let last = match planned.line.end {
                        LineEnd::Full => false,
                        LineEnd::Break | LineEnd::Clear(_) => self.settings.loose_line_breaks,
                        _ => true,
                    };
                    justify(
                        &mut segments,
                        (if backwards { left } else { left + width }, backwards),
                        last,
                        self.settings.compressed_punctuation,
                    );
                }
                Some(Justified::All) if !backwards => distribute(&mut segments, room),
                None if self.settings.compresses_spaces() => {
                    let end = if backwards { left } else { left + width };
                    justify(&mut segments, (end, backwards), true, false);
                }
                _ => {}
            }
        }
        let notes = segments
            .iter()
            .flat_map(|segment| &segment.runs)
            .filter_map(|run| run.note.clone())
            .collect::<Vec<_>>();
        if style.right_to_left() {
            embed_right_to_left(&mut segments);
        }
        self.push_line_segments(
            segments,
            &paragraph.objects,
            (planned.top, planned.height, planned.ascent),
            style,
        );
        for note in notes {
            if note.kind == 'E' {
                if !self.endnotes.contains(&note) {
                    self.endnotes.push(note);
                }
            } else {
                self.take_notes(vec![note]);
            }
        }
    }

    /// The colour of text that names none.
    fn automatic_color(&self, style: &ParagraphStyle, run: &Run) -> String {
        let ground = run
            .look
            .background()
            .or_else(|| Some(style.shading.as_ref()?.as_ref()?.color.as_str()))
            .or(self.ground.as_deref());
        if let Some(ground) = ground {
            return if is_dark(ground) {
                "#FFFFFF"
            } else {
                "#000000"
            }
            .into();
        }
        self.text_color.clone().unwrap_or_else(|| "#000000".into())
    }

    fn push_line_segments(
        &mut self,
        segments: Vec<LineSegment>,
        objects: &[Object],
        (top, height, ascent): (f64, f64, f64),
        style: &ParagraphStyle,
    ) {
        let y = top + ascent;
        let id_prefix = self.region.kind.id(self.page.number);
        let meta = self.region.kind.meta();
        let stands = self.stands(style);
        // Highlights and boxes are as high as the text of the line, without
        // the room that its spacing adds, but no higher than the line.
        let (above, below) = text_reach(&segments, stands);
        let room = ((y - above).max(top), (y + below).min(top + height).max(top));
        for mut segment in segments.into_iter().flat_map(split_at_rubies) {
            if let Some((start, end, leader, paint)) = segment.leader.take() {
                self.tab_leader(&id_prefix, &meta, (start, end, y), leader, paint);
            }
            if let [run] = segment.runs.as_slice()
                && let Some(ruby) = run.ruby.clone()
            {
                let [base, reading] = ruby.segments(segment.x);
                let place = (top, height, ascent);
                self.push_line_segments(vec![base], objects, place, style);
                self.push_reading(reading, y - ruby.raise, style);
                continue;
            }
            if let [run] = segment.runs.as_slice()
                && let Some((index, _)) = run.object
            {
                if let Some(object) = objects.get(index) {
                    if let Content::Equation(equation) = &object.content {
                        self.equation(equation, (segment.x, y), style);
                        continue;
                    }
                    let lowered = if stands == Stands::Baseline {
                        -run.raised()
                    } else {
                        stands.offset(object.height, 0.0)
                    };
                    self.object(
                        object,
                        segment.x + object.effects[2],
                        y + lowered - object.height - object.effects[1],
                        None,
                    );
                }
                continue;
            }
            if segment.runs.is_empty() {
                continue;
            }
            for run in &mut segment.runs {
                if run.automatic_color {
                    run.fill = Paint::solid(self.automatic_color(style, run));
                }
            }
            let mut y = y;
            if stands != Stands::Baseline {
                let lowered = |run: &Run| {
                    let first = run.text.chars().find(|character| *character != ' ');
                    let japanese = first.is_some_and(|first| run.fonts.draws_east_asian(first));
                    run.offset(japanese, stands)
                };
                let first = lowered(&segment.runs[0]);
                for run in &mut segment.runs {
                    run.baseline_shift += first - lowered(run);
                }
                y += first;
            }
            self.run_grounds(&segment, room);
            self.emphasis_marks(&segment, &id_prefix, &meta, y);
            let mut segment = segment;
            for node in super::underline::draw_lines(&mut segment, y, &meta, || {
                format!("{id_prefix}-line-{}", self.next_id())
            }) {
                self.push(node);
            }
            if segment
                .runs
                .iter()
                .any(|run| run.look.effects.drawn.is_some())
            {
                self.push_drawn_text(&segment, &id_prefix, &meta, y);
                continue;
            }
            let (x, anchor, runs) = text_runs(&segment);
            let id = self.next_id();
            self.push(Node::Text {
                id: format!("{id_prefix}-{id}"),
                x,
                y,
                runs,
                anchor,
                transform: IDENTITY,
                opacity: 1.0,
                stroke: Stroke::default(),
                clip_id: None,
                meta: meta.clone(),
            });
        }
    }

    /// Text that has effects, each piece with the same ones by itself.
    fn push_drawn_text(
        &mut self,
        segment: &LineSegment,
        id_prefix: &str,
        meta: &SourceMeta,
        y: f64,
    ) {
        let mut x = super::text::left_edge(segment);
        for runs in segment
            .runs
            .chunk_by(|a, b| a.look.effects.drawn == b.look.effects.drawn)
        {
            let width = runs.iter().map(run_width).sum::<f64>();
            let (left, _, mut text) = text_runs(&LineSegment {
                x,
                anchor: TextAnchor::Start,
                runs: runs.to_vec(),
                leader: None,
            });
            x += width;
            let (mut stroke, mut copies) = (Stroke::default(), Vec::new());
            let mut meta = meta.clone();
            if let Some(drawn) = runs.first().and_then(|run| run.look.effects.drawn.clone()) {
                let size = runs.iter().map(|run| run.font_size).fold(0.0, f64::max);
                let place = [left, y - size * 0.9, width, size * 1.15];
                if let Some(color) = drawn.color() {
                    for run in &mut text {
                        run.fill = color.clone();
                    }
                }
                let own = text.first().map_or(Paint::None, |run| run.fill.clone());
                stroke = drawn.stroke(&own);
                copies = drawn
                    .copies
                    .iter()
                    .map(|copy| {
                        let mut text = text.clone();
                        if let Some((color, opacity)) = &copy.color {
                            for run in &mut text {
                                run.fill = Paint::Solid {
                                    color: color.clone(),
                                    opacity: *opacity,
                                };
                            }
                        }
                        let center = (
                            place[0] + place[2] * copy.center.0,
                            place[1] + place[3] * copy.center.1,
                        );
                        let transform = [
                            copy.scale.0,
                            0.0,
                            0.0,
                            copy.scale.1,
                            copy.offset.0 + center.0 * (1.0 - copy.scale.0),
                            copy.offset.1 + center.1 * (1.0 - copy.scale.1),
                        ];
                        (copy.front, text, transform)
                    })
                    .collect();
                if let Some(paint) = drawn.paint(place) {
                    for run in &mut text {
                        run.fill = paint.clone();
                    }
                }
                meta.outer_shadow.clone_from(&drawn.shadow);
                meta.glow.clone_from(&drawn.glow);
            }
            let own = (true, text, IDENTITY);
            let (front, behind): (Vec<_>, Vec<_>) = copies.into_iter().partition(|copy| copy.0);
            let at = behind.len();
            for (index, (_, runs, transform)) in
                behind.into_iter().chain([own]).chain(front).enumerate()
            {
                let id = self.next_id();
                self.push(Node::Text {
                    id: format!("{id_prefix}-{id}"),
                    x: left,
                    y,
                    runs,
                    anchor: TextAnchor::Start,
                    transform,
                    opacity: 1.0,
                    stroke: if index == at {
                        stroke.clone()
                    } else {
                        Stroke::default()
                    },
                    clip_id: None,
                    meta: if index == at {
                        meta.clone()
                    } else {
                        SourceMeta {
                            // Nobody is to read it twice.
                            actual_text: Some(String::new()),
                            ..decoration("text-effect")
                        }
                    },
                });
            }
        }
    }

    /// The reading of a `<w:ruby>`, above its text.
    fn push_reading(&mut self, mut reading: LineSegment, y: f64, style: &ParagraphStyle) {
        for run in &mut reading.runs {
            if run.automatic_color {
                run.fill = Paint::solid(self.automatic_color(style, run));
            }
        }
        let (x, anchor, runs) = text_runs(&reading);
        let id = self.next_id();
        self.push(Node::Text {
            id: format!("{}-ruby-{id}", self.region.kind.id(self.page.number)),
            x,
            y,
            runs,
            anchor,
            transform: IDENTITY,
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: None,
            meta: SourceMeta {
                kind: "ruby".into(),
                semantic_role: "reading".into(),
                ..self.region.kind.meta()
            },
        });
    }

    fn tab_leader(
        &mut self,
        id_prefix: &str,
        meta: &SourceMeta,
        (start, end, y): (f64, f64, f64),
        leader: TabLeader,
        paint: Paint,
    ) {
        let (offset, dash_array, line_cap, width) = match leader {
            TabLeader::Dot => (0.0, vec![0.01, 2.6], LineCap::Round, 0.9),
            TabLeader::Hyphen => (-2.5, vec![3.0, 2.0], LineCap::Butt, 0.6),
            _ => (1.5, Vec::new(), LineCap::Butt, 0.6),
        };
        let id = self.next_id();
        self.push(Node::Path {
            id: format!("{id_prefix}-leader-{id}"),
            d: format!(
                "M {} {} H {}",
                fmt(start + 1.0),
                fmt(y + offset),
                fmt(end - 1.0)
            ),
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint,
                width,
                line_cap,
                miter_limit: 10.0,
                dash_array,
                ..Stroke::default()
            },
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta {
                kind: "tab-leader".into(),
                ..meta.clone()
            },
        });
    }

    /// Highlights, shading and the boxes around runs, behind their text.
    fn run_grounds(&mut self, segment: &LineSegment, (top, bottom): (f64, f64)) {
        if segment
            .runs
            .iter()
            .all(|run| run.look.background().is_none() && !matches!(run.look.border, Some(Some(_))))
        {
            return;
        }
        let mut x = super::text::left_edge(segment);
        let mut grounds = Vec::<([f64; 2], Option<&str>)>::new();
        let mut boxes = Vec::<([f64; 2], Option<&BorderLine>)>::new();
        for run in &segment.runs {
            let width = run_width(run);
            let end = x + width - run.seam;
            add_stretch(&mut grounds, [x, end], run.look.background());
            add_stretch(
                &mut boxes,
                [x, end],
                run.look.border.iter().flatten().next(),
            );
            x += width;
        }
        for ([start, end], ground) in grounds {
            let Some(ground) = ground else {
                continue;
            };
            let id = self.next_id();
            self.push(Node::Path {
                id: format!("docx-highlight-{id}"),
                d: rectangle(start, top, end - start, bottom - top),
                fill_rule: "nonzero".into(),
                fill: Paint::solid(ground),
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: None,
                meta: decoration("highlight"),
            });
        }
        for ([start, end], line) in boxes {
            let Some(line) = line else {
                continue;
            };
            let edges = [(); 4].map(|()| Some(line.clone()));
            let (half, apart) = (line.width / 2.0, line.space + line.width / 2.0);
            self.push_edges(
                edges,
                [
                    start - apart,
                    top + half,
                    end - start + 2.0 * apart,
                    (bottom - top - line.width).max(0.0),
                ],
                "text-border",
                "",
            );
        }
    }

    /// `<w:em>`: 傍点, a mark at each character that is not a space.
    fn emphasis_marks(
        &mut self,
        segment: &LineSegment,
        id_prefix: &str,
        meta: &SourceMeta,
        y: f64,
    ) {
        if segment
            .runs
            .iter()
            .all(|run| !matches!(run.look.emphasis, Some(Some(_))))
        {
            return;
        }
        let mut x = super::text::left_edge(segment);
        for run in &segment.runs {
            let measure = run.measure();
            let Some(Some(emphasis)) = run.look.emphasis else {
                x += run_width(run);
                continue;
            };
            let size = run.font_size * 0.5;
            let mut text = String::new();
            let mut offsets = Vec::new();
            for character in run.text.chars() {
                let width = measure.advance(character);
                if !character.is_whitespace() && width > 0.0 {
                    text.push(emphasis.mark);
                    offsets.push(x + (width - size) / 2.0);
                }
                x += width;
            }
            if text.is_empty() {
                continue;
            }
            let mut mark = run.with_text(text).into_text_run();
            mark.font_size = size;
            mark.underline = false;
            mark.line_through = false;
            mark.target_advance = None;
            let left = offsets.first().copied().unwrap_or(x);
            mark.glyph_x_offsets = offsets;
            let id = self.next_id();
            self.push(Node::Text {
                id: format!("{id_prefix}-emphasis-{id}"),
                x: left,
                y: if emphasis.below {
                    y + run.font_size * 0.45
                } else {
                    y - run.font_size * 0.78
                },
                runs: vec![mark],
                anchor: TextAnchor::Start,
                transform: IDENTITY,
                opacity: 1.0,
                stroke: Stroke::default(),
                clip_id: None,
                meta: SourceMeta {
                    kind: "emphasis-mark".into(),
                    semantic_role: "decoration".into(),
                    ..meta.clone()
                },
            });
        }
    }

    /// The paint of a `<w:shd>`. Word prints the dots of its stripes a
    /// quarter of a point wide, counted from the corner of the page.
    pub(super) fn shade(&mut self, shading: &Shading) -> Paint {
        const DOT: f64 = 0.25;
        let Some(hatch) = &shading.hatch else {
            return Paint::solid(&shading.color);
        };
        let id = format!("docx-hatch-{}", self.next_id());
        let size = 8.0 * DOT;
        let node = |part: &str, d: String, color: &String| Node::Path {
            id: format!("{id}-{part}"),
            d,
            fill_rule: "nonzero".into(),
            fill: Paint::solid(color),
            stroke: Stroke::default(),
            transform: IDENTITY,
            clip_id: None,
            meta: decoration("hatch"),
        };
        let back = hatch
            .back
            .as_ref()
            .map(|color| node("back", rectangle(0.0, 0.0, size, size), color));
        let dots = node("dots", pattern_dots(hatch.rows, DOT), &hatch.front);
        let nodes = back.into_iter().chain([dots]).collect();
        self.page.patterns.push(TilingPatternDefinition {
            id: id.clone(),
            x: 0.0,
            y: 0.0,
            width: size,
            height: size,
            transform: IDENTITY,
            nodes,
        });
        Paint::PatternRef { id, opacity: 1.0 }
    }

    /// Draws a paragraph's shading and borders behind its text, down to
    /// `bottom` on this page. `last` says the paragraph ends here.
    fn decorate(&mut self, band: &Band<'_>, bottom: f64, last: bool) {
        if !matches!(self.region.kind, Kind::Cell { .. } | Kind::TextBox { .. }) {
            let (top, bottom) = (band.above, if last { self.y } else { bottom });
            if let Some(clips) = self.page.clips.get_mut(band.clip..) {
                bound_effects(clips, [-1e5, top, 2e5, bottom - top]);
            }
        }
        let top = band.top;
        if !band.style.decorated() || bottom <= top {
            return;
        }
        let sides = band.style.borders.sides();
        let space = |side: usize| sides[side].map_or(0.0, |(_, space)| space);
        let (left, right) = band.style.decorated_indents();
        // The space lies between the text and the line, all of which stands
        // outside of it.
        let half = |side: usize| sides[side].map_or(0.0, |(line, _)| line.extent() / 2.0);
        let x = band.left + left - space(1) - half(1);
        let end = band.left + band.width - right + space(3) + half(3);
        let top = if band.first && !band.joined.0 {
            top + half(0)
        } else {
            top
        };
        let bottom = if last && !band.joined.1 {
            bottom - half(2)
        } else {
            bottom
        };
        let (width, height) = ((end - x).max(1.0), (bottom - top).max(0.0));
        let start = self.page.nodes.len();
        if let Some(Some(shading)) = &band.style.shading {
            let id = self.next_id();
            let fill = self.shade(shading);
            self.push(Node::Path {
                id: format!("docx-paragraph-shading-{id}"),
                d: rectangle(x, top, width, height),
                fill_rule: "nonzero".into(),
                fill,
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: None,
                meta: decoration("paragraph-shading"),
            });
        }
        let line = |side: usize| sides[side].map(|(line, _)| line.clone());
        let edges = [
            line(0).filter(|_| band.first && !band.joined.0),
            line(3),
            line(2).filter(|_| last && !band.joined.1),
            line(1),
        ];
        self.push_edges(edges, [x, top, width, height], "paragraph-border", "");
        if band.first
            && band.joined.0
            && let Some((line, _)) = &band.between.0
        {
            let edges = [Some(line.clone()), None, None, None];
            let y = top + line.extent() / 2.0;
            self.push_edges(edges, [x, y, width, 0.0], "paragraph-border", "");
        }
        // Behind the text that is already laid out.
        let drawn = self.page.nodes.split_off(start);
        let count = drawn.len();
        let at = band.node.min(start);
        self.page.nodes.splice(at..at, drawn);
        // The pieces laid out so far end further on in the list.
        if let Some(marks) = &mut self.marks {
            for mark in marks.iter_mut().filter(|mark| mark.nodes >= at) {
                mark.nodes += count;
            }
        }
        for range in &mut self.upright {
            if range.start >= at {
                *range = range.start + count..range.end + count;
            }
        }
    }

    /// The top, right, bottom and left edge of a box.
    pub(super) fn push_edges(
        &mut self,
        edges: [Option<BorderLine>; 4],
        [x, y, width, height]: [f64; 4],
        kind: &str,
        source_id: &str,
    ) {
        let ends = [
            (x, y, x + width, y),
            (x + width, y, x + width, y + height),
            (x, y + height, x + width, y + height),
            (x, y, x, y + height),
        ];
        let compound = |side: usize| {
            edges[side]
                .as_ref()
                .is_some_and(|line| line.stripes().len() > 1)
        };
        // The sides that each one meets at its ends, and which way is in.
        let corners = [
            (compound(3), compound(1), 1.0),
            (compound(0), compound(2), -1.0),
            (compound(3), compound(1), -1.0),
            (compound(0), compound(2), 1.0),
        ];
        for ((edge, ends), (start, end, inward)) in edges.iter().zip(ends).zip(corners) {
            if let Some(line) = edge {
                let sign = |meets: bool| if meets { inward } else { 0.0 };
                self.stripes(ends, line, (sign(start), sign(end)), kind, source_id);
            }
        }
    }

    /// Draws a border line from one point to another.
    pub(super) fn rule(
        &mut self,
        ends: (f64, f64, f64, f64),
        line: &BorderLine,
        kind: &str,
        source_id: &str,
    ) {
        self.stripes(ends, line, (0.0, 0.0), kind, source_id);
    }

    /// Draws a border line whose parts, where it is one of several, meet
    /// those of the lines at its ends: the further in, by `corners`, the
    /// shorter.
    fn stripes(
        &mut self,
        (x1, y1, x2, y2): (f64, f64, f64, f64),
        line: &BorderLine,
        corners: (f64, f64),
        kind: &str,
        source_id: &str,
    ) {
        let straight = |x1: f64, y1: f64, x2: f64, y2: f64| {
            if (y1 - y2).abs() < 1e-9 {
                format!("M {} {} H {}", fmt(x1), fmt(y1), fmt(x2))
            } else if (x1 - x2).abs() < 1e-9 {
                format!("M {} {} V {}", fmt(x1), fmt(y1), fmt(y2))
            } else {
                format!("M {} {} L {} {}", fmt(x1), fmt(y1), fmt(x2), fmt(y2))
            }
        };
        // One path for the lines of each width.
        let mut paths = Vec::<(f64, String)>::new();
        let length = (x2 - x1).hypot(y2 - y1).max(1e-9);
        let along = ((x2 - x1) / length, (y2 - y1) / length);
        // To the right of an upright line, or below any other.
        let across = if (x1 - x2).abs() < 1e-9 {
            (1.0, 0.0)
        } else {
            (-along.1, along.0)
        };
        let mut offset = -line.extent() / 2.0;
        if line.waves {
            // Up and down at half a right angle, twice for `doubleWave`.
            let point = |far: f64, aside: f64| {
                format!(
                    "{} {}",
                    fmt(x1 + along.0 * far + across.0 * aside),
                    fmt(y1 + along.1 * far + across.1 * aside)
                )
            };
            let mut d = String::new();
            let mut top = offset;
            while top + BorderLine::WAVE < line.extent() / 2.0 + 0.01 {
                let (mut far, mut low) = (0.0, true);
                let _ = write!(d, "M{}", point(far, top + BorderLine::WAVE));
                while far < length && d.len() < MOST_WAVES {
                    let step = (length - far).min(BorderLine::WAVE);
                    far += step;
                    let aside = if low { BorderLine::WAVE - step } else { step };
                    let _ = write!(d, "L{}", point(far, top + aside));
                    low = !low;
                }
                top += BorderLine::WAVE / 2.0;
            }
            paths.push((0.5, d));
        }
        for (index, width) in line.stripes().into_iter().enumerate() {
            if index % 2 == 0 && !line.waves {
                let middle = offset + width / 2.0;
                let (start, end) = (middle * corners.0, middle * corners.1);
                let d = straight(
                    x1 + across.0 * middle + along.0 * start,
                    y1 + across.1 * middle + along.1 * start,
                    x2 + across.0 * middle - along.0 * end,
                    y2 + across.1 * middle - along.1 * end,
                );
                match paths
                    .iter_mut()
                    .find(|(known, _)| (known - width).abs() < 1e-9)
                {
                    Some((_, path)) => {
                        path.push(' ');
                        path.push_str(&d);
                    }
                    None => paths.push((width, d)),
                }
            }
            offset += width;
        }
        let dashes = line.dashes();
        for (width, d) in paths {
            let id = self.next_id();
            self.push(Node::Path {
                id: format!("docx-{kind}-{id}"),
                d,
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                stroke: Stroke {
                    paint: Paint::solid(&line.color),
                    width,
                    line_cap: if dashes.is_empty() {
                        LineCap::Square
                    } else {
                        LineCap::Butt
                    },
                    miter_limit: 10.0,
                    dash_array: dashes.clone(),
                    ..Stroke::default()
                },
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta {
                    kind: kind.into(),
                    source_id: source_id.into(),
                    semantic_role: "cell-border".into(),
                    ..SourceMeta::default()
                },
            });
        }
    }

    // Pictures, charts and shapes.

    /// A text box that is as large as its text, where the file gives it
    /// another size. Word measures it anew.
    fn fitted_to_text(&mut self, object: &Object) -> Option<Object> {
        let Content::Drawing(drawing) = &object.content else {
            return None;
        };
        let [text] = drawing.boxes.as_slice() else {
            return None;
        };
        let (index, mut place) = drawing.nodes.iter().enumerate().find_map(|(index, node)| {
            let (place, matrix) = TextBoxPlace::of(node)?;
            (place.fits_text && !place.upright && matrix[..4] == IDENTITY[..4])
                .then_some((index, place))
        })?;
        let [_, _, width, height] = place.frame;
        let insets = place.insets;
        let mut room = (width - insets[0] - insets[2]).max(6.0);
        if place.no_wrap {
            room = text
                .blocks
                .iter()
                .map(|block| match block {
                    Block::Paragraph(paragraph) => self.natural_width(paragraph) + 0.1,
                    _ => room,
                })
                .fold(0.0, f64::max);
        }
        let region = Region {
            left: 0.0,
            width: room,
            kind: self.region.kind.text_box(),
            breaks: false,
            cuts: Vec::new(),
            downward: place.upright,
            slack: 0.0,
        };
        let counters = self.save_counters();
        let buffer = self.capture(region, |layout| layout.blocks(&text.blocks));
        self.restore_counters(counters);
        let size = (
            room + insets[0] + insets[2],
            buffer.ok()?.height + insets[1] + insets[3],
        );
        let more = (size.0 - width, size.1 - height);
        if more.0.abs() < 1.0 && more.1.abs() < 1.0 {
            return None;
        }
        place.frame[2] = size.0;
        place.frame[3] = size.1;
        let mut object = object.clone();
        object.width += more.0;
        object.height += more.1;
        if let Content::Drawing(drawing) = &mut object.content {
            place.mark(&mut drawing.nodes[index]);
            let outline = rectangle(0.0, 0.0, width, height);
            for node in &mut drawing.nodes {
                if let Node::Path { d, .. } = node
                    && *d == outline
                {
                    *d = rectangle(0.0, 0.0, size.0, size.1);
                }
            }
        }
        Some(object)
    }

    /// Draws what hangs on a paragraph after as many page breaks in it.
    fn floating_objects(
        &mut self,
        paragraph: &Paragraph,
        glyphs: &Glyphs,
        breaks: usize,
    ) -> Result<()> {
        // With no text after the break, it stays on the page before.
        let part = |anchor: &Anchor| {
            let text = || paragraph.runs.iter().flat_map(|run| run.text.chars());
            let mut left = anchor.after.1;
            if left == 0 || !self.region.breaks {
                return 0;
            }
            let mut rest = text().skip_while(|character| {
                left -= usize::from(*character == PAGE_BREAK);
                left > 0
            });
            rest.next();
            rest.next().map_or(0, |_| anchor.after.1)
        };
        let here = paragraph
            .floating
            .iter()
            .filter(|(anchor, _)| part(anchor) == breaks)
            .collect::<Vec<_>>();
        for behind in [true, false] {
            for (anchor, object) in here.iter().filter(|(anchor, _)| anchor.behind == behind) {
                // Beside the character that it comes after.
                let along = glyphs.along((self.in_line.0 + anchor.after.0).saturating_sub(1));
                self.floating_object(anchor, object, along)?;
            }
        }
        Ok(())
    }

    /// `along` is how far into its line it is, for a vertical section.
    fn floating_object(&mut self, anchor: &Anchor, object: &Object, along: f64) -> Result<()> {
        let fitted = self.fitted_to_text(object);
        let object = fitted.as_ref().unwrap_or(object);
        let vertical = self.physical.vertical() && self.region.kind == Kind::Body;
        let size = (object.width, object.height);
        let (x, y) = if vertical {
            let setup = self.physical.clone();
            let line = match anchor.vertical.relative.as_str() {
                "line" => setup.margin_top + along,
                _ => setup.margin_top,
            };
            let (x, y) = self.float_place(anchor, size, object.effects, &setup, line);
            // Across the page, it counts from the side of its paragraph
            // where the lines start, or from the far side of its line.
            let start = setup.width - self.y;
            match anchor.horizontal.relative.as_str() {
                _ if anchor.horizontal.align.is_some() => (x, y),
                "column" | "" => (start + anchor.horizontal.offset, y),
                "character" => {
                    let line = start - self.in_line.1 - size.0;
                    (line + anchor.horizontal.offset, y)
                }
                _ => (x, y),
            }
        } else {
            let setup = self.setup.clone();
            self.float_place(anchor, size, object.effects, &setup, self.y)
        };
        if !matches!(anchor.vertical.relative.as_str(), "page" | "margin") {
            self.reach = self.reach.max(y + size.1);
        }
        let start = self.page.nodes.len();
        self.object(object, x, y, Some(anchor));
        if matches!(anchor.vertical.relative.as_str(), "page" | "margin")
            && self.physical.vertical_align > 0.0
        {
            self.on_page.extend(
                self.page.nodes[start..]
                    .iter()
                    .map(|node| node_id(node).to_owned()),
            );
        }
        let layer = (anchor.behind, anchor.level);
        self.layers.extend(
            self.page.nodes[start..]
                .iter()
                .map(|node| (node_id(node).to_owned(), layer)),
        );
        self.used |= self.region.kind == Kind::Body;
        if vertical {
            self.keep_upright(start);
            return Ok(());
        }
        if anchor.wrap != Wrap::None {
            let [top, left, bottom, right] = anchor.distance;
            self.exclude(
                [x - left, y - top, x + size.0 + right, y + size.1 + bottom],
                anchor.wrap,
            );
            self.keeps_away(left, right);
            self.follow_outline(&anchor.outline, [x, y, size.0, size.1]);
            self.tell_text_before(
                &anchor.vertical,
                std::ptr::from_ref(&anchor.vertical) as usize,
            );
        }
        Ok(())
    }

    /// Remembers the last room kept free for the text above the paragraph
    /// that the object hangs on, if that text stands in it.
    /// `key` is where the object is in memory: the document stays there from
    /// one try to the next.
    pub(super) fn tell_text_before(&mut self, place: &Position, key: usize) {
        if self.region.kind == Kind::Body && place.is_fixed() {
            self.counts.stands.push((key, self.page.number));
        }
        let Some(exclusion) = self.exclusions.last() else {
            return;
        };
        if matches!(self.region.kind, Kind::Story { .. }) && exclusion.top < self.y - 0.5 {
            self.story_ahead.push(Exclusion {
                ahead: true,
                ..exclusion.clone()
            });
        }
        if self.region.kind == Kind::Body
            && place.is_fixed()
            && exclusion.bottom > self.column_top
            && (exclusion.top < self.y - 0.5 && self.y > self.column_top || self.column > 0)
        {
            let exclusion = Exclusion {
                ahead: true,
                ..exclusion.clone()
            };
            self.counts.ahead.push((self.page.number, exclusion));
            self.counts.ahead_of.push(key);
        }
    }

    pub(super) fn exclude(&mut self, [left, top, right, bottom]: [f64; 4], wrap: Wrap) {
        self.exclusions.push(Exclusion {
            left,
            top,
            right,
            bottom,
            wrap,
            away: (0.0, 0.0),
            table: false,
            frame: false,
            outline: Vec::new(),
            ahead: false,
        });
    }

    /// How much of the last room kept free is only distance to the text.
    pub(super) fn keeps_away(&mut self, left: f64, right: f64) {
        if let Some(exclusion) = self.exclusions.last_mut() {
            exclusion.away = (left, right);
        }
    }

    /// Lets the text follow the outline of what stands at
    /// `[left, top, width, height]`, from above and below without distance.
    fn follow_outline(&mut self, outline: &[(f64, f64)], [x, y, width, height]: [f64; 4]) {
        let Some(exclusion) = self.exclusions.last_mut().filter(|_| !outline.is_empty()) else {
            return;
        };
        exclusion.outline = outline
            .iter()
            .map(|(across, down)| (x + across * width, y + down * height))
            .collect();
        let range = |value: fn(&(f64, f64)) -> f64| {
            let values = || exclusion.outline.iter().map(value);
            (
                values().fold(f64::INFINITY, f64::min),
                values().fold(f64::NEG_INFINITY, f64::max),
            )
        };
        let ((left, right), (top, bottom)) = (range(|point| point.0), range(|point| point.1));
        exclusion.left = left - exclusion.away.0;
        exclusion.right = right + exclusion.away.1;
        (exclusion.top, exclusion.bottom) = (top, bottom);
    }

    /// The same for a floating table, which has text on both sides.
    pub(super) fn exclude_table(&mut self, room: [f64; 4]) {
        self.exclude(room, Wrap::Square(Side::Both));
        if let Some(exclusion) = self.exclusions.last_mut() {
            exclusion.table = true;
        }
    }

    /// Where the floating tables between `top` and `bottom` end at the right.
    pub(super) fn tables_between(&self, top: f64, bottom: f64) -> impl Iterator<Item = f64> {
        self.exclusions
            .iter()
            .filter(move |other| {
                other.table && !other.ahead && other.top < bottom - 1.0 && other.bottom > top + 1.0
            })
            .map(|other| other.right)
    }

    /// Where a table in the text starts that would stand over
    /// `[left, top, right, bottom]`: below what the text goes round there.
    pub(super) fn clear_of(&self, [left, top, right, bottom]: [f64; 4]) -> f64 {
        let mut y = top;
        while let Some(exclusion) = self.exclusions.iter().find(|other| {
            other.left + other.away.0 < right - 0.01
                && other.right - other.away.1 > left + 0.01
                && other.top < bottom - top + y - 0.01
                && other.bottom > y + 0.01
        }) {
            y = exclusion.bottom;
        }
        y
    }

    /// How far down a table over `[left, top, right, bottom]` has to go to
    /// stand on no other floating table.
    pub(super) fn below_tables(&self, [left, top, right, bottom]: [f64; 4]) -> f64 {
        let mut down = 0.0;
        while let Some(exclusion) = self.exclusions.iter().find(|other| {
            other.table
                && !other.ahead
                && other.left < right
                && other.right > left
                && other.top < bottom + down
                && other.bottom > top + down + 0.01
        }) {
            down = exclusion.bottom - top;
        }
        down
    }

    /// Where a floating object stands on the page of `setup`. In a cell or a
    /// text box, everything is measured from that box.
    pub(super) fn float_place(
        &self,
        anchor: &Anchor,
        (width, height): (f64, f64),
        // What its effects add above, below, before and after it.
        effects: [f64; 4],
        setup: &PageSetup,
        paragraph: f64,
    ) -> (f64, f64) {
        let boxed = matches!(self.region.kind, Kind::Cell { .. } | Kind::TextBox { .. });
        let column = (self.region.left, self.region.width);
        let horizontal = match anchor.horizontal.relative.as_str() {
            _ if boxed => column,
            "page" => (0.0, setup.width),
            "margin" => (setup.margin_left, setup.text_width()),
            "leftMargin" => (0.0, setup.margin_left),
            "insideMargin" if !self.on_even_sheet() => (0.0, setup.margin_left),
            "outsideMargin" if self.on_even_sheet() => (0.0, setup.margin_left),
            "rightMargin" | "insideMargin" | "outsideMargin" => {
                (setup.width - setup.margin_right, setup.margin_right)
            }
            _ if self.physical.vertical() => (setup.margin_left, setup.text_width()),
            _ => column,
        };
        let vertical = match anchor.vertical.relative.as_str() {
            "page" if !boxed => (0.0, setup.height),
            "margin" if !boxed => (
                setup.margin_top,
                setup.height - setup.margin_top - setup.margin_bottom,
            ),
            "topMargin" | "insideMargin" if !boxed => (0.0, setup.margin_top),
            "bottomMargin" | "outsideMargin" if !boxed => {
                (setup.height - setup.margin_bottom, setup.margin_bottom)
            }
            "page" | "margin" => (0.0, 0.0),
            _ => (paragraph, 0.0),
        };
        // At the inner edge of the page, it stands halfway to the header or
        // the footer. Word knows no inner side of a paragraph.
        let inner = match (
            anchor.vertical.relative.as_str(),
            anchor.vertical.align.as_deref(),
        ) {
            ("page", Some("inside" | "outside")) if !boxed => {
                (setup.header / 2.0, setup.footer / 2.0)
            }
            _ => (0.0, 0.0),
        };
        let even = self.on_even_sheet();
        let place = |position: &Position,
                     (from, extent): (f64, f64),
                     size: f64,
                     (near, far): (f64, f64),
                     even: bool| match position
            .align
            .as_deref()
            .map(|align| on_sheet(align, even))
        {
            Some("center") => from + (extent - size + near - far) / 2.0,
            Some("right" | "bottom") => from + extent - size - far,
            Some(_) => from + near,
            None => {
                from + position
                    .share
                    .map_or(position.offset, |share| share * extent + near)
            }
        };
        let [above, below, before, after] = effects;
        // What is turned on its side is aligned by the room that it then
        // takes, though an offset is still that of its upright box.
        let wider = if anchor.on_its_side {
            (height - width) / 2.0
        } else {
            0.0
        };
        let x = if anchor.horizontal.align.is_some() {
            let taken = width + 2.0 * wider;
            wider + place(&anchor.horizontal, horizontal, taken, (before, after), even)
        } else {
            place(&anchor.horizontal, horizontal, width, (before, after), even)
        };
        let sides = (above + inner.0, below + inner.1);
        let mut y = match anchor.vertical.align.as_deref() {
            Some("inside" | "outside") if vertical.1 == 0.0 => vertical.0,
            _ => place(&anchor.vertical, vertical, height, sides, even),
        };
        // It does not stand out of its cell at the top.
        if boxed && vertical == (0.0, 0.0) && anchor.vertical.align.is_some() {
            y = y.max(0.0);
        }
        // Word keeps what hangs on a paragraph on the page, unless it lies
        // over or under the text.
        if !boxed
            && anchor.wrap != Wrap::None
            && matches!(anchor.vertical.relative.as_str(), "paragraph" | "line" | "")
            && y + height > setup.height
        {
            y = (setup.height - height).max(y.min(0.0));
        }
        (
            x.clamp(-MAX_PAGE_POINTS, MAX_PAGE_POINTS),
            y.clamp(-MAX_PAGE_POINTS, MAX_PAGE_POINTS),
        )
    }

    /// Draws a horizontal line on the line whose baseline is at `y`.
    fn horizontal_line(&mut self, rule: &Rule, y: f64) {
        let (left, room) = (self.region.left, self.region.width);
        let whole = if self.region.kind == Kind::Body {
            room
        } else {
            // Word measures it by the page's text even in a cell.
            self.setup.text_width()
        };
        let width = match rule.length {
            Ok(share) => whole * share,
            Err(width) => width,
        };
        let spare = (room - width).max(0.0);
        let x = left
            + match rule.align {
                TextAnchor::Start => 0.0,
                TextAnchor::Middle => spare / 2.0,
                TextAnchor::End => spare,
            };
        let top = y - 2.6 - rule.thickness;
        let mut parts = vec![([x, top, width, rule.thickness], rule.color.clone())];
        if rule.shaded {
            let edge = 0.24f64.min(rule.thickness / 2.0);
            let light = "#E3E3E3".to_owned();
            let bottom = top + rule.thickness - edge;
            parts.push(([x, bottom, width, edge], light.clone()));
            parts.push(([x + width - edge, top, edge, rule.thickness], light));
        }
        for ([x, y, width, height], color) in parts {
            let id = self.next_id();
            self.push(Node::Path {
                id: format!("docx-rule-{id}"),
                d: rectangle(x, y, width, height),
                fill_rule: "nonzero".into(),
                fill: Paint::solid(color),
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: None,
                meta: decoration("horizontal-rule"),
            });
        }
    }

    /// Draws a piece of an equation that starts at (`x`, `y`) on the baseline.
    fn equation(&mut self, equation: &Equation, (x, y): (f64, f64), style: &ParagraphStyle) {
        let kind = &self.region.kind;
        let (prefix, meta) = (kind.id(self.page.number), kind.meta());
        let meta = SourceMeta {
            kind: "equation".into(),
            ..meta
        };
        let mut nodes = Vec::new();
        for ink in &equation.inks {
            let id = format!("{prefix}-equation-{}", self.next_id());
            let paint = |run: &Run| {
                if run.automatic_color {
                    Paint::solid(self.automatic_color(style, run))
                } else {
                    run.fill.clone()
                }
            };
            nodes.push(match ink {
                Ink::Text {
                    y: below,
                    stretch,
                    runs,
                } => {
                    let baseline = y + below;
                    let runs = runs
                        .iter()
                        .map(|(run, places)| {
                            let fill = paint(run);
                            let mut text = run.clone().into_text_run();
                            text.fill = fill;
                            text.glyph_x_offsets = places.iter().map(|place| x + place).collect();
                            text
                        })
                        .collect::<Vec<_>>();
                    // A tall bracket is a usual one pulled up and down from
                    // its middle.
                    let middle = baseline - 0.275 * runs.first().map_or(0.0, |run| run.font_size);
                    Node::Text {
                        id,
                        x: runs
                            .first()
                            .and_then(|run| run.glyph_x_offsets.first())
                            .copied()
                            .unwrap_or(x),
                        y: baseline,
                        runs,
                        anchor: TextAnchor::Start,
                        transform: if (stretch - 1.0).abs() < 1e-9 {
                            IDENTITY
                        } else {
                            [1.0, 0.0, 0.0, *stretch, 0.0, middle * (1.0 - stretch)]
                        },
                        opacity: 1.0,
                        stroke: Stroke::default(),
                        clip_id: None,
                        meta: meta.clone(),
                    }
                }
                Ink::Sign {
                    x: along,
                    y: below,
                    centred,
                    run,
                } => {
                    let fill = paint(run);
                    let mut text = run.clone().into_text_run();
                    text.fill = fill;
                    Node::Text {
                        id,
                        x: x + along,
                        y: y + below,
                        runs: vec![text],
                        anchor: if *centred {
                            TextAnchor::Middle
                        } else {
                            TextAnchor::Start
                        },
                        transform: IDENTITY,
                        opacity: 1.0,
                        stroke: Stroke::default(),
                        clip_id: None,
                        meta: meta.clone(),
                    }
                }
                Ink::Shape { points, run } => Node::Path {
                    id,
                    d: outline(points, x, y),
                    fill_rule: "nonzero".into(),
                    fill: paint(run),
                    stroke: Stroke::default(),
                    transform: IDENTITY,
                    clip_id: None,
                    meta: meta.clone(),
                },
            });
        }
        if nodes.len() < 2 {
            self.page.nodes.extend(nodes);
            return;
        }
        let id = format!("{prefix}-equation-{}", self.next_id());
        self.push(Node::Group {
            id,
            nodes,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta {
                alt_text: equation.reading.clone(),
                ..meta
            },
        });
    }

    /// The box of a form, in the room of a character as wide as its line is
    /// tall. A cross ticks it.
    fn check_box(&mut self, ticked: bool, x: f64, y: f64, size: f64) {
        let (left, top) = (x + 1.0, y + 1.0);
        let side = (size - 2.5).max(1.0);
        let mut d = rectangle(left, top, side, side);
        if ticked {
            let (right, bottom) = (left + side, top + side);
            for (from, to) in [(left, right), (right, left)] {
                d.push_str(&format!("M{from:.4} {top:.4}L{to:.4} {bottom:.4}"));
            }
        }
        let id = self.next_id();
        self.push(Node::Path {
            id: format!("docx-check-box-{id}"),
            d,
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint: Paint::solid("#000000"),
                width: 0.75,
                ..Stroke::default()
            },
            transform: IDENTITY,
            clip_id: None,
            meta: decoration("check-box"),
        });
    }

    /// Draws an object with its top left corner at (`x`, `y`).
    fn object(&mut self, object: &Object, x: f64, y: f64, anchor: Option<&Anchor>) {
        let vertical = self.physical.vertical()
            && anchor.is_none()
            && self.region.kind == Kind::Body
            && self.marks.is_none();
        let start = self.page.nodes.len();
        let (x, y) = if vertical {
            // The line is a column, and the picture stands upright in it.
            (
                self.physical.width - y - object.height,
                x + (object.width - object.height).min(0.0),
            )
        } else {
            (x, y)
        };
        let counter = self.next_id();
        match &object.content {
            Content::Chart(chart) => {
                self.page.nodes.extend(crate::ooxml::chart::render_chart(
                    chart,
                    x,
                    y,
                    object.width,
                    object.height,
                    &format!("docx-chart-{counter}"),
                ));
            }
            Content::Picture(href) => {
                let (id, kind) =
                    self.region
                        .kind
                        .picture(self.page.number, counter, anchor.is_some());
                self.push(Node::Image {
                    id,
                    href: href.clone(),
                    x,
                    y,
                    width: object.width,
                    height: object.height,
                    transform: IDENTITY,
                    opacity: 1.0,
                    clip_id: None,
                    meta: SourceMeta {
                        kind,
                        alt_text: object.alt_text.clone(),
                        ..SourceMeta::default()
                    },
                });
                if anchor.is_none() && (self.exact_line || self.past_cell(x, object.width)) {
                    self.cut_effects(start, self.page.clips.len(), true, true);
                }
            }
            Content::Drawing(drawing) => {
                let clips = self.page.clips.len();
                self.drawing(drawing, &object.alt_text, x, y);
                if anchor.is_none() {
                    let whole =
                        drawing.is_picture && (self.exact_line || self.past_cell(x, object.width));
                    self.cut_effects(start, clips, drawing.is_picture, whole);
                }
            }
            Content::Rule(rule) => self.horizontal_line(rule, y + object.height),
            Content::CheckBox(ticked) => self.check_box(*ticked, x, y, object.width),
            // Drawn with the text of its line.
            Content::Equation(_) => {}
        }
        if vertical {
            self.keep_upright(start);
        }
    }

    /// Whether something in the text of a cell or a text box goes past its
    /// sides. Word cuts it there.
    pub(super) fn past_cell(&self, x: f64, width: f64) -> bool {
        let (left, right) = (self.region.left, self.region.left + self.region.width);
        matches!(self.region.kind, Kind::Cell { .. } | Kind::TextBox { .. })
            && (x < left - 0.5 || x + width > right + 0.5)
    }

    /// Runs `draw`, and cuts what it draws at the edges of the cell.
    pub(super) fn cut_at_cell(&mut self, draw: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.node_counter += 1;
        let id = format!("{TABLE_CLIP}{}", self.node_counter);
        self.page.clips.push(everything(id.clone()));
        let nodes = self.page.nodes.len();
        draw(self)?;
        for node in self.page.nodes.iter_mut().skip(nodes) {
            let (Node::Path { clip_id, .. }
            | Node::Image { clip_id, .. }
            | Node::Group { clip_id, .. }
            | Node::Text { clip_id, .. }) = node;
            clip_id.get_or_insert_with(|| id.clone());
        }
        Ok(())
    }

    /// What an effect or a border adds around a picture in the text shows no further than
    /// the picture's paragraph reaches, or its cell or text box. How far that
    /// is gets known later: see [`bound_effects`]. The `whole` picture is cut
    /// so in a line that is not as tall as it.
    fn cut_effects(&mut self, nodes: usize, clips: usize, picture: bool, whole: bool) {
        let mut name = None;
        for index in nodes..self.page.nodes.len() {
            let (Node::Path { clip_id, meta, .. }
            | Node::Image { clip_id, meta, .. }
            | Node::Group { clip_id, meta, .. }) = &mut self.page.nodes[index]
            else {
                continue;
            };
            let border = picture && meta.kind == "vector";
            if !whole
                && !border
                && meta.outer_shadow.is_none()
                && meta.glow.is_none()
                && meta.kind != "reflection"
            {
                continue;
            }
            let own = clip_id.take();
            let id = name
                .get_or_insert_with(|| {
                    self.node_counter += 1;
                    format!("{EFFECT_CLIP}{}", self.node_counter)
                })
                .clone();
            let outermost = own.as_ref().and_then(|own| {
                let mut at = self.page.clips[clips..]
                    .iter()
                    .position(|clip| clip.id == *own)?;
                // A chain of clips is never longer than their number.
                for _ in clips..self.page.clips.len() {
                    let Some(parent) = &self.page.clips[clips + at].parent_id else {
                        break;
                    };
                    at = self.page.clips[clips..]
                        .iter()
                        .position(|clip| clip.id == *parent)?;
                }
                Some(clips + at)
            });
            if let Some(outermost) = outermost {
                if self.page.clips[outermost].parent_id.is_none() {
                    self.page.clips[outermost].parent_id = Some(id);
                }
                *clip_id = own;
            } else {
                *clip_id = own.or(Some(id));
            }
        }
        if let Some(id) = name {
            self.page.clips.push(everything(id));
        }
    }

    fn drawing(&mut self, drawing: &Drawing, alt_text: &str, x: f64, y: f64) {
        let mut drawing = drawing.clone();
        drawing.shift(x, y);
        let mut unnamed = !alt_text.is_empty();
        let start = self.page.nodes.len();
        for mut node in std::mem::take(&mut drawing.nodes) {
            if let Some((place, matrix)) = TextBoxPlace::of(&node) {
                self.name_text_box(start, &place, matrix);
                if let Some(text) = drawing.boxes.get(place.index) {
                    self.text_box(&text.blocks, &place, matrix);
                }
                continue;
            }
            if let Node::Path { meta, .. } | Node::Image { meta, .. } = &mut node
                && std::mem::take(&mut unnamed)
                && meta.alt_text.is_empty()
            {
                meta.alt_text = alt_text.to_owned();
            }
            rename(&mut node);
            self.push(node);
        }
        self.page.clips.append(&mut drawing.clips);
        self.page.masks.append(&mut drawing.masks);
        self.page.patterns.append(&mut drawing.patterns);
    }

    /// Marks the outline of a shape that holds text, among the nodes from
    /// `start` on, as that of a text box. One without fill and line gets an
    /// outline that does not show.
    fn name_text_box(&mut self, start: usize, place: &TextBoxPlace, matrix: Matrix) {
        let id = format!("docx-floating-text-box-{}", self.next_id());
        let outline = self.page.nodes[start..]
            .iter_mut()
            .rev()
            .find_map(|node| match node {
                Node::Path { id, meta, .. } => Some((id, meta)),
                _ => None,
            })
            .filter(|(_, meta)| meta.kind != "floating-text-box");
        if let Some((node_id, meta)) = outline {
            *node_id = id;
            meta.kind = "floating-text-box".into();
            meta.semantic_role = "text-box".into();
            return;
        }
        let [left, top, width, height] = place.frame;
        self.push(Node::Path {
            id,
            d: rectangle(left, top, width, height),
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke::default(),
            transform: matrix,
            clip_id: None,
            meta: SourceMeta {
                kind: "floating-text-box".into(),
                semantic_role: "text-box".into(),
                ..SourceMeta::default()
            },
        });
    }

    /// Sets the text of a shape. Text that is taller than the shape goes on
    /// past it, as in Word, rather than disappear.
    fn text_box(&mut self, blocks: &[Block], place: &TextBoxPlace, matrix: Matrix) {
        let [left, top, width, height] = place.frame;
        let [inset_left, inset_top, inset_right, inset_bottom] = place.insets;
        let room = (width - inset_left - inset_right).max(6.0);
        let mut along = room;
        let mut start = 0.0;
        let mut widest = 0.0f64;
        if place.no_wrap || place.stretched {
            for block in blocks {
                let Block::Paragraph(paragraph) = block else {
                    continue;
                };
                let natural = self.natural_width(paragraph) + 0.1;
                widest = widest.max(natural);
                if natural > along {
                    along = natural;
                    start = match paragraph.style.anchor() {
                        TextAnchor::Start => 0.0,
                        TextAnchor::Middle => (room - along) / 2.0,
                        TextAnchor::End => room - along,
                    };
                }
            }
        }
        let region = Region {
            left: 0.0,
            width: along,
            kind: self.region.kind.text_box(),
            breaks: false,
            cuts: Vec::new(),
            downward: place.upright,
            slack: 0.0,
        };
        let color = std::mem::replace(&mut self.text_color, place.color.clone());
        let ground = self.ground.take();
        let buffer = self.capture(region, |layout| layout.blocks(blocks));
        self.text_color = color;
        self.ground = ground;
        let Ok(mut buffer) = buffer else {
            return;
        };
        if place.stretched {
            let box_height = if place.fits_text {
                buffer.height
            } else {
                height - inset_top - inset_bottom
            };
            let room = [left + inset_left, top + inset_top, room, box_height];
            self.stretched_text(buffer, room, widest, place.no_wrap, matrix);
            return;
        }
        let (cut, below) = if place.fits_text {
            (0.0, Vec::new())
        } else {
            buffer.keep_above(height - inset_top)
        };
        // Lines below the box are not seen, but still found and read out.
        let below = (!below.is_empty()).then(|| {
            let id = format!("docx-below-box-{}", self.next_id());
            buffer.nodes.push(Node::Group {
                id: format!("{id}-group"),
                nodes: below,
                transform: IDENTITY,
                opacity: 1.0,
                clip_id: Some(id.clone()),
                meta: SourceMeta::default(),
            });
            id
        });
        let free = (height - inset_top - inset_bottom - buffer.height).max(0.0);
        let offset = match place.anchor.as_str() {
            "ctr" => free / 2.0,
            "b" => free,
            _ => 0.0,
        };
        // Notes cannot hang on a text box.
        buffer.notes.clear();
        buffer.shift(left + inset_left + start, top + inset_top + offset);
        bound_effects(
            &mut buffer.clips,
            [
                left + inset_left,
                top + inset_top,
                width - inset_left - inset_right,
                height - inset_top - inset_bottom,
            ],
        );
        if let Some(id) = below {
            buffer.clips.push(ClipPath {
                id,
                d: rectangle(left, top, width, height),
                transform: IDENTITY,
                fill_rule: "nonzero".into(),
                parent_id: None,
                additional_paths: Vec::new(),
            });
        }
        if matrix[..4] == IDENTITY[..4] && !place.upright {
            if cut > 2.0 {
                // A line that is not wrapped goes on past the sides.
                let aside = if place.no_wrap { MAX_PAGE_POINTS } else { 0.0 };
                let frame = [
                    left + matrix[4] - aside,
                    top + matrix[5],
                    width + 2.0 * aside,
                    height,
                ];
                self.place_clipped(buffer, (matrix[4], matrix[5]), frame);
            } else {
                self.place(buffer, matrix[4], matrix[5]);
            }
        } else {
            self.place_turned(buffer, matrix, place.upright);
        }
    }

    /// WordArt: what is seen of the letters fills the box.
    fn stretched_text(
        &mut self,
        mut buffer: Buffer,
        [left, top, width, height]: [f64; 4],
        wide: f64,
        own_width: bool,
        matrix: Matrix,
    ) {
        buffer.notes.clear();
        let (mut ink, mut start) = ((f64::INFINITY, f64::NEG_INFINITY), f64::INFINITY);
        for node in &buffer.nodes {
            let Node::Text {
                x, y, runs, anchor, ..
            } = node
            else {
                continue;
            };
            start = start.min(match anchor {
                TextAnchor::Start => *x,
                TextAnchor::Middle => x - wide / 2.0,
                TextAnchor::End => x - wide,
            });
            for run in runs {
                let any = |letters: &dyn Fn(char) -> bool| run.text.chars().any(letters);
                let over = if any(&|letter| !"acegmnopqrsuvwxyz.,-_ ".contains(letter)) {
                    0.72
                } else {
                    0.52
                };
                let under = if any(&|letter| "gjpqy,;Q_()[]{}".contains(letter)) {
                    0.21
                } else {
                    0.0
                };
                ink.0 = ink.0.min(y - run.font_size * over);
                ink.1 = ink.1.max(y + run.font_size * under);
            }
        }

        if !(ink.1 > ink.0 && wide > 0.0 && width > 0.0 && height > 0.0) {
            self.place_turned(buffer, matrix, false);
            return;
        }
        let across = if own_width { 1.0 } else { width / wide };
        let down = height / (ink.1 - ink.0);
        let left = if own_width {
            left + (width - wide) / 2.0
        } else {
            left
        };
        // Lines and shadows stay as they are.
        let size = (across * down).sqrt();
        for node in &mut buffer.nodes {
            if let Node::Text { stroke, meta, .. } = node {
                stroke.width /= size;
                if let Some(shadow) = &mut meta.outer_shadow {
                    shadow.distance /= size;
                    shadow.blur_radius /= size;
                }
                if let Some(glow) = &mut meta.glow {
                    glow.radius /= size;
                }
            }
        }
        let stretch = [
            across,
            0.0,
            0.0,
            down,
            left - start * across,
            top - ink.0 * down,
        ];
        self.place_turned(buffer, compose(matrix, stretch), false);
    }

    /// A vertical section places Word's anchored pictures, text boxes and
    /// frames on the printed page, from its margins. One anchored to its
    /// paragraph would need the paragraph's column, which is not followed.
    fn warn_paragraph_anchor(&mut self, vertical_relative: &str) {
        if !matches!(
            vertical_relative,
            "page" | "margin" | "topMargin" | "bottomMargin"
        ) {
            self.warn_once(
                "DOCX picture, text box or frame anchored to a paragraph in a vertical tbRl section is placed from the top margin, not from its paragraph"
                    .into(),
            );
        }
    }

    // Frames.

    /// `<w:framePr>`: paragraphs in a box at a place of its own, which leave
    /// the flow where it was.
    fn frame(&mut self, frame: &Frame, paragraphs: &[&Paragraph]) -> Result<()> {
        let Some(first) = paragraphs.first() else {
            return Ok(());
        };
        let vertical = self.physical.vertical();
        if self.region.breaks && first.page_break_before && self.used {
            self.next_page()?;
        }
        if vertical && !matches!(frame.vertical.as_str(), "page" | "margin") {
            self.warn_paragraph_anchor("paragraph");
        }
        // Word turns a paragraph's own text direction only in a frame. In a
        // vertical section the text runs the section's way unless the
        // paragraph names its own.
        let flow = first.style.text_direction.unwrap_or(if vertical {
            self.physical.flow
        } else {
            TextFlow::Horizontal
        });
        let setup = if vertical {
            self.physical.clone()
        } else {
            self.setup.clone()
        };
        let column = if vertical {
            (setup.margin_left, setup.text_width())
        } else {
            (self.region.left, self.region.width)
        };
        let mut horizontal = match frame.horizontal.as_str() {
            "page" => (0.0, setup.width),
            "margin" => (setup.margin_left, setup.text_width()),
            _ => column,
        };
        let mut vertical_span = match frame.vertical.as_str() {
            "page" => (0.0, setup.height),
            "margin" => (
                setup.margin_top,
                setup.height - setup.margin_top - setup.margin_bottom,
            ),
            _ if vertical => (setup.margin_top, 0.0),
            _ => (self.y, 0.0),
        };
        let plain = paragraphs
            .iter()
            .map(|paragraph| {
                let mut paragraph = (*paragraph).clone();
                paragraph.style.frame = None;
                paragraph.page_break_before = false;
                Block::Paragraph(Box::new(paragraph))
            })
            .collect::<Vec<_>>();
        let longest = (setup.height - setup.margin_top - setup.margin_bottom).max(12.0);
        let natural = |layout: &mut Self| {
            paragraphs
                .iter()
                .map(|paragraph| layout.natural_width(paragraph))
                .fold(0.0, f64::max)
        };
        // Turned text has lines as long as the frame is tall, or as its
        // longest line when the frame leaves its height to the text.
        let (along, given) = if flow.turned() {
            let natural = natural(self).min(longest) + 0.1;
            let along = match frame.height {
                Some((height, true)) => height,
                Some((height, false)) => natural.max(height),
                None => natural,
            };
            (along.max(6.0), frame.width)
        } else if frame.width > 0.0 {
            (frame.width, frame.height.map_or(0.0, |(height, _)| height))
        } else {
            let centred = paragraphs
                .iter()
                .any(|paragraph| paragraph.style.anchor() != TextAnchor::Start);
            let room = if frame.horizontal_align.is_some() || frame.drop_cap.is_some() {
                natural(self).min(horizontal.1) + 0.1
            } else {
                let room = (setup.width - setup.margin_right - horizontal.0 - frame.x).max(12.0);
                if centred {
                    // The text sits in the middle of its longest line.
                    room.min(natural(self) + 0.1)
                } else {
                    room
                }
            };
            (room, frame.height.map_or(0.0, |(height, _)| height))
        };
        let region = Region {
            left: 0.0,
            width: along,
            kind: self.region.kind.clone(),
            breaks: false,
            cuts: Vec::new(),
            downward: matches!(flow, TextFlow::Downward | TextFlow::DownwardLeftToRight),
            slack: 0.0,
        };
        let section_flow = std::mem::take(&mut self.physical.flow);
        let buffer = self.capture(region, |layout| layout.blocks(&plain));
        self.physical.flow = section_flow;
        let mut buffer = buffer?;
        let exact = matches!(frame.height, Some((_, true))) && !flow.turned();
        let mut across = if exact {
            given
        } else if flow.turned() && given <= 0.0 {
            buffer.height
        } else {
            buffer.height.max(given)
        };
        // A frame that hangs on the text and does not fit goes to the next
        // page, where nothing stands above it.
        if frame.hangs_on_text()
            && !vertical
            && !flow.turned()
            && self.region.breaks
            && !self.at_page_top()
            && self.y + frame.y + across > self.bottom() + 0.05
            && across <= self.page_room()
        {
            self.next_column()?;
            vertical_span = (self.y, 0.0);
            if !matches!(frame.horizontal.as_str(), "page" | "margin") {
                horizontal = (self.region.left, self.region.width);
            }
            let before = first.style.space_before.unwrap_or(0.0).min(across);
            across -= before;
            buffer.shift(0.0, -before);
        }
        let (width, height) = if flow.turned() {
            (if given > 0.0 { given } else { across }, along)
        } else {
            (along, across)
        };
        let even = self.on_even_sheet();
        let aligned =
            |align: Option<&str>,
             offset: f64,
             (from, extent): (f64, f64),
             size: f64,
             even: bool| match align.map(|align| on_sheet(align, even)) {
                Some("center") => from + (extent - size) / 2.0,
                Some("right" | "bottom") => from + extent - size,
                Some(_) => from,
                None => from + offset,
            };
        let x = aligned(
            frame.horizontal_align.as_deref(),
            frame.x,
            horizontal,
            width,
            even,
        );
        let y = aligned(
            frame.vertical_align.as_deref(),
            frame.y,
            vertical_span,
            height,
            false,
        );
        let start = self.page.nodes.len();
        if flow.turned() {
            let reversed = flow.lines_reversed();
            let buffer = if reversed {
                buffer.reversed(width)
            } else {
                buffer
            };
            self.place_turned(
                buffer,
                flow.cell_matrix(x, y, width, height),
                flow.turns_east_asian(),
            );
        } else if flow == TextFlow::Horizontal {
            self.place(buffer, x, y);
        } else {
            // `lrTbV`: the lines stay, their East Asian characters lie down.
            let mut buffer = buffer;
            buffer.shift(x, y);
            self.place_turned(buffer, IDENTITY, true);
        }
        self.used |= self.region.kind == Kind::Body;
        if vertical {
            self.keep_upright(start);
        } else {
            let (beside, above) = frame.space;
            self.exclude(
                [
                    x - beside,
                    y - above,
                    x + width + beside,
                    y + height + above,
                ],
                frame.wrap,
            );
            if let Some(exclusion) = self.exclusions.last_mut() {
                exclusion.frame = true;
            }
            // Up to Word 2010, an empty one took no room from it.
            let empty = paragraphs.iter().all(|paragraph| {
                paragraph.objects.is_empty()
                    && paragraph.runs.iter().all(|run| run.text.trim().is_empty())
            });
            if !empty || self.settings.compatibility_mode >= 15 {
                self.tell_text_before(
                    &Position {
                        relative: frame.vertical.clone(),
                        ..Position::default()
                    },
                    std::ptr::from_ref(frame) as usize,
                );
            }
            if frame.hangs_on_text() && frame.wrap == Wrap::TopAndBottom {
                // It takes its part of a column like a line of text.
                let below = std::mem::replace(&mut self.y, y + height);
                self.mark(y);
                self.y = below;
            }
        }
        Ok(())
    }

    /// The width of a paragraph's longest line where none is wrapped.
    pub(super) fn natural_width(&self, paragraph: &Paragraph) -> f64 {
        let style = &paragraph.style;
        let mut runs = paragraph.runs.clone();
        for run in &mut runs {
            if run.text.contains([PAGE_FIELD_MARKER, COUNT_FIELD_START]) {
                run.text = self.page_numbers(&run.text, &mut 0);
            }
        }
        let glyphs = self.glyphs(&runs, paragraph);
        let indents =
            style.left_indent.unwrap_or(0.0).max(0.0) + style.right_indent.unwrap_or(0.0).max(0.0);
        let mut widest = 0.0f64;
        let mut at = 0usize;
        loop {
            let (line, next) = glyphs.line(at, &LineRoom::even(1e9));
            let indent = if at == 0 {
                style.first_line_indent.unwrap_or(0.0)
            } else {
                0.0
            };
            if glyphs.rule_on(&line, &paragraph.objects).is_none() {
                widest = widest.max(indents + indent + runs_width(&glyphs.runs(&line)));
            }
            at = next;
            if line.end == LineEnd::Paragraph {
                return widest;
            }
        }
    }

    /// The least width that the text of a paragraph can do with: that of its
    /// longest word.
    pub(super) fn widest_word(&self, paragraph: &Paragraph) -> f64 {
        let style = &paragraph.style;
        let indents =
            style.left_indent.unwrap_or(0.0).max(0.0) + style.right_indent.unwrap_or(0.0).max(0.0);
        // Word leaves out how far a first line stands in.
        let first = style.first_line_indent.unwrap_or(0.0).min(0.0);
        indents + self.glyphs(&paragraph.runs, paragraph).widest_word(first)
    }

    // Numbers and fields.

    fn numbered_runs(&mut self, paragraph: &Paragraph) -> Vec<Run> {
        let runs = self.numbered(paragraph);
        for (id, level) in &paragraph.counted {
            self.numbering
                .marker(id, *level, &mut self.numbering_counters);
        }
        runs
    }

    fn numbered(&mut self, paragraph: &Paragraph) -> Vec<Run> {
        // The mark of a section break is no item of a list.
        let no_item = paragraph.ends_section && paragraph.runs.is_empty();
        if no_item || paragraph.numbering_id.is_empty() || paragraph.numbering_id == "0" {
            return paragraph.runs.clone();
        }
        let Some(marker) = self.numbering.marker(
            &paragraph.numbering_id,
            paragraph.numbering_level,
            &mut self.numbering_counters,
        ) else {
            return paragraph.runs.clone();
        };
        let suffix = self
            .numbering
            .level(&paragraph.numbering_id, paragraph.numbering_level)
            .map_or("\t", |level| level.suffix);
        let mut number = paragraph
            .number
            .as_ref()
            .unwrap_or(&paragraph.mark)
            .with_text(format!("{marker}{suffix}"));
        if number.hidden {
            // It is counted, but takes no room.
            return paragraph.runs.clone();
        }
        number.is_number = true;
        if number.capitals {
            number.text = number.text.to_uppercase();
        }
        // A bullet like “·” is no letter of ASCII, so the other font draws it.
        if let Some(font) = &number.fonts.beyond_ascii
            && is_symbol_font(font)
            && !marker.is_ascii()
            && marker.chars().all(|character| !is_private(character))
        {
            number.fonts.latin = Some(font.clone());
            number.font_family = number.fonts.stack();
        }
        std::iter::once(number)
            .chain(paragraph.runs.iter().cloned())
            .collect()
    }

    /// The paragraph with the picture that stands in place of its bullet, as
    /// high as 0.9 of the text and on its line.
    fn with_picture_bullet(&self, paragraph: &Paragraph, number: &mut Run) -> Option<Paragraph> {
        let picture = self
            .numbering
            .picture(&paragraph.numbering_id, paragraph.numbering_level)?;
        let suffix = self
            .numbering
            .level(&paragraph.numbering_id, paragraph.numbering_level)
            .map_or("\t", |level| level.suffix);
        let height = number.font_size * 0.9;
        let ratio = if picture.ratio > 0.0 {
            picture.ratio
        } else {
            1.0
        };
        number.text = format!("{OBJECT}{suffix}");
        let mut paragraph = paragraph.clone();
        paragraph.objects.insert(
            0,
            Object {
                content: Content::Picture(picture.href.clone()),
                width: height * ratio,
                height,
                // One as wide as the indent hangs leaves the text there.
                effects: [0.0, 0.0, 0.0, -0.15],
                alt_text: String::new(),
            },
        );
        Some(paragraph)
    }

    /// Puts the page number and the numbers of notes into the text.
    fn materialize_fields(&mut self, runs: &[Run]) -> Vec<Run> {
        let is_note = matches!(self.region.kind, Kind::Note(_));
        let numbered = |run: &Run| run.text.contains(NOTE_NUMBER);
        let mut output = Vec::new();
        if is_note && !self.current_note.is_empty() && !runs.iter().any(numbered) {
            // A comment has no mark of its own for its number.
            if let Some(first) = runs.first() {
                let mut number = first.with_text(format!("{} ", self.current_note));
                number.raise();
                output.push(number);
                self.current_note.clear();
            }
        }
        let mut ahead = 0usize;
        for source in runs {
            let mut source = source.clone();
            if source.text.contains(STYLE_FIELD_START) {
                // A condition can be about the number of the page.
                source.text = self.page_numbers(&source.text, &mut ahead);
                source.text = self.style_texts.fill(&source.text);
            }
            if source
                .text
                .contains([PAGE_FIELD_MARKER, COUNT_FIELD_START, PAGE_BREAK])
            {
                source.text = self.page_numbers(&source.text, &mut ahead);
            }
            if source.text.contains(NOTE_NUMBER) {
                let number = std::mem::take(&mut self.current_note);
                source.text = source.text.replace(NOTE_NUMBER, &number);
            }
            if !source.text.contains(NOTE_FIELD_START) {
                output.push(source);
                continue;
            }
            let text = std::mem::take(&mut source.text);
            for (index, part) in text.split(NOTE_FIELD_START).enumerate() {
                let mut rest = part;
                if index > 0
                    && let Some((reference, after)) = part.split_once(NOTE_FIELD_END)
                {
                    rest = after;
                    let mut characters = reference.chars();
                    if let Some(kind) = characters.next() {
                        let note = NoteReference {
                            kind,
                            id: characters.as_str().to_owned(),
                        };
                        let mut run = source.with_text(self.note_label(&note));
                        if run.baseline_shift == 0.0 {
                            run.raise();
                        }
                        run.note = Some(note);
                        output.push(run);
                    }
                }
                if !rest.is_empty() {
                    output.push(source.with_text(rest));
                }
            }
        }
        output
    }
}

impl Buffer {
    /// The lines in the opposite order across a box `across` wide.
    pub(super) fn reversed(mut self, across: f64) -> Self {
        let mut from = 0usize;
        for mark in &self.marks {
            // The band of the line, mirrored in the box.
            let shift = across - mark.top - mark.bottom;
            for node in self.nodes.iter_mut().take(mark.nodes).skip(from) {
                shift_node(node, 0.0, shift);
            }
            from = mark.nodes;
        }
        self
    }

    /// For a row that is drawn again on the next page.
    pub(super) fn forget_notes(&mut self) {
        self.notes.clear();
        for mark in &mut self.marks {
            mark.notes = 0;
        }
    }
}

/// The notes that a line refers to, without the ones already on the page.
fn note_references(glyphs: &Glyphs, line: &Line, layout: &Layout<'_>) -> Vec<NoteReference> {
    let mut references = Vec::new();
    for (run, _) in glyphs.heights(line) {
        if let Some(note) = &run.note
            && note.kind != 'E'
            && !references.contains(note)
            && !layout.page_notes.iter().any(|known| known.note == *note)
        {
            references.push(note.clone());
        }
    }
    references
}

/// The same for a table in a cell.
const TABLE_CLIP: &str = "docx-effects-table-";

/// How the clips start that cut the effects of pictures in the text, as long
/// as nothing says where.
const EFFECT_CLIP: &str = "docx-effects-";

/// A clip that lets everything through until [`bound_effects`] sets it.
fn everything(id: String) -> ClipPath {
    ClipPath {
        id,
        d: rectangle(-1e5, -1e5, 2e5, 2e5),
        transform: IDENTITY,
        fill_rule: "nonzero".into(),
        parent_id: None,
        additional_paths: Vec::new(),
    }
}

/// Cuts the effects of the pictures in some text at this box.
pub(super) fn bound_effects(clips: &mut [ClipPath], [x, y, width, height]: [f64; 4]) {
    for clip in clips {
        if clip.id.starts_with(EFFECT_CLIP) && clip.fill_rule == "nonzero" {
            clip.d = rectangle(x, y, width, height);
            clip.transform = IDENTITY;
            // Nothing further out cuts them again.
            clip.fill_rule = "evenodd".into();
        }
    }
}

/// A paragraph's shading and borders while its lines are laid out.
struct Band<'a> {
    style: &'a ParagraphStyle,
    /// See [`Paragraph::joined`].
    joined: (bool, bool),
    /// See [`Paragraph::between`].
    between: &'a Between,
    /// Whether the paragraph starts on this page.
    first: bool,
    /// Where the page's nodes stood before the text.
    node: usize,
    /// And its clips.
    clip: usize,
    /// Where it starts with the space above it.
    above: f64,
    top: f64,
    left: f64,
    width: f64,
}

impl Band<'_> {
    /// Goes on at the top of the next page.
    fn restart(&mut self, layout: &Layout<'_>) {
        self.first = false;
        self.node = layout.page.nodes.len();
        self.clip = layout.page.clips.len();
        self.above = layout.y;
        self.top = layout.y;
        self.left = layout.region.left;
        self.width = layout.region.width;
    }

    /// What the top (0) or bottom (2) border takes from the flow.
    fn room(&self, side: usize) -> f64 {
        border_room(self.style, self.joined, self.between, side)
    }
}

/// What the border above (0) or below (2) a paragraph takes from the flow.
/// `joined` says whether the paragraphs around it stand in the same box, and
/// `between` what separates it from them.
fn border_room(
    style: &ParagraphStyle,
    joined: (bool, bool),
    between: &Between,
    side: usize,
) -> f64 {
    if side == 0 && joined.0 {
        return between
            .0
            .as_ref()
            .map_or(0.0, |(line, space)| line.extent() + space);
    }
    if side == 2 && joined.1 {
        return between.1;
    }
    style.borders.sides()[side].map_or_else(
        || style.borders.unpainted(side),
        |(line, space)| line.extent() + space,
    )
}

fn node_clip(node: &Node) -> Option<&str> {
    let (Node::Path { clip_id, .. }
    | Node::Text { clip_id, .. }
    | Node::Image { clip_id, .. }
    | Node::Group { clip_id, .. }) = node;
    clip_id.as_deref()
}

fn node_id(node: &Node) -> &str {
    let (Node::Path { id, .. }
    | Node::Text { id, .. }
    | Node::Image { id, .. }
    | Node::Group { id, .. }) = node;
    id
}

/// The nodes of a drawing are made by the slide reader, which names them
/// after itself.
fn rename(node: &mut Node) {
    let (Node::Path { id, meta, .. }
    | Node::Text { id, meta, .. }
    | Node::Image { id, meta, .. }
    | Node::Group { id, meta, .. }) = node;
    for name in [id, &mut meta.source_id] {
        if let Some(rest) = name.strip_prefix("pptx-") {
            *name = format!("docx-{rest}");
        }
    }
    if let Node::Group { nodes, .. } = node {
        nodes.iter_mut().for_each(rename);
    }
}

/// Path data for the outline of a sign of an equation.
fn outline(points: &[Step], x: f64, y: f64) -> String {
    let mut d = String::new();
    for (index, point) in points.iter().enumerate() {
        match point {
            Step::Move(px, py) => {
                if index > 0 {
                    d.push_str("Z ");
                }
                d.push_str(&format!("M {} {} ", fmt(x + px), fmt(y + py)));
            }
            Step::Line(px, py) => d.push_str(&format!("L {} {} ", fmt(x + px), fmt(y + py))),
            Step::Curve(curve) => {
                d.push('C');
                for pair in curve.chunks_exact(2) {
                    d.push_str(&format!(" {} {}", fmt(x + pair[0]), fmt(y + pair[1])));
                }
                d.push(' ');
            }
        }
    }
    d.push('Z');
    d
}

pub(super) fn rectangle(x: f64, y: f64, width: f64, height: f64) -> String {
    format!(
        "M {} {} H {} V {} H {} Z",
        fmt(x),
        fmt(y),
        fmt(x + width),
        fmt(y + height),
        fmt(x)
    )
}

fn decoration(kind: &str) -> SourceMeta {
    SourceMeta {
        kind: kind.into(),
        semantic_role: "decoration".into(),
        ..SourceMeta::default()
    }
}

/// Adds what a run asks for from `start` to `end`, to the last piece where
/// that asks for the same.
fn add_stretch<T: PartialEq>(pieces: &mut Vec<([f64; 2], T)>, [start, end]: [f64; 2], look: T) {
    match pieces.last_mut() {
        Some(([_, last], same)) if *same == look => *last = end,
        _ => pieces.push(([start, end], look)),
    }
}

/// How far the text of a line reaches above and below what it `stands` on,
/// with the boxes around its runs and without pictures.
fn text_reach(segments: &[LineSegment], stands: Stands) -> (f64, f64) {
    let mut most = (0.0_f64, 0.0_f64);
    for run in segments.iter().flat_map(|segment| &segment.runs) {
        if run.object.is_some() || run.text.is_empty() {
            continue;
        }
        let japanese = run
            .text
            .chars()
            .any(|character| run.fonts.draws_east_asian(character));
        let (above, below) = run.reach(japanese, stands);
        most = (most.0.max(above), most.1.max(below));
    }
    most
}

/// Whether Word sets automatic text on this colour in white.
fn is_dark(color: &str) -> bool {
    let Some([red, green, blue]) = crate::svg::color::parse_rrggbb(color.trim_start_matches('#'))
    else {
        return false;
    };
    0.299 * f64::from(red) + 0.587 * f64::from(green) + 0.114 * f64::from(blue) < 61.0
}

/// How the text of a paragraph's lines stands.
/// The side that `inside` and `outside` stand for: the inner edge of an even
/// page is its right one.
fn on_sheet(align: &str, even: bool) -> &str {
    match (align, even) {
        ("outside", false) | ("inside", true) => "right",
        ("inside", false) | ("outside", true) => "left",
        _ => align,
    }
}
