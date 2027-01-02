//! Reads the parts of a Word document that hold text: `document.xml`, the
//! headers and footers, and the notes.

use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::io::{Read, Seek};
use std::rc::Rc;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::layout::{NOTE_GOES_ON, NOTE_SEPARATOR};
use super::model::{
    Anchor, Block, BorderLine, CLEAR_BREAK, CLEAR_LEFT_BREAK, CLEAR_RIGHT_BREAK, COLUMN_BREAK,
    CellAlign, Columns, Content, DocumentModel, Join, LineNumbers, LineRestart, OBJECT, Object,
    PAGE_BREAK, PageSetup, Paragraph, Position, SectionRange, Side, StoryReferences, Table,
    TableBorders, TableCell, TableLook, TableRow, TableWidth, TextFlow, VerticalMerge, Wrap,
    border_line, past,
};
use super::references::StyleField;
use super::run::{Ruby, RubyAlign, Run};
use super::styles::{
    Numbering, ParagraphStyle, Styles, TablePart, apply_cell_margin, apply_style_property,
    shading_fill, table_alignment, table_points,
};
use super::text_effects::is_effect;
use super::vml::ShapeTypes;
use super::{
    CENTER_TAB, COUNT_FIELD_END, COUNT_FIELD_START, NOTE_FIELD_END, NOTE_FIELD_START, NOTE_NUMBER,
    PAGE_FIELD_MARKER, RIGHT_TAB, TWIPS_PER_POINT, toggle_value,
};
use super::{MAX_PAGE_POINTS, Settings};
use crate::error::{Error, Result};
use crate::ir::TextAnchor;
use crate::ooxml::pptx::Theme;
use crate::ooxml::vertical_text::{HORIZONTAL_IN_VERTICAL_END, HORIZONTAL_IN_VERTICAL_START};
use crate::ooxml::{
    Relationships, ZipPackage, attribute, decode_xml_reference, local_name, parse_f64, parse_i64,
};

/// Tables in the cells of tables, past which a file is cut off.
const MAX_TABLE_DEPTH: usize = 16;

pub(super) struct Parser<'a, R: Read + Seek> {
    pub(super) styles: &'a Styles,
    pub(super) numbering: &'a Numbering,
    pub(super) theme: &'a Theme,
    pub(super) settings: &'a Settings,
    pub(super) relationships: &'a Relationships,
    pub(super) part: &'a str,
    pub(super) package: &'a mut ZipPackage<R>,
    pub(super) max_events: usize,
    pub(super) events: usize,
    pub(super) shape_types: ShapeTypes,
    pub(super) text_box_depth: usize,
    /// Counts the drawings of the whole document, for their ids.
    pub(super) drawing_counter: &'a mut usize,
    /// Some field shows how many pages there are.
    pub(super) counts_pages: &'a mut bool,
    /// In a header or a footer: the styles whose text its fields show.
    pub(super) referenced_styles: Option<Vec<String>>,
    pub(super) warnings: Vec<String>,
    /// What the character grid adds to each character, which indents in
    /// characters count too.
    pub(super) character_space: f64,
}

/// The space that Word leaves around a paragraph when it is left to it.
const AUTOMATIC_SPACE: f64 = 14.0;

/// A table being read, with the row and the cell that are open.
#[derive(Default)]
struct OpenTable {
    table: Table,
    row: Option<TableRow>,
    cell: Option<TableCell>,
    /// `<w:cnfStyle>` of the row and of the cell.
    row_parts: Option<u16>,
    cell_parts: Option<u16>,
    /// What the table's style gives the open cell.
    part: Option<TablePart>,
}

/// What is open at one point of a story.
#[derive(Default)]
struct Story {
    stack: Vec<String>,
    blocks: Vec<Block>,
    paragraph: Option<Paragraph>,
    run: Option<Run>,
    direct: ParagraphStyle,
    mark: Vec<MarkProperty>,
    style_id: String,
    text: String,
    tables: Vec<OpenTable>,
    /// The `<w:ruby>` being read, and at which of the paragraph's runs its
    /// base starts.
    ruby: Option<(Ruby, usize)>,
    fields: FieldStack,
    /// A `<w:fldSimple w:instr="PAGE">` with a cached result inside it.
    simple_page_field: bool,
    /// A `<w:fldSimple w:instr="STYLEREF …">` in a header.
    simple_style_field: Option<StyleField>,
    /// A PAGE field's number is placed in the first run of its cached result,
    /// so it takes that run's formatting rather than the field code's.
    page_field_pending: Option<String>,
    page: PageSetup,
    section_stories: StoryReferences,
    section_after_paragraph: Option<(PageSetup, StoryReferences)>,
    sections: Vec<SectionRange>,
    /// The open paragraph has an equation with a line to itself, which
    /// stands there.
    equation: Option<TextAnchor>,
    /// For each open `mc:AlternateContent`, whether a branch was read.
    alternatives: Vec<bool>,
}

/// A property of the paragraph mark, kept until the style is known.
type MarkProperty = (String, BytesStart<'static>);

impl<R: Read + Seek> Parser<'_, R> {
    pub(super) fn warn(&mut self, warning: impl Display) {
        let warning = warning.to_string();
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    /// Reads the body of the document, with its sections.
    pub(super) fn document(&mut self, xml: &[u8]) -> Result<DocumentModel> {
        self.character_space = character_space(xml);
        let mut story = self.story(xml)?;
        if story.sections.last().map_or(0, |section| section.end_block) < story.blocks.len()
            || story.sections.is_empty()
        {
            push_section(
                &mut story.sections,
                story.blocks.len(),
                story.page.clone(),
                StoryReferences::default(),
            );
        }
        let mut clamped = false;
        for section in &mut story.sections {
            clamped |= section.setup.bound();
        }
        if clamped {
            self.warn(format!(
                "DOCX page size or margins are outside the drawable range; pages are kept within {MAX_PAGE_POINTS} points and margins within half the page"
            ));
        }
        Ok(DocumentModel {
            blocks: story.blocks,
            section_ranges: story.sections,
            stories: HashMap::new(),
            line_number: Run::default(),
            counts_pages: false,
            background: None,
            referenced_styles: HashSet::new(),
            warnings: std::mem::take(&mut self.warnings),
        })
    }

    /// Reads a header or a footer, and the styles that its fields refer to.
    pub(super) fn page_story(&mut self, xml: &[u8]) -> Result<(Vec<Block>, Vec<String>)> {
        self.referenced_styles = Some(Vec::new());
        let blocks = self.blocks(xml)?;
        Ok((blocks, self.referenced_styles.take().unwrap_or_default()))
    }

    /// Reads the paragraphs and tables of a header, a note or a text box.
    pub(super) fn blocks(&mut self, xml: &[u8]) -> Result<Vec<Block>> {
        Ok(self.story(xml)?.blocks)
    }

    /// Reads the notes of a part by their ids: `footnote`, `endnote` or
    /// `comment` elements.
    pub(super) fn notes(
        &mut self,
        xml: &[u8],
        element: &str,
    ) -> Result<HashMap<String, Vec<Block>>> {
        let mut notes = HashMap::new();
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(false);
        let mut buffer = Vec::new();
        loop {
            self.count_event(element)?;
            match reader.read_event_into(&mut buffer)? {
                Event::Start(start) if local_name(start.name().as_ref()) == element.as_bytes() => {
                    let id = attribute(&start, b"id").unwrap_or_default();
                    let from = position(&reader);
                    let end = start.to_end().into_owned();
                    let mut skipped = Vec::new();
                    let span = reader.read_to_end_into(end.name(), &mut skipped)?;
                    let to = usize::try_from(span.end)
                        .unwrap_or(usize::MAX)
                        .min(xml.len());
                    let id = match attribute(&start, b"type").as_deref() {
                        Some("separator") => NOTE_SEPARATOR.into(),
                        Some("continuationNotice") => NOTE_GOES_ON.into(),
                        None | Some("normal") if id.parse::<u64>().is_ok() => id,
                        _ => {
                            buffer.clear();
                            continue;
                        }
                    };
                    let blocks = self.blocks(&xml[from.min(to)..to])?;
                    notes.insert(id, blocks);
                }
                Event::Eof => return Ok(notes),
                _ => {}
            }
            buffer.clear();
        }
    }

    fn count_event(&mut self, part: &str) -> Result<()> {
        self.events += 1;
        if self.events > self.max_events {
            return Err(Error::LimitExceeded(format!(
                "DOCX {part} exceeds {} XML events",
                self.max_events
            )));
        }
        Ok(())
    }

    fn story(&mut self, xml: &[u8]) -> Result<Story> {
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(false);
        reader.config_mut().check_end_names = false;
        let mut buffer = Vec::new();
        let mut story = Story::default();
        let part = self.part.rsplit('/').next().unwrap_or_default().to_owned();
        loop {
            self.count_event(&part)?;
            let from = position(&reader);
            let event = reader.read_event_into(&mut buffer)?;
            match event {
                Event::Start(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    if self.is_skipped(
                        &start,
                        &name,
                        &xml[position(&reader).min(xml.len())..],
                        &mut story,
                    ) {
                        let end = start.to_end().into_owned();
                        reader.read_to_end_into(end.name(), &mut Vec::new())?;
                    } else if matches!(name.as_str(), "drawing" | "pict" | "object") {
                        let end = start.to_end().into_owned();
                        reader.read_to_end_into(end.name(), &mut Vec::new())?;
                        let to = position(&reader).min(xml.len());
                        self.read_drawing(&xml[from.min(to)..to], &mut story)?;
                    } else if matches!(name.as_str(), "oMath" | "oMathPara") {
                        let end = start.to_end().into_owned();
                        reader.read_to_end_into(end.name(), &mut Vec::new())?;
                        let to = position(&reader).min(xml.len());
                        self.read_equation(&xml[from.min(to)..to], &mut story)?;
                    } else {
                        self.start(&start, &name, &mut story);
                        story.stack.push(name);
                    }
                }
                Event::Empty(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    if !self.is_skipped(&start, &name, &[], &mut story) {
                        self.start(&start, &name, &mut story);
                        story.stack.push(name.clone());
                        self.end(&name, &mut story);
                        story.stack.pop();
                    }
                }
                Event::Text(value) => {
                    if let Some(place) = story.text_place() {
                        let value = value.decode().map_err(|error| {
                            Error::InvalidInput(format!("invalid DOCX text: {error}"))
                        })?;
                        story.push_text(place, &value);
                    }
                }
                Event::GeneralRef(reference) => {
                    if let Some(place) = story.text_place() {
                        let value = decode_xml_reference(&reference, "DOCX text")?;
                        story.push_text(place, &value);
                    }
                }
                Event::End(end) => {
                    let name =
                        String::from_utf8_lossy(local_name(end.name().as_ref())).into_owned();
                    self.end(&name, &mut story);
                    story.stack.pop();
                }
                Event::Eof => break,
                _ => {}
            }
            buffer.clear();
        }
        self.finish_blocks(&mut story.blocks);
        Ok(story)
    }

    /// Marks the paragraphs next to one another that share their shading,
    /// borders and indents, which Word draws as one block, and closes the space
    /// between those of one style that ask for it.
    fn finish_blocks(&self, blocks: &mut [Block]) {
        // The space that HTML leaves around a paragraph is 14 points, but none
        // at the end of a cell or a text box.
        let last = blocks.len().saturating_sub(1);
        for (index, block) in blocks.iter_mut().enumerate() {
            if let Block::Paragraph(paragraph) = block {
                let style = &mut paragraph.style;
                if style.is_automatic(false) {
                    style.space_before = Some(AUTOMATIC_SPACE);
                }
                if style.is_automatic(true) {
                    style.space_after = Some(if index == last { 0.0 } else { AUTOMATIC_SPACE });
                }
            }
        }

        for index in 1..blocks.len() {
            let (before, after) = blocks.split_at_mut(index);
            // What follows a paragraph before a table is the text of its first
            // cell.
            if let (Some(Block::Paragraph(above)), Some(Block::Table(table))) =
                (before.last_mut(), after.first())
                && above.style.contextual_spacing == Some(true)
                && first_style(table) == Some(&above.style_id)
            {
                above.style.space_after = Some(0.0);
            }
            let (Some(Block::Paragraph(above)), Some(Block::Paragraph(below))) =
                (before.last_mut(), after.first_mut())
            else {
                continue;
            };
            if above.style.bordered()
                && below.style.bordered()
                && above.style.same_decoration(&below.style)
            {
                above.joined.1 = true;
                below.joined.0 = true;
                below.between.0 =
                    above.style.borders.sides()[4].map(|(line, space)| (line.clone(), space));
                above.between.1 = below.style.borders.sides()[4].map_or(0.0, |(_, space)| space);
            }
            // There is none between the items of one list either.
            if !above.numbering_id.is_empty()
                && self
                    .numbering
                    .is_same_list(&above.numbering_id, &below.numbering_id)
            {
                if above.style.is_automatic(true) {
                    above.style.space_after = Some(0.0);
                }
                if below.style.is_automatic(false) {
                    below.style.space_before = Some(0.0);
                }
            }
            // What the one above leaves out still counts for the next.
            let shared = above.style.space_after.unwrap_or(0.0);
            if above.style_id == below.style_id {
                if above.style.contextual_spacing == Some(true) {
                    above.style.space_after = Some(0.0);
                }
                if below.style.contextual_spacing == Some(true) {
                    below.style.space_before = Some(0.0);
                }
            }
            if self.settings.spacing_adds_up {
                continue;
            }
            // The space after one and the space before the next share their room:
            // the larger of the two parts them.
            if let Some(space) = &mut below.style.space_before {
                *space = (*space - shared).max(0.0);
            }
        }
    }

    /// `<w:contextualSpacing>` at the end of a cell: what follows is the next
    /// cell, or the end of the row, which has the document's default style.
    fn close_cells(&self, cells: &mut [TableCell]) {
        let mut next = self.styles.normal().unwrap_or_default().to_owned();
        for cell in cells.iter_mut().rev() {
            if let Some(Block::Paragraph(last)) = cell.blocks.last_mut()
                && last.style.contextual_spacing == Some(true)
                && last.style_id == next
            {
                last.style.space_after = Some(0.0);
            }
            if let Some(Block::Paragraph(first)) = cell.blocks.first() {
                next.clone_from(&first.style_id);
            }
        }
    }

    /// Whether an element is left unread: text that a revision took out, the
    /// properties before a change, and the branch of `mc:AlternateContent`
    /// that is not taken. `rest` is what follows the start of the element.
    fn is_skipped(
        &mut self,
        start: &BytesStart<'_>,
        name: &str,
        rest: &[u8],
        story: &mut Story,
    ) -> bool {
        match name {
            "pPrChange" | "rPrChange" | "sectPrChange" | "tblPrChange" | "tcPrChange"
            | "trPrChange" | "tblGridChange" | "tblPrExChange" | "moveFrom" | "sdtPr"
            | "sdtEndPr" => true,
            "del" => story
                .stack
                .last()
                .is_none_or(|parent| parent != "rPr" && parent != "trPr"),
            "Choice" => {
                let requires = attribute(start, b"Requires").unwrap_or_default();
                let known = requires.split_whitespace().all(|namespace| {
                    matches!(namespace, "wps" | "wpg" | "wpc" | "wp14")
                        || namespace.starts_with("w1")
                });
                let known = known
                    || requires.starts_with("cx")
                        && crate::ooxml::chart::choice_is_drawn(
                            rest,
                            0,
                            self.relationships,
                            self.part,
                            self.package,
                        );
                if !known && requires.starts_with("cx") {
                    self.warn(
                        "a chart uses an Office 2016 chart type (chartex) that needs map data or is not known; its fallback was drawn instead",
                    );
                }
                match story.alternatives.last_mut() {
                    Some(taken) if *taken || !known => true,
                    Some(taken) => {
                        *taken = true;
                        false
                    }
                    None => !known,
                }
            }
            "Fallback" => story.alternatives.last().copied().unwrap_or(false),
            _ => false,
        }
    }

    fn read_drawing(&mut self, xml: &[u8], story: &mut Story) -> Result<()> {
        let open = story.run.as_ref().map_or("", |run| run.text.as_str());
        let paragraph = story.paragraph.get_or_insert_with(Paragraph::default);
        let known = paragraph.floating.len();
        let in_text = self.drawing(xml, paragraph)?;
        if paragraph.floating.len() > known {
            let text = paragraph.runs.iter().map(|run| run.text.as_str());
            let after = text.chain([open]).fold((0, 0), past);
            for (anchor, _) in &mut paragraph.floating[known..] {
                anchor.after = after;
            }
        }
        if in_text > 0 {
            let objects = OBJECT.to_string().repeat(in_text);
            self.open_run(story).text.push_str(&objects);
        }
        Ok(())
    }

    fn read_equation(&mut self, xml: &[u8], story: &mut Story) -> Result<()> {
        if story.fields.in_code() || story.fields.hides_text() {
            return Ok(());
        }
        self.end_run(story);
        let normal = self.new_run(story);
        let paragraph = story.paragraph.get_or_insert_with(Paragraph::default);
        // With text before it, it stands in the line like any other.
        let alone = paragraph
            .runs
            .last()
            .is_none_or(|run| run.text.ends_with('\n') || story.equation.is_some());
        if let Some(anchor) = self.equation(xml, &normal, alone, paragraph)? {
            story.equation = Some(anchor);
        }
        Ok(())
    }

    /// The open run, or a new one in the paragraph's formatting.
    fn open_run<'s>(&self, story: &'s mut Story) -> &'s mut Run {
        if story.run.is_none() {
            story.run = Some(self.new_run(story));
        }
        story.run.get_or_insert_with(Run::default)
    }

    fn new_run(&self, story: &Story) -> Run {
        Run::of(self.styles, &self.paragraph_style(story))
    }

    /// The style of the open paragraph with its direct formatting.
    fn paragraph_style(&self, story: &Story) -> ParagraphStyle {
        let table = story
            .tables
            .last()
            .and_then(|table| table.part.as_ref())
            .map(|part| &part.text);
        let mut style = self.styles.resolve_in(&story.style_id, table);
        style.merge(&story.direct);
        style
    }

    fn start(&mut self, start: &BytesStart<'_>, name: &str, story: &mut Story) {
        let parent = story.stack.last().cloned().unwrap_or_default();
        let parent = parent.as_str();
        if matches!(name, "drawing" | "pict" | "object" | "br" | "sym")
            || (name == "tab" && parent == "r")
        {
            story.fields.mark_rich();
        }
        if name != "sectPr" && story.is_inside("sectPr") {
            section_property(start, name, parent, story);
            if name == "textDirection" {
                self.check_direction(start, "section");
            }
            return;
        }
        if parent != "rPr" && story.is_inside("rPr") && is_effect(start) {
            if let Some(run) = story.run.as_mut() {
                run.look.effects.apply(start, name);
            }
            return;
        }
        if name == "checkBox"
            && let Some(field) = story.fields.open.last_mut()
        {
            field.boxed = true;
        }
        match parent {
            "checkBox" => {
                if let Some(field) = story.fields.open.last_mut() {
                    let on = || {
                        attribute(start, b"val")
                            .is_none_or(|value| !matches!(value.as_str(), "0" | "false" | "off"))
                    };
                    match name {
                        "size" => {
                            field.check_size = attribute(start, b"val")
                                .and_then(|value| value.parse::<f64>().ok())
                                .map(|size| (size / 2.0).clamp(1.0, 1638.0));
                        }
                        "default" => field.ticked = field.ticked.or(Some(on())),
                        "checked" => field.ticked = Some(on()),
                        _ => {}
                    }
                }
                return;
            }
            "rPr" => {
                if story.run.is_some() {
                    if name == "rStyle" {
                        // Word shows the links of a table of contents as
                        // plain text, whatever their style says.
                        let contents = story.fields.in_contents();
                        if let (Some(run), Some(id)) =
                            (story.run.as_mut(), attribute(start, b"val"))
                            && !(contents && self.styles.is_hyperlink(&id))
                        {
                            run.apply_character_style(&self.styles.character(&id));
                            run.style_id = Some(id);
                        }
                    } else if let Some(run) = story.run.as_mut() {
                        run.apply(start, name);
                    }
                } else if story.is_inside("pPr") {
                    if name == "sz" {
                        apply_style_property(start, name, &story.stack, &mut story.direct);
                    }
                    story.mark.push((name.to_owned(), start.to_owned()));
                }
                return;
            }
            "pPr" | "pBdr" | "numPr" | "tabs" => {
                if name == "textDirection" {
                    self.check_direction(start, "paragraph");
                }
                if name == "pStyle" {
                    story.style_id = attribute(start, b"val").unwrap_or_default();
                } else if name == "sectPr" {
                    story.page = story.page.next_section();
                } else {
                    apply_style_property(start, name, &story.stack, &mut story.direct);
                }
                return;
            }
            "tblPr" | "tblBorders" | "tblCellMar" | "tblGrid" | "trPr" | "tcPr" | "tcBorders"
            | "tcMar" => {
                if let Some(table) = story.tables.last_mut() {
                    self.table_property(start, name, parent, table);
                }
                return;
            }
            _ => {}
        }
        match name {
            "AlternateContent" => story.alternatives.push(false),
            "altChunk" => self.warn(
                "DOCX text stored as another document (altChunk) of a kind that is not read, such as RTF, is left out",
            ),
            "sectPr" => {
                story.page = story.page.next_section();
            }
            "tbl" => {
                if story.tables.len() >= MAX_TABLE_DEPTH {
                    self.warn("DOCX tables are nested too deeply; the inner ones are left out");
                }
                story.tables.push(OpenTable {
                    table: Table {
                        style: self.styles.table(None).unwrap_or_default(),
                        ..Table::default()
                    },
                    ..OpenTable::default()
                });
            }
            "tr" => {
                if let Some(table) = story.tables.last_mut() {
                    table.row = Some(TableRow::default());
                    table.row_parts = None;
                }
            }
            "tc" => {
                if let Some(table) = story.tables.last_mut() {
                    table.cell = Some(TableCell::default());
                    table.cell_parts = None;
                    table.part = None;
                }
            }
            "p" => {
                if let Some(table) = story.tables.last_mut() {
                    table.settle_part();
                }
                story.paragraph = Some(Paragraph::default());
                story.direct = ParagraphStyle::default();
                story.mark.clear();
                story.style_id.clear();
            }
            "r" => {
                // A `<w:br>` may stand between the runs.
                self.end_run(story);
                let mut run = self.new_run(story);
                if story.is_inside("sub") {
                    run.set_vertical_alignment("subscript");
                } else if story.is_inside("sup") {
                    run.set_vertical_alignment("superscript");
                }
                story.run = Some(run);
            }
            "t" => story.text.clear(),
            "tab" => self.open_run(story).text.push('\t'),
            "ptab" => {
                let tab = match attribute(start, b"alignment").as_deref() {
                    Some("center") => CENTER_TAB,
                    Some("right") => RIGHT_TAB,
                    _ => '\t',
                };
                self.open_run(story).text.push(tab);
            }
            // A hyphen that does not break the line.
            "noBreakHyphen" => self.open_run(story).text.push('\u{2011}'),
            "softHyphen" => self.open_run(story).text.push('\u{ad}'),
            // `<w:sym w:font="Wingdings" w:char="F0FC"/>`: a character from a
            // symbol font, here a check mark.
            "sym" => {
                if let Some(character) = attribute(start, b"char")
                    .and_then(|code| u32::from_str_radix(&code, 16).ok())
                    .and_then(char::from_u32)
                {
                    let font = attribute(start, b"font").unwrap_or_default();
                    // It makes its line as tall as its own font does.
                    let mut rest = self.open_run(story).clone();
                    let mut symbol = rest.clone();
                    self.end_run(story);
                    symbol.text = character.to_string();
                    symbol.fonts.beyond_ascii = Some(font.clone());
                    symbol.fonts.latin = Some(font);
                    story.run = Some(symbol);
                    self.end_run(story);
                    rest.text.clear();
                    story.run = Some(rest);
                }
            }
            "br" | "cr" => {
                let character = match attribute(start, b"type").as_deref() {
                    Some("page") => PAGE_BREAK,
                    Some("column") => COLUMN_BREAK,
                    _ => match attribute(start, b"clear").as_deref() {
                        Some("all") => CLEAR_BREAK,
                        Some("left") => CLEAR_LEFT_BREAK,
                        Some("right") => CLEAR_RIGHT_BREAK,
                        _ => '\n',
                    },
                };
                self.open_run(story).text.push(character);
            }
            "ruby" => {
                self.end_run(story);
                let start = story
                    .paragraph
                    .as_ref()
                    .map_or(0, |paragraph| paragraph.runs.len());
                story.ruby = Some((Ruby::default(), start));
            }
            "hpsRaise" | "rubyAlign" => {
                if let Some((ruby, _)) = &mut story.ruby {
                    if name == "hpsRaise" {
                        let raise = parse_f64(attribute(start, b"val"), 0.0) / 2.0;
                        ruby.raise = if raise.is_finite() {
                            raise.clamp(0.0, 1_638.0)
                        } else {
                            0.0
                        };
                    } else {
                        ruby.align = match attribute(start, b"val").as_deref() {
                            Some("distributeSpace") => RubyAlign::Spaces,
                            Some("distributeLetter") => RubyAlign::Letters,
                            Some("left") => RubyAlign::Left,
                            Some("right") => RubyAlign::Right,
                            _ => RubyAlign::Center,
                        };
                    }
                }
            }
            "fldChar" => self.field_character(start, story),
            "fldSimple" if story.fields.in_code() => {
                let instruction = attribute(start, b"instr").unwrap_or_default();
                story.fields.open.push(ComplexField {
                    instruction,
                    separated: true,
                    simple: true,
                    ..ComplexField::default()
                });
            }
            "fldSimple" => {
                let instruction = attribute(start, b"instr").unwrap_or_default();
                if let Some(number) = page_field(&instruction) {
                    story.simple_page_field = true;
                    story.page_field_pending = Some(number);
                }
                story.simple_style_field = self.style_field(&instruction);
            }
            "footnoteReference" | "endnoteReference" | "commentReference" => {
                let id = attribute(start, b"id").unwrap_or_default();
                if id.parse::<i64>().is_ok_and(|value| value >= 0) {
                    let kind = match name {
                        "endnoteReference" => 'E',
                        "commentReference" => 'C',
                        _ => 'F',
                    };
                    self.open_run(story)
                        .text
                        .push_str(&format!("{NOTE_FIELD_START}{kind}{id}{NOTE_FIELD_END}"));
                }
            }
            "footnoteRef" | "endnoteRef" | "annotationRef" => {
                self.open_run(story).text.push(NOTE_NUMBER);
            }
            _ => {}
        }
    }

    fn table_property(
        &mut self,
        start: &BytesStart<'_>,
        name: &str,
        parent: &str,
        open: &mut OpenTable,
    ) {
        let table = &mut open.table;
        match (parent, name) {
            ("tblPr", "tblStyle") => {
                let id = attribute(start, b"val").unwrap_or_default();
                match self.styles.table(Some(&id)) {
                    Some(style) => table.style = style,
                    None => table.unknown_style = true,
                }
            }
            ("tblPr", "tblW") => {
                table.width = table_width(start);
            }
            ("tblPr", "jc") => table.alignment = table_alignment(start),
            ("tblPr", "bidiVisual") => table.right_to_left = toggle_value(start),
            ("tblPr", "tblInd") => table.indent = table_points(start),
            ("tblPr", "tblCellSpacing") => {
                table.spacing = table_points(start).filter(|spacing| *spacing >= 0.0);
            }
            ("tblPr", "tblLook") => table.look = TableLook::read(start),
            ("tblPr", "tblLayout") => {
                table.fixed = attribute(start, b"type").as_deref() == Some("fixed");
            }
            ("tblPr", "tblOverlap") => {
                table.apart = attribute(start, b"val").as_deref() == Some("never");
            }
            ("tblPr", "tblpPr") => table.anchor = Some(table_anchor(start)),
            // In a row, these are the exceptions of its `<w:tblPrEx>`.
            ("tblBorders", _) => match &mut open.row {
                Some(row) => row.borders.apply(start, name),
                None => table.borders.apply(start, name),
            },
            ("tblCellMar", _) => {
                let margins = match &mut open.row {
                    Some(row) => &mut row.margins,
                    None => &mut table.margins,
                };
                apply_cell_margin(margins, start, name);
            }
            ("tblGrid", "gridCol") => table.grid_widths.push(
                parse_f64(attribute(start, b"w"), 0.0).clamp(0.0, 31_680.0) / TWIPS_PER_POINT,
            ),
            ("trPr", "cnfStyle") => open.row_parts = Some(conditional_parts(start)),
            ("trPr", _) => {
                let Some(row) = open.row.as_mut() else {
                    return;
                };
                match name {
                    "trHeight" => row.height = row_height_rule(start),
                    "tblHeader" => row.header = toggle_value(start),
                    "cantSplit" => row.whole = toggle_value(start),
                    "gridBefore" => {
                        row.skipped = parse_i64(attribute(start, b"val"), 0).clamp(0, 63) as usize;
                    }
                    _ => {}
                }
            }
            ("tcPr", "cnfStyle") => open.cell_parts = Some(conditional_parts(start)),
            _ => {
                let Some(cell) = open.cell.as_mut() else {
                    return;
                };
                match (parent, name) {
                    ("tcBorders", _) => cell.borders.apply(start, name),
                    ("tcMar", _) => cell.margin(start, name),
                    (_, "tcW") => {
                        cell.width = table_width(start);
                        cell.asks_nothing = attribute(start, b"w").as_deref() == Some("0")
                            && attribute(start, b"type").as_deref() == Some("dxa");
                    }
                    (_, "noWrap") => cell.keeps_line = toggle_value(start),
                    (_, "gridSpan") => {
                        cell.grid_span = parse_i64(attribute(start, b"val"), 1).max(1) as usize;
                    }
                    (_, "vMerge") => {
                        cell.vertical_merge = Some(match attribute(start, b"val").as_deref() {
                            Some("restart") => VerticalMerge::Restart,
                            _ => VerticalMerge::Continue,
                        });
                    }
                    (_, "shd") => cell.fill = Some(shading_fill(start)),
                    (_, "tcFitText") => cell.fitted = toggle_value(start),
                    (_, "hideMark") => cell.hides_mark = toggle_value(start),
                    (_, "vAlign") => {
                        cell.vertical_align = match attribute(start, b"val").as_deref() {
                            Some("center") => CellAlign::Center,
                            Some("bottom") => CellAlign::Bottom,
                            _ => CellAlign::Top,
                        };
                    }
                    (_, "textDirection") => {
                        let value = attribute(start, b"val").unwrap_or_default();
                        cell.direction = TextFlow::from_value(&value);
                        self.check_direction(start, "table cell");
                    }
                    _ => {}
                }
            }
        }
    }

    fn check_direction(&mut self, start: &BytesStart<'_>, place: &str) {
        let value = attribute(start, b"val").unwrap_or_default();
        if TextFlow::from_value(&value).is_none() {
            self.warn(unknown_direction(&value, place));
        } else if place == "section" && matches!(&*value, "tbLrV" | "lrV" | "tbRlV" | "rlV") {
            self.warn(format!(
                "DOCX section text direction {value} is laid out horizontally; Word sets its lines top to bottom, one to the right of the other"
            ));
        }
    }

    fn push_page_field(&mut self, number: &str, story: &mut Story) {
        self.open_run(story).text.push_str(number);
        *self.counts_pages |= number.contains(COUNT_FIELD_START);
    }

    fn style_field(&self, instruction: &str) -> Option<StyleField> {
        self.referenced_styles.as_ref()?;
        StyleField::read(
            instruction,
            |name| self.styles.id_of(name),
            &self.settings.properties,
        )
    }

    /// Puts what stands for a field into the code of the one around it.
    fn end_nested_field(&mut self, field: ComplexField, fields: &mut FieldStack) {
        if field.rich {
            fields.mark_rich();
        }
        if let Some(number) = page_field(&field.instruction) {
            *self.counts_pages |= number.contains(COUNT_FIELD_START);
            fields.push_instruction(&number);
        } else if let Some(mut style) = self.style_field(&field.instruction) {
            style.cached = field.result;
            fields.push_instruction(&style.marker());
            if let Some(styles) = &mut self.referenced_styles
                && !style.style.is_empty()
            {
                styles.push(style.style);
            }
        } else {
            fields.push_instruction(&field.result);
        }
    }

    /// Puts a run into the text that stands for the field.
    fn end_style_field(&mut self, field: StyleField, story: &mut Story) {
        let run = match &field.run {
            Some(run) => run.clone(),
            None => story.run.clone().unwrap_or_else(|| self.new_run(story)),
        };
        self.end_run(story);
        if let Some(paragraph) = story.paragraph.as_mut()
            && !run.hidden
        {
            let mut run = run.with_text(field.marker());
            run.settle(self.theme);
            paragraph.runs.push(run);
        }
        if let Some(styles) = &mut self.referenced_styles
            && !field.style.is_empty()
        {
            styles.push(field.style);
        }
    }

    /// The box of a form that is ticked or not, in the size that the form
    /// gives it, or that of the text.
    fn push_check_box(&mut self, field: &ComplexField, story: &mut Story) {
        let mut run = match &story.run {
            Some(run) => run.with_text(""),
            None => self.new_run(story),
        };
        self.end_run(story);
        let Some(paragraph) = story.paragraph.as_mut().filter(|_| !run.hidden) else {
            return;
        };
        run.settle(self.theme);
        run.font_size = field.check_size.unwrap_or(run.font_size);
        let (height, ascent) = run.line_height(false);
        paragraph.objects.push(Object {
            content: Content::CheckBox(field.ticked == Some(true)),
            width: height,
            height: ascent,
            effects: [0.0; 4],
            alt_text: String::new(),
        });
        paragraph.runs.push(run.with_text(OBJECT));
    }

    fn field_character(&mut self, start: &BytesStart<'_>, story: &mut Story) {
        let fields = &mut story.fields;
        match attribute(start, b"fldCharType")
            .or_else(|| attribute(start, b"type"))
            .as_deref()
        {
            Some("begin") => {
                if fields.overflow > 0 || fields.open.len() >= MAX_OPEN_FIELDS {
                    fields.overflow += 1;
                } else {
                    fields.open.push(ComplexField::default());
                }
                story.page_field_pending = None;
            }
            Some("separate") => {
                if fields.overflow > 0 {
                    return;
                }
                // The number goes into the first cached-result text, which
                // carries the formatting Word shows; see the end of `t`.
                let nested = fields.is_nested();
                if let Some(field) = fields.open.last_mut() {
                    field.separated = true;
                    if nested {
                        return;
                    }
                    field.style = self.style_field(&field.instruction).filter(|_| !field.rich);
                    story.page_field_pending = page_field(&field.instruction);
                    field.page = story.page_field_pending.is_some();
                }
            }
            Some("end") => {
                if fields.overflow > 0 {
                    fields.overflow -= 1;
                    return;
                }
                let Some(field) = fields.open.pop() else {
                    return;
                };
                if fields.in_code() {
                    self.end_nested_field(field, fields);
                    return;
                }
                if field.is_check_box() {
                    // Without the data of a box, Word shows nothing.
                    if field.boxed && !fields.hides_text() {
                        self.push_check_box(&field, story);
                    }
                    return;
                }
                let style = field.style.or_else(|| {
                    self.style_field(&field.instruction)
                        .filter(|_| !field.rich && !field.separated)
                });
                if let Some(style) = style {
                    if !fields.hides_text() {
                        self.end_style_field(style, story);
                    }
                    return;
                }
                // `separate` is optional: a field Word has never calculated
                // runs begin, instrText, end with no cached result. A result
                // that had no text leaves the number pending too.
                let pending = std::mem::take(&mut story.page_field_pending);
                let page = if field.separated {
                    pending
                } else {
                    page_field(&field.instruction)
                };
                if let Some(number) = page
                    && !fields.hides_text()
                {
                    self.push_page_field(&number, story);
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, name: &str, story: &mut Story) {
        match name {
            "AlternateContent" => {
                story.alternatives.pop();
            }
            "t" => {
                let text = std::mem::take(&mut story.text);
                if story.fields.in_code() {
                    story.fields.push_instruction(&text);
                    return;
                }
                let field = match &mut story.simple_style_field {
                    Some(field) => Some(field),
                    None => story.fields.style_field(),
                };
                if let Some(field) = field {
                    field.cached.push_str(&text);
                    if field.run.is_none() {
                        field.run = Some(match &story.run {
                            Some(run) => run.clone(),
                            None => Run::default(),
                        });
                    }
                    return;
                }
                if !(story.simple_page_field || story.fields.hides_text()) {
                    self.open_run(story).text.push_str(&text);
                } else if let Some(number) = story.page_field_pending.take() {
                    self.push_page_field(&number, story);
                }
            }
            "fldSimple" if story.fields.open.last().is_some_and(|field| field.simple) => {
                if let Some(field) = story.fields.open.pop() {
                    self.end_nested_field(field, &mut story.fields);
                }
            }
            "fldSimple" => {
                // A simple field with no cached result still shows its
                // number, in the paragraph's formatting.
                if let Some(number) = story.page_field_pending.take() {
                    self.push_page_field(&number, story);
                    if !story.stack.iter().any(|item| item == "r") {
                        self.end_run(story);
                    }
                }
                story.simple_page_field = false;
                if let Some(field) = story.simple_style_field.take()
                    && !story.fields.hides_text()
                {
                    self.end_style_field(field, story);
                }
            }
            "r" => self.end_run(story),
            "ruby" => {
                self.end_run(story);
                if let (Some((mut ruby, start)), Some(paragraph)) =
                    (story.ruby.take(), story.paragraph.as_mut())
                    && start < paragraph.runs.len()
                    && !ruby.reading.is_empty()
                {
                    ruby.base = paragraph.runs.split_off(start);
                    if ruby.raise <= 0.0 {
                        ruby.raise = ruby.base[0].font_size;
                    }
                    let text = ruby
                        .base
                        .iter()
                        .map(|run| run.text.as_str())
                        .collect::<String>();
                    let mut run = ruby.base[0].with_text(text);
                    run.ruby = Some(Rc::new(ruby));
                    paragraph.runs.push(run);
                }
            }
            "p" => self.end_paragraph(story),
            "tc" => {
                if let Some(open) = story.tables.last_mut() {
                    open.settle_part();
                    if let (Some(mut cell), Some(row)) = (open.cell.take(), open.row.as_mut()) {
                        self.finish_blocks(&mut cell.blocks);
                        // The empty paragraph that has to follow a table at
                        // the end of a cell takes no room, unless a floating
                        // table reaches up from it.
                        let after_table = match cell.blocks.as_slice() {
                            [before @ .., Block::Table(table), _] => {
                                before.is_empty()
                                    || table
                                        .anchor
                                        .as_ref()
                                        .is_none_or(|anchor| anchor.vertical.offset >= 0.0)
                            }
                            _ => false,
                        };
                        if (cell.hides_mark || after_table)
                            && let Some(Block::Paragraph(last)) = cell.blocks.last_mut()
                            && last.runs.is_empty()
                        {
                            last.hidden = true;
                        }
                        // Nor does a last line that holds the hidden mark
                        // alone, after a line break, nor the space below it.
                        if cell.hides_mark
                            && let Some(Block::Paragraph(last)) = cell.blocks.last_mut()
                            && let Some(run) = last.runs.last_mut()
                            && run.text.ends_with('\n')
                        {
                            run.text.pop();
                            last.style.space_after = Some(0.0);
                        }
                        row.cells.push(cell);
                    }
                    open.part = None;
                }
            }
            "tr" => {
                if let Some(open) = story.tables.last_mut()
                    && let Some(mut row) = open.row.take()
                {
                    self.close_cells(&mut row.cells);
                    open.table.rows.push(row);
                }
            }
            "tbl" => {
                let depth = story.tables.len();
                if let Some(open) = story.tables.pop()
                    && depth <= MAX_TABLE_DEPTH
                {
                    let mut table = finish_table(open.table);
                    if table.spacing.unwrap_or(0.0) <= 0.0
                        && let Some(row) = table.rows.first_mut()
                    {
                        show_empty_row(row);
                    }
                    story.push_block(Block::Table(Box::new(table)));
                }
            }
            "sectPr" => {
                let stories = std::mem::take(&mut story.section_stories);
                let page = story.page.clone();
                if story.stack.iter().any(|item| item == "p") {
                    story.section_after_paragraph = Some((page, stories));
                } else {
                    push_section(&mut story.sections, story.blocks.len(), page, stories);
                }
            }
            _ => {}
        }
    }

    fn end_run(&mut self, story: &mut Story) {
        let Some(mut run) = story.run.take() else {
            return;
        };
        if run.hidden || run.text.is_empty() {
            return;
        }
        if run.capitals {
            run.text = run.text.to_uppercase();
        }
        if run.horizontal_in_vertical {
            run.text = format!(
                "{HORIZONTAL_IN_VERTICAL_START}{}{HORIZONTAL_IN_VERTICAL_END}",
                run.text
            );
        }
        for mut run in run.by_font(self.theme) {
            run.settle(self.theme);
            run.show_pictures();
            if let Some((ruby, _)) = story
                .ruby
                .as_mut()
                .filter(|_| story.stack.iter().any(|item| item == "rt"))
            {
                if !run.text.trim().is_empty() {
                    ruby.reading.push(run);
                }
            } else if let Some(paragraph) = story.paragraph.as_mut() {
                paragraph.runs.extend(run.small_capitals());
            }
        }
    }

    fn end_paragraph(&mut self, story: &mut Story) {
        self.end_run(story);
        if let Some(mut finished) = story.paragraph.take() {
            finished.runs = Run::joined(finished.runs);
            if self.settings.balances_widths {
                finished.runs = Run::balanced(finished.runs);
            }
            let mut resolved = self.paragraph_style(story);
            if let Some(anchor) = story.equation.take()
                && finished
                    .runs
                    .iter()
                    .flat_map(|run| run.text.chars())
                    .all(|character| character == OBJECT || character.is_whitespace())
            {
                resolved.alignment = Some(anchor);
                resolved.justified = None;
            }
            let width = Run::character_width(&finished.runs);
            resolved.settle_indents(width, self.character_space);
            let mut mark = Run::of(self.styles, &resolved);
            for (name, start) in story.mark.drain(..) {
                if matches!(name.as_str(), "del" | "moveFrom") {
                    finished.joins = Some(Join::Deleted);
                } else if name == "rStyle" {
                    if let Some(id) = attribute(&start, b"val") {
                        mark.apply_character_style(&self.styles.character(&id));
                        mark.style_id = Some(id);
                    }
                } else {
                    mark.apply(&start, &name);
                }
            }
            // Word puts a list's indents between the style's and the
            // paragraph's own, unless the list came from the style.
            let mut own = std::mem::take(&mut story.direct);
            own.font_size = resolved.font_size;
            let counted = own.has_left_characters();
            own.settle_indents(width, self.character_space);
            if let Some(id) = own.numbering_id.clone() {
                let listed = |id: &String| id != "0";
                let style = self.styles.resolve_in(&story.style_id, None);
                if !listed(&id) && style.numbering_id.as_ref().is_some_and(listed) {
                    // Taken off its style's list, it loses the indents too.
                    resolved.left_indent = own.left_indent;
                    resolved.first_line_indent = own.first_line_indent;
                    resolved.below_list = [None, None];
                }
                finished.numbering_id = id;
                finished.numbering_level = own.numbering_level.unwrap_or(0);
            } else if let Some(id) = resolved.numbering_id.clone() {
                finished.numbering_level = resolved
                    .numbering_level
                    .or_else(|| self.numbering.style_level(&id, &story.style_id))
                    .unwrap_or(0);
                finished.numbering_id = id;
                own.left_indent = resolved.left_indent;
                own.first_line_indent = resolved.first_line_indent;
            }
            if let Some(level) = self
                .numbering
                .level(&finished.numbering_id, finished.numbering_level)
            {
                if own.left_indent.is_none() && level.left_indent.is_some() {
                    resolved.left_indent = level.left_indent;
                }
                if own.first_line_indent.is_none() && level.first_line_indent.is_some() {
                    resolved.first_line_indent = level.first_line_indent;
                    // An indent in characters counts up to the number.
                    if counted
                        && let (Some(left), Some(first @ ..0.0)) =
                            (&mut resolved.left_indent, level.first_line_indent)
                    {
                        *left -= first;
                    }
                }
                let mut number = mark.clone();
                number.underline = false;
                number.apply_style(&level.text_style);
                number.settle(self.theme);
                finished.number = Some(number);
            }
            let [left, first_line] = resolved.below_list;
            resolved.left_indent = resolved.left_indent.or(left);
            resolved.first_line_indent = resolved.first_line_indent.or(first_line);
            finished.page_break_before =
                resolved.page_break_before.unwrap_or(false) && story.tables.is_empty();
            finished.hidden = mark.hidden || story.fields.hides_text();
            if finished.hidden {
                finished.joins = Some(Join::Hidden);
                if finished.runs.iter().all(|run| run.hidden) {
                    // Nothing is left of a paragraph that is hidden whole.
                    finished.runs.clear();
                }
            }
            if resolved.right_to_left()
                && mark.look.complex.is_none()
                && let Some(size) = mark.look.complex_size
            {
                // An empty line there has the size of Arabic and Hebrew.
                mark.font_size = size;
            }
            mark.settle(self.theme);
            finished.mark = mark;
            finished.style = resolved;
            finished.style_id = if story.style_id.is_empty() {
                self.styles.normal().unwrap_or_default().to_owned()
            } else {
                std::mem::take(&mut story.style_id)
            };
            finished.ends_section = story.section_after_paragraph.is_some();
            if finished.ends_section && finished.runs.is_empty() {
                finished.numbering_id.clear();
            }
            story.push_block(Block::Paragraph(Box::new(finished)));
        }
        if let Some((setup, stories)) = story.section_after_paragraph.take() {
            push_section(&mut story.sections, story.blocks.len(), setup, stories);
        }
    }
}

/// Where a piece of character data belongs.
#[derive(Clone, Copy)]
enum TextPlace {
    Instruction,
    Text,
}

impl Story {
    fn is_inside(&self, name: &str) -> bool {
        self.stack.iter().any(|item| item == name)
    }

    fn text_place(&self) -> Option<TextPlace> {
        match self.stack.last().map(String::as_str) {
            Some("instrText") => Some(TextPlace::Instruction),
            Some("t") => Some(TextPlace::Text),
            _ => None,
        }
    }

    fn push_text(&mut self, place: TextPlace, value: &str) {
        match place {
            TextPlace::Instruction => self.fields.push_instruction(value),
            // Control characters mark fields and objects here, and XML has
            // none of them.
            TextPlace::Text => self.text.extend(
                value
                    .chars()
                    .filter(|character| !matches!(character, '\0'..='\u{8}' | '\u{e}'..='\u{1f}')),
            ),
        }
    }

    /// Puts a finished paragraph or table into the innermost open cell, or
    /// into the story.
    fn push_block(&mut self, mut block: Block) {
        let blocks = match self
            .tables
            .iter_mut()
            .rev()
            .find_map(|table| table.cell.as_mut())
        {
            Some(cell) => &mut cell.blocks,
            None => &mut self.blocks,
        };
        if let Block::Paragraph(paragraph) = &mut block
            && let Some(Block::Paragraph(first)) = blocks.last()
            && let Some(join) = first.joins
            && !first.ends_section
            && (!first.runs.is_empty() || join == Join::Deleted)
            && let Some(Block::Paragraph(first)) = blocks.pop()
        {
            paragraph.join(*first, join);
        }
        blocks.push(block);
    }
}

impl OpenTable {
    /// Works out what the table's style gives the open cell, once its own
    /// properties are read.
    fn settle_part(&mut self) {
        let (Some(row), Some(cell)) = (self.row.as_ref(), self.cell.as_mut()) else {
            return;
        };
        if self.part.is_some() {
            return;
        }
        let row_index = self.table.rows.len();
        let column = row.skipped
            + row
                .cells
                .iter()
                .map(|cell| cell.grid_span.max(1))
                .sum::<usize>();
        let last_column = column + cell.grid_span.max(1) >= self.table.grid_widths.len().max(1);
        let look = self.table.look;
        let style = &self.table.style;
        let computed = || {
            let mut parts = 0u16;
            let mut set = |bit: u16, on: bool| {
                if on {
                    parts |= bit;
                }
            };
            set(FIRST_ROW, row_index == 0);
            set(FIRST_COLUMN, column == 0);
            set(LAST_COLUMN, last_column);
            let banded_row = row_index.checked_sub(usize::from(look.first_row));
            if let Some(index) = banded_row {
                let odd = (index / style.row_band.unwrap_or(1).max(1)).is_multiple_of(2);
                set(if odd { ODD_ROW } else { EVEN_ROW }, true);
            }
            let banded_column = column.checked_sub(usize::from(look.first_column));
            if let Some(index) = banded_column {
                let odd = (index / style.column_band.unwrap_or(1).max(1)).is_multiple_of(2);
                set(if odd { ODD_COLUMN } else { EVEN_COLUMN }, true);
            }
            parts
        };
        let parts = match (self.row_parts, self.cell_parts) {
            (None, None) => computed(),
            (row, cell) => row.unwrap_or(0) | cell.unwrap_or(0),
        };
        let mut kinds = Vec::new();
        for (bit, on, kind) in [
            (ODD_COLUMN, look.column_bands, "band1Vert"),
            (EVEN_COLUMN, look.column_bands, "band2Vert"),
            (ODD_ROW, look.row_bands, "band1Horz"),
            (EVEN_ROW, look.row_bands, "band2Horz"),
            (FIRST_COLUMN, look.first_column, "firstCol"),
            (LAST_COLUMN, look.last_column, "lastCol"),
            (FIRST_ROW, look.first_row, "firstRow"),
            (LAST_ROW, look.last_row, "lastRow"),
        ] {
            if parts & bit != 0 && on {
                kinds.push(kind);
            }
        }
        for (row, column, kind) in [
            (FIRST_ROW, LAST_COLUMN, "neCell"),
            (FIRST_ROW, FIRST_COLUMN, "nwCell"),
            (LAST_ROW, LAST_COLUMN, "seCell"),
            (LAST_ROW, FIRST_COLUMN, "swCell"),
        ] {
            if parts & row != 0 && parts & column != 0 {
                kinds.push(kind);
            }
        }
        let part = style.cells(&kinds);
        if cell.fill.is_none() {
            cell.fill.clone_from(&part.fill);
        }
        let mut borders = TableBorders::default();
        for (kind, part) in style.borders_of(&kinds) {
            // A column or a corner has sides of its own. Inside a banded row or
            // a heading row, the lines between its cells are its inside ones.
            let upright = ["Col", "Vert", "Cell"]
                .iter()
                .any(|end| kind.ends_with(end));
            let side = |at_edge: bool, edge: &Option<Option<BorderLine>>| {
                if upright || at_edge {
                    edge.clone()
                } else {
                    part.inside_vertical.clone()
                }
            };
            borders.merge(&TableBorders {
                top: part.top.clone(),
                bottom: part.bottom.clone(),
                falling: part.falling.clone(),
                rising: part.rising.clone(),
                left: side(column == 0, &part.left),
                right: side(last_column, &part.right),
                ..TableBorders::default()
            });
        }
        borders.merge(&cell.borders);
        cell.borders = borders;
        self.part = Some(part);
    }
}

const FIRST_ROW: u16 = 1 << 11;
const LAST_ROW: u16 = 1 << 10;
const FIRST_COLUMN: u16 = 1 << 9;
const LAST_COLUMN: u16 = 1 << 8;
const ODD_COLUMN: u16 = 1 << 7;
const EVEN_COLUMN: u16 = 1 << 6;
const ODD_ROW: u16 = 1 << 5;
const EVEN_ROW: u16 = 1 << 4;

/// `<w:cnfStyle>`: twelve flags, in `w:val` or in attributes of their own.
fn conditional_parts(start: &BytesStart<'_>) -> u16 {
    if let Some(parts) = attribute(start, b"val")
        .filter(|value| value.len() == 12)
        .and_then(|value| u16::from_str_radix(&value, 2).ok())
    {
        return parts;
    }
    [
        (b"firstRow".as_slice(), FIRST_ROW),
        (b"lastRow", LAST_ROW),
        (b"firstColumn", FIRST_COLUMN),
        (b"lastColumn", LAST_COLUMN),
        (b"oddVBand", ODD_COLUMN),
        (b"evenVBand", EVEN_COLUMN),
        (b"oddHBand", ODD_ROW),
        (b"evenHBand", EVEN_ROW),
    ]
    .into_iter()
    .filter(|(name, _)| {
        attribute(start, name).is_some_and(|value| matches!(value.as_str(), "1" | "true" | "on"))
    })
    .fold(0, |parts, (_, bit)| parts | bit)
}

fn position(reader: &Reader<&[u8]>) -> usize {
    usize::try_from(reader.buffer_position()).unwrap_or(usize::MAX)
}

/// The first row of a table whose cells do not stand apart is a line tall with
/// nothing in it, although its cells hide their marks.
fn show_empty_row(row: &mut TableRow) {
    let empty = |cell: &TableCell| match cell.blocks.as_slice() {
        [Block::Paragraph(only)] => only.hidden && only.runs.is_empty(),
        [] => true,
        _ => false,
    };
    if row.cells.iter().all(empty) {
        for cell in row.cells.iter_mut().filter(|cell| cell.hides_mark) {
            if let Some(Block::Paragraph(only)) = cell.blocks.first_mut() {
                only.hidden = false;
            }
        }
    }
}

/// Settles what a table takes from its style.
fn finish_table(mut table: Table) -> Table {
    let direct = std::mem::take(&mut table.borders);
    // Word draws no borders for a table with neither a style nor its own
    // borders ("Normal Table").
    table.borders = if table.unknown_style {
        TableBorders::fallback_grid()
    } else {
        table.style.borders.clone()
    };
    table.borders.merge(&direct);
    for (own, style) in table.margins.iter_mut().zip(table.style.margins) {
        *own = own.or(style);
    }
    for row in &mut table.rows {
        for cell in &mut row.cells {
            for (own, row) in cell.margins.iter_mut().zip(row.margins) {
                *own = own.or(row);
            }
        }
    }
    let mut cells = table.rows.iter().flat_map(|row| &row.cells).peekable();
    if cells.peek().is_some() && cells.all(|cell| cell.asks_nothing) {
        // Word leaves the columns as `<w:tblGrid>` has them.
        table.fixed = true;
    }
    table.indent = table.indent.or(table.style.indent);
    table.alignment = table.alignment.or(table.style.centered);
    // A table whose text is in a frame stands in that frame.
    if table.anchor.is_none()
        && let Some(cell) = table.rows.first().and_then(|row| row.cells.first())
        && let Some(Block::Paragraph(first)) = cell.blocks.first()
        && let Some(frame) = first.style.frame.as_ref()
        && frame.drop_cap.is_none()
    {
        table.framed = true;
        table.anchor = Some(frame_anchor(frame));
        let cells = table.rows.iter_mut().flat_map(|row| &mut row.cells);
        for block in cells.flat_map(|cell| &mut cell.blocks) {
            if let Block::Paragraph(paragraph) = block {
                paragraph.style.frame = None;
            }
        }
    }
    table
}

/// The place of a frame as that of a floating object.
fn frame_anchor(frame: &super::styles::Frame) -> Anchor {
    let place = |relative: &str, text: &str, offset: f64, align: &Option<String>| Position {
        relative: if relative == "text" { text } else { relative }.to_owned(),
        offset,
        align: align.clone(),
        share: None,
    };
    let (across, down) = frame.space;
    Anchor {
        outline: Vec::new(),
        after: (0, 0),
        on_its_side: false,
        horizontal: place(
            &frame.horizontal,
            "column",
            frame.x,
            &frame.horizontal_align,
        ),
        vertical: place(&frame.vertical, "paragraph", frame.y, &frame.vertical_align),
        behind: false,
        level: 0,
        wrap: frame.wrap,
        distance: [down, across, down, across],
    }
}

fn table_width(start: &BytesStart<'_>) -> Option<TableWidth> {
    let value = attribute(start, b"w")?;
    if let Some(percent) = value.strip_suffix('%') {
        let share = percent.trim().parse::<f64>().ok()? / 100.0;
        return (share > 0.0).then(|| TableWidth::Share(share.min(10.0)));
    }
    let number = value.parse::<f64>().ok().filter(|value| *value > 0.0)?;
    match attribute(start, b"type").as_deref() {
        Some("pct") => Some(TableWidth::Share((number / 5_000.0).min(10.0))),
        Some("auto" | "nil") => None,
        _ => Some(TableWidth::Points((number / TWIPS_PER_POINT).min(1_584.0))),
    }
}

/// What the character grid of the last section adds to each character. The
/// section's properties stand after the paragraphs whose indents need it.
fn character_space(xml: &[u8]) -> f64 {
    let xml = String::from_utf8_lossy(xml);
    let Some((_, grid)) = xml.rsplit_once(":docGrid ") else {
        return 0.0;
    };
    let grid = grid.split('>').next().unwrap_or_default();
    let value = |name: &str| {
        let (_, rest) = grid.split_once(name)?;
        rest.trim_start_matches(['=', '"', '\''])
            .split(['"', '\''])
            .next()
    };
    if !matches!(value(":type"), Some("linesAndChars" | "snapToChars")) {
        return 0.0;
    }
    value(":charSpace")
        .and_then(|space| space.parse::<f64>().ok())
        .map_or(0.0, |space| (space / 4_096.0).clamp(-20.0, 50.0))
}

/// `<w:tblpPr>`.
fn table_anchor(start: &BytesStart<'_>) -> Anchor {
    let twips = |key: &[u8]| parse_f64(attribute(start, key), 0.0) / TWIPS_PER_POINT;
    let relative = |key: &[u8], text: &str, usual: &str| {
        match attribute(start, key).as_deref() {
            Some("page") => "page",
            Some("margin") => "margin",
            Some("text") => text,
            _ => usual,
        }
        .to_owned()
    };
    Anchor {
        outline: Vec::new(),
        after: (0, 0),
        on_its_side: false,
        horizontal: Position {
            relative: relative(b"horzAnchor", "column", "column"),
            offset: twips(b"tblpX"),
            align: attribute(start, b"tblpXSpec"),
            share: None,
        },
        vertical: Position {
            relative: relative(b"vertAnchor", "paragraph", "margin"),
            offset: twips(b"tblpY"),
            // Beside the text, a table has no top or bottom to stand at.
            align: attribute(start, b"tblpYSpec")
                .filter(|align| align != "inline")
                .filter(|_| attribute(start, b"vertAnchor").as_deref() != Some("text")),
            share: None,
        },
        behind: false,
        level: 0,
        wrap: Wrap::Square(Side::Both),
        distance: [
            twips(b"topFromText"),
            twips(b"leftFromText"),
            twips(b"bottomFromText"),
            twips(b"rightFromText"),
        ],
    }
}

/// `<w:trHeight>`: `atLeast`, the default, makes the height a minimum;
/// `auto` leaves the row to its text.
fn row_height_rule(start: &BytesStart<'_>) -> Option<(f64, bool)> {
    let height = parse_i64(attribute(start, b"val"), 0).clamp(0, 31_680) as f64 / TWIPS_PER_POINT;
    match attribute(start, b"hRule").as_deref() {
        Some("auto") => None,
        _ if height <= 0.0 => None,
        Some("exact") => Some((height, true)),
        _ => Some((height, false)),
    }
}

fn section_property(start: &BytesStart<'_>, name: &str, parent: &str, story: &mut Story) {
    let page = &mut story.page;
    let twips = |key: &[u8], default: i64| {
        parse_i64(attribute(start, key), default) as f64 / TWIPS_PER_POINT
    };
    match (parent, name) {
        ("pgBorders", _) => {
            let side = match name {
                "top" => 0,
                "left" | "start" => 1,
                "bottom" => 2,
                "right" | "end" => 3,
                _ => return,
            };
            let space = parse_f64(attribute(start, b"space"), 0.0).clamp(0.0, 31.0);
            page.borders[side] = border_line(start).map(|line: BorderLine| (line, space));
        }
        ("cols", "col") => {
            page.columns.each.push((twips(b"w", 0), twips(b"space", 0)));
        }
        (_, "pgBorders") => {
            page.borders_from_page = attribute(start, b"offsetFrom").as_deref() == Some("page");
        }
        ("footnotePr" | "endnotePr", "numFmt" | "numStart" | "numRestart") => {
            let kind = usize::from(parent == "endnotePr");
            let value = attribute(start, b"val").unwrap_or_default();
            page.note_numbers[kind].read(name, &value);
        }
        (_, "footnoteColumns") => {
            page.note_columns = parse_i64(attribute(start, b"val"), 0).clamp(0, 45) as usize;
        }
        (_, "cols") => {
            page.columns = Columns {
                count: parse_i64(attribute(start, b"num"), 1).clamp(1, 45) as usize,
                space: twips(b"space", 720).max(0.0),
                each: Vec::new(),
                equal: attribute(start, b"equalWidth")
                    .is_none_or(|value| !matches!(value.as_str(), "0" | "false" | "off")),
                separator: attribute(start, b"sep")
                    .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "on")),
            };
        }
        (_, "type") => {
            let kind = attribute(start, b"val");
            page.continuous = kind.as_deref() == Some("continuous");
            page.starts_odd = match kind.as_deref() {
                Some("oddPage") => Some(true),
                Some("evenPage") => Some(false),
                _ => None,
            };
        }
        (_, "pgNumType") => {
            page.number_start = attribute(start, b"start").and_then(|value| value.parse().ok());
            page.number_format = attribute(start, b"fmt");
        }
        (_, "lnNumType") => {
            let count = |name: &[u8], default: usize| {
                attribute(start, name)
                    .and_then(|value| value.parse::<usize>().ok())
                    .map_or(default, |value| value.min(32_767))
            };
            page.line_numbers = Some(LineNumbers {
                step: count(b"countBy", 0),
                start: count(b"start", 0),
                distance: match twips(b"distance", 0) {
                    distance if distance > 0.0 => distance,
                    // Word's "Auto".
                    _ => 18.0,
                },
                restart: match attribute(start, b"restart").as_deref() {
                    Some("continuous") => LineRestart::Never,
                    Some("newSection") => LineRestart::Section,
                    _ => LineRestart::Page,
                },
            })
            .filter(|numbers| numbers.step > 0);
        }
        (_, "pgSz") => {
            page.width = twips(b"w", 12_240);
            page.height = twips(b"h", 15_840);
        }
        (_, "pgMar") => {
            page.margin_top = twips(b"top", 1_440);
            page.margin_right = twips(b"right", 1_440);
            page.margin_bottom = twips(b"bottom", 1_440);
            page.margin_left = twips(b"left", 1_440) + twips(b"gutter", 0).max(0.0);
            page.header = twips(b"header", 720);
            page.footer = twips(b"footer", 720);
        }
        (_, "vAlign") => {
            page.vertical_align = match attribute(start, b"val").as_deref() {
                Some("center") => 0.5,
                Some("bottom") => 1.0,
                // `both` spreads the paragraphs over the page.
                _ => 0.0,
            };
        }
        (_, "docGrid") => {
            let kind = attribute(start, b"type");
            let kind = kind.as_deref();
            page.line_grid = matches!(kind, Some("lines" | "linesAndChars" | "snapToChars"))
                .then(|| parse_f64(attribute(start, b"linePitch"), 0.0) / TWIPS_PER_POINT)
                .filter(|pitch| pitch.is_finite() && (1.0..=200.0).contains(pitch));
            page.grid_in_cells = kind == Some("snapToChars");
            if matches!(kind, Some("linesAndChars" | "snapToChars")) {
                page.character_grid = true;
                page.character_space =
                    (parse_f64(attribute(start, b"charSpace"), 0.0) / 4_096.0).clamp(-20.0, 50.0);
            }
        }
        (_, "textDirection") => {
            let value = attribute(start, b"val").unwrap_or_default();
            page.flow = TextFlow::of_section(&value);
        }
        (_, "titlePg") => story.section_stories.title_page = toggle_value(start),
        (_, "headerReference" | "footerReference") => {
            let Some(id) = attribute(start, b"id") else {
                return;
            };
            let kind = attribute(start, b"type");
            let stories = &mut story.section_stories;
            let slot = match (name, kind.as_deref()) {
                ("headerReference", Some("first")) => &mut stories.header_first,
                ("headerReference", Some("even")) => &mut stories.header_even,
                ("headerReference", _) => &mut stories.header_default,
                (_, Some("first")) => &mut stories.footer_first,
                (_, Some("even")) => &mut stories.footer_even,
                _ => &mut stories.footer_default,
            };
            *slot = Some(id);
        }
        _ => {}
    }
}

fn unknown_direction(value: &str, place: &str) -> String {
    format!(
        "DOCX {place} text direction {value} is not supported; its text is laid out horizontally"
    )
}

fn push_section(
    ranges: &mut Vec<SectionRange>,
    end_block: usize,
    setup: PageSetup,
    mut stories: StoryReferences,
) {
    if let Some(previous) = ranges.last() {
        stories.inherit_references(&previous.stories);
    }
    if let Some(last) = ranges.last_mut()
        && last.end_block == end_block
    {
        last.setup = setup;
        last.stories = stories;
        return;
    }
    ranges.push(SectionRange {
        end_block,
        setup,
        stories,
    });
}

/// Complex fields (`fldChar` begin / separate / end) open at this point of a
/// story. Fields nest: the code of an `IF` or a `TOC` can hold other fields.
/// Text shows only in the cached result of every open field.
#[derive(Default)]
struct FieldStack {
    open: Vec<ComplexField>,
    /// `begin`s past [`MAX_OPEN_FIELDS`], matched by `end`s before any field
    /// on the stack closes.
    overflow: usize,
}

#[derive(Default)]
struct ComplexField {
    instruction: String,
    /// The text that Word left for a field in the code of another.
    result: String,
    /// The code holds a picture or a tab, which no text can stand for.
    rich: bool,
    /// A `<w:fldSimple>` in the code of another field.
    simple: bool,
    style: Option<StyleField>,
    separated: bool,
    page: bool,
    /// Whether it has the data of a check box.
    boxed: bool,
    /// The size of a `FORMCHECKBOX`, unless it is that of the text, and
    /// whether it is ticked.
    check_size: Option<f64>,
    ticked: Option<bool>,
}

impl ComplexField {
    fn is_check_box(&self) -> bool {
        self.instruction
            .split_whitespace()
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("FORMCHECKBOX"))
    }
}

/// Word nests fields a few levels deep; a file that opens more is cut off
/// rather than grown without bound.
const MAX_OPEN_FIELDS: usize = 64;
/// The longest field code kept. Only its first words are ever read.
const MAX_FIELD_INSTRUCTION_BYTES: usize = 4096;

impl FieldStack {
    /// Whether text here belongs to a field code, or to a `PAGE` result that
    /// the page number replaces. Every other cached result shows as Word
    /// last calculated it: a table of contents, a cross-reference, a date.
    fn hides_text(&self) -> bool {
        self.overflow > 0 || self.open.iter().any(|field| !field.separated || field.page)
    }

    /// Whether text here belongs to the code of a field.
    fn in_code(&self) -> bool {
        self.overflow == 0 && self.open.iter().any(|field| !field.separated)
    }

    /// Whether the last field stands in the code of another.
    fn is_nested(&self) -> bool {
        let outer = self.open.len().saturating_sub(1);
        self.open[..outer].iter().any(|field| !field.separated)
    }

    fn mark_rich(&mut self) {
        for field in self.open.iter_mut().filter(|field| !field.separated) {
            field.rich = true;
        }
    }

    /// The outermost `STYLEREF` that text here is the result of.
    fn style_field(&mut self) -> Option<&mut StyleField> {
        if self.overflow > 0 || self.open.iter().any(|field| !field.separated) {
            return None;
        }
        self.open.iter_mut().find_map(|field| field.style.as_mut())
    }

    /// Whether text here is in the result of a table of contents.
    fn in_contents(&self) -> bool {
        self.open.iter().any(|field| {
            field.separated
                && field
                    .instruction
                    .split_whitespace()
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case("TOC"))
        })
    }

    fn push_instruction(&mut self, text: &str) {
        if self.overflow > 0 {
            return;
        }
        let Some(field) = self.open.last_mut() else {
            return;
        };
        let place = if field.separated {
            &mut field.result
        } else {
            &mut field.instruction
        };
        if place.len() + text.len() <= MAX_FIELD_INSTRUCTION_BYTES {
            place.push_str(text);
        } else {
            field.rich = true;
        }
    }
}

/// The mark in the text for a field that counts pages.
fn page_field(instruction: &str) -> Option<String> {
    let mut words = instruction.split_whitespace();
    let kind = match words.next()?.to_ascii_uppercase().as_str() {
        "PAGE" => 'P',
        "NUMPAGES" => 'N',
        "SECTIONPAGES" => 'S',
        _ => return None,
    };
    let mut format = "";
    while let Some(word) = words.next() {
        let Some(name) = word.strip_prefix("\\*") else {
            continue;
        };
        let name = if name.is_empty() {
            words.next().unwrap_or_default()
        } else {
            name
        };
        let capital = name.starts_with(|letter: char| letter.is_ascii_uppercase());
        format = match (name.to_ascii_lowercase().as_str(), capital) {
            ("arabic", _) => "decimal",
            ("roman", false) => "lowerRoman",
            ("roman", true) => "upperRoman",
            ("alphabetic", false) => "lowerLetter",
            ("alphabetic", true) => "upperLetter",
            ("ordinal", _) => "ordinal",
            ("arabicdash", _) => "numberInDash",
            _ => format,
        };
    }
    Some(if kind == 'P' && format.is_empty() {
        PAGE_FIELD_MARKER.to_string()
    } else {
        format!("{COUNT_FIELD_START}{kind}{format}{COUNT_FIELD_END}")
    })
}

/// The style of the first paragraph in a table.
fn first_style(table: &Table) -> Option<&String> {
    match table.rows.first()?.cells.first()?.blocks.first()? {
        Block::Paragraph(paragraph) => Some(&paragraph.style_id),
        Block::Table(table) => first_style(table),
    }
}
