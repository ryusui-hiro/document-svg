use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::Path;

use base64::Engine;
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};
use crate::ir::{
    IDENTITY, LineCap, Matrix, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
};
use crate::ooxml::symbol_font::{symbol_font_bullet, symbol_font_text};
use crate::ooxml::vertical_text::{
    HORIZONTAL_IN_VERTICAL_END, HORIZONTAL_IN_VERTICAL_START, settle_horizontal_in_vertical,
    turn_node,
};
use crate::ooxml::{
    Relationships, ZipPackage, attribute, color_from_hex, decode_xml_reference, local_name,
    parse_f64, parse_i64, qualified_attribute, sniff_image_mime, text_advance_factor,
};

const TWIPS_PER_POINT: f64 = 20.0;
const EMU_PER_POINT: f64 = 12_700.0;
const DEFAULT_PAGE_WIDTH: f64 = 612.0;
const DEFAULT_PAGE_HEIGHT: f64 = 792.0;
const PAGE_FIELD_MARKER: &str = "\u{e000}DOCSVG_PAGE\u{e001}";
const PAGE_BREAK_MARKER: &str = "\u{e000}DOCSVG_BREAK\u{e001}";
const NOTE_FIELD_START: char = '\u{e100}';
const NOTE_FIELD_END: char = '\u{e101}';
/// Word's default tab stop interval, half an inch, when settings.xml has none.
const DEFAULT_TAB_STOP: f64 = 36.0;

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let package = ZipPackage::open(path, options.max_zip_entry_bytes)?;
    convert_package(package, options, sink)
}

pub(crate) fn convert_bytes(
    bytes: &[u8],
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let package = ZipPackage::from_bytes(bytes, options.max_zip_entry_bytes)?;
    convert_package(package, options, sink)
}

fn convert_package<R: Read + Seek>(
    mut package: ZipPackage<R>,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let document_part = "word/document.xml";
    if !package.contains(document_part) {
        return Err(Error::InvalidInput(
            "DOCX is missing word/document.xml".into(),
        ));
    }
    let styles = package
        .read_optional("word/styles.xml")?
        .map(|xml| Styles::parse(&xml, options.max_xml_events))
        .transpose()?
        .unwrap_or_default();
    let numbering = package
        .read_optional("word/numbering.xml")?
        .map(|xml| Numbering::parse(&xml, options.max_xml_events))
        .transpose()?
        .unwrap_or_default();
    let footnotes = package
        .read_optional("word/footnotes.xml")?
        .map(|xml| parse_notes(&xml, "footnote", &styles, options.max_xml_events))
        .transpose()?
        .unwrap_or_default();
    let endnotes = package
        .read_optional("word/endnotes.xml")?
        .map(|xml| parse_notes(&xml, "endnote", &styles, options.max_xml_events))
        .transpose()?
        .unwrap_or_default();
    let comments = package
        .read_optional("word/comments.xml")?
        .map(|xml| parse_notes(&xml, "comment", &styles, options.max_xml_events))
        .transpose()?
        .unwrap_or_default();
    let settings = package.read_optional("word/settings.xml")?;
    let default_tab = settings
        .as_deref()
        .map(|xml| parse_default_tab_stop(xml, options.max_xml_events))
        .transpose()?
        .flatten()
        .unwrap_or(DEFAULT_TAB_STOP);
    let even_and_odd_headers = settings
        .as_deref()
        .map(|xml| parse_even_and_odd_headers(xml, options.max_xml_events))
        .transpose()?
        .unwrap_or(false);
    let relationships = package.relationships(document_part, options.max_xml_events)?;
    let document_xml = package.read(document_part)?;
    let mut document = parse_document(
        &document_xml,
        &styles,
        &numbering,
        &relationships,
        document_part,
        &mut package,
        options.max_xml_events,
    )?;
    if !even_and_odd_headers {
        // Word uses the even-page header and footer only when settings.xml
        // turns them on. LibreOffice writes an empty "even" story into every
        // file, which would otherwise blank the header on every second page.
        for section in &mut document.section_ranges {
            section.stories.header_even = None;
            section.stories.footer_even = None;
        }
    }
    let mut story_ids = Vec::<(String, &'static str)>::new();
    for section in &document.section_ranges {
        for (id, kind) in section.stories.ids() {
            if !story_ids.iter().any(|(existing, _)| existing == id) {
                story_ids.push((id.to_owned(), kind));
            }
        }
    }
    for (story_id, story_kind) in story_ids {
        let Some(story_part) = relationships.target(&story_id, document_part) else {
            document
                .warnings
                .push(format!("{story_kind} relationship {story_id} is missing"));
            continue;
        };
        let Some(story_xml) = package.read_optional(&story_part)? else {
            document
                .warnings
                .push(format!("{story_kind} part {story_part} is missing"));
            continue;
        };
        let story_relationships = package.relationships(&story_part, options.max_xml_events)?;
        let story = parse_document(
            &story_xml,
            &styles,
            &numbering,
            &story_relationships,
            &story_part,
            &mut package,
            options.max_xml_events,
        )?;
        document.warnings.extend(
            story
                .warnings
                .into_iter()
                .map(|warning| format!("{story_kind}: {warning}")),
        );
        document.stories.insert(story_id, story.blocks);
    }
    render_document(
        document,
        &numbering,
        &footnotes,
        &endnotes,
        &comments,
        default_tab,
        sink,
        options.max_pages,
    )
}

/// `<w:defaultTabStop w:val>` from settings.xml, in points.
fn parse_default_tab_stop(xml: &[u8], max_events: usize) -> Result<Option<f64>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    for _ in 0..max_events {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start)
                if local_name(start.name().as_ref()) == b"defaultTabStop" =>
            {
                let points = parse_f64(attribute(&start, b"val"), 0.0) / TWIPS_PER_POINT;
                return Ok((points >= 1.0).then_some(points.min(1_584.0)));
            }
            Event::Eof => return Ok(None),
            _ => {}
        }
        buffer.clear();
    }
    Err(Error::LimitExceeded(
        "DOCX settings.xml event limit exceeded".into(),
    ))
}

/// `<w:evenAndOddHeaders/>` from settings.xml: whether even pages use their
/// own header and footer.
fn parse_even_and_odd_headers(xml: &[u8], max_events: usize) -> Result<bool> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    for _ in 0..max_events {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start)
                if local_name(start.name().as_ref()) == b"evenAndOddHeaders" =>
            {
                return Ok(toggle_value(&start));
            }
            Event::Eof => return Ok(false),
            _ => {}
        }
        buffer.clear();
    }
    Err(Error::LimitExceeded(
        "DOCX settings.xml event limit exceeded".into(),
    ))
}

fn parse_notes(
    xml: &[u8],
    element_name: &str,
    styles: &Styles,
    max_events: usize,
) -> Result<HashMap<String, Vec<Paragraph>>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut notes = HashMap::new();
    let mut note_id = None::<String>;
    let mut paragraphs = Vec::<Paragraph>::new();
    let mut paragraph = None::<Paragraph>;
    let mut run = None::<TextRun>;
    let mut text = String::new();
    let mut stack = Vec::<String>::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "DOCX {element_name}s.xml event limit exceeded"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if name == element_name {
                    let id = attribute(&start, b"id").unwrap_or_default();
                    if id.parse::<i64>().is_ok_and(|value| value >= 0) {
                        note_id = Some(id);
                        paragraphs.clear();
                    }
                } else if note_id.is_some() {
                    match name.as_str() {
                        "p" => paragraph = Some(Paragraph::default()),
                        "r" => run = Some(default_text_run(styles)),
                        "t" => text.clear(),
                        _ => apply_note_run_property(&start, &name, &stack, run.as_mut()),
                    }
                }
                stack.push(name);
            }
            Event::Empty(start) if note_id.is_some() => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                match name.as_str() {
                    "tab" => run
                        .get_or_insert_with(|| default_text_run(styles))
                        .text
                        .push('\t'),
                    "br" => run
                        .get_or_insert_with(|| default_text_run(styles))
                        .text
                        .push('\n'),
                    _ => apply_note_run_property(&start, &name, &stack, run.as_mut()),
                }
            }
            Event::Text(value)
                if note_id.is_some() && stack.last().is_some_and(|name| name == "t") =>
            {
                text.push_str(&value.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid DOCX note text: {error}"))
                })?);
            }
            Event::GeneralRef(reference)
                if note_id.is_some() && stack.last().is_some_and(|name| name == "t") =>
            {
                text.push_str(&decode_xml_reference(&reference, "DOCX note text")?);
            }
            Event::End(end) => {
                let qualified_name = end.name();
                let name = local_name(qualified_name.as_ref());
                if note_id.is_some() {
                    match name {
                        b"t" => {
                            run.get_or_insert_with(|| default_text_run(styles))
                                .text
                                .push_str(&text);
                            text.clear();
                        }
                        b"r" => {
                            if let (Some(paragraph), Some(run)) = (paragraph.as_mut(), run.take()) {
                                paragraph.runs.push(run);
                            }
                        }
                        b"p" => {
                            if let Some(mut finished) = paragraph.take() {
                                if let Some(run) = run.take() {
                                    finished.runs.push(run);
                                }
                                finished.style = styles.default.clone();
                                paragraphs.push(finished);
                            }
                        }
                        _ if name == element_name.as_bytes() => {
                            if let Some(id) = note_id.take() {
                                notes.insert(id, std::mem::take(&mut paragraphs));
                            }
                        }
                        _ => {}
                    }
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(notes)
}

fn apply_note_run_property(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    run: Option<&mut TextRun>,
) {
    let Some(run) = run else {
        return;
    };
    match name {
        "rFonts" => {
            apply_docx_run_fonts(run, start);
        }
        "sz" if stack.iter().any(|item| item == "rPr") => {
            run.font_size = parse_i64(attribute(start, b"val"), 18) as f64 / 2.0;
        }
        "b" => run.bold = toggle_value(start),
        "i" => run.italic = toggle_value(start),
        "u" => run.underline = underline_value(start),
        "strike" | "dstrike" => run.line_through = toggle_value(start),
        "vertAlign" => apply_docx_vertical_alignment(
            run,
            attribute(start, b"val").as_deref().unwrap_or_default(),
        ),
        "color" => {
            if let Some(color) = attribute(start, b"val")
                && color != "auto"
            {
                run.fill = Paint::solid(color_from_hex(&color, "#000000"));
            }
        }
        _ => {}
    }
}

fn docx_font_family(start: &quick_xml::events::BytesStart<'_>) -> Option<String> {
    let latin = attribute(start, b"ascii").or_else(|| attribute(start, b"hAnsi"));
    let east_asian = attribute(start, b"eastAsia");
    match (latin, east_asian) {
        (Some(latin), Some(east_asian)) if !latin.eq_ignore_ascii_case(&east_asian) => {
            Some(format!("{latin}, {east_asian}"))
        }
        (Some(latin), _) => Some(latin),
        (None, Some(east_asian)) => Some(east_asian),
        (None, None) => attribute(start, b"cs"),
    }
}

fn apply_docx_run_fonts(run: &mut TextRun, start: &quick_xml::events::BytesStart<'_>) {
    let latin = attribute(start, b"ascii").or_else(|| attribute(start, b"hAnsi"));
    let east_asian = attribute(start, b"eastAsia");
    if let Some(latin) = latin {
        run.font_family = if let Some(east_asian) = east_asian
            && !latin.eq_ignore_ascii_case(&east_asian)
        {
            format!("{latin}, {east_asian}")
        } else {
            latin
        };
    } else if let Some(east_asian) = east_asian
        && !run
            .font_family
            .split(',')
            .any(|font| font.trim().eq_ignore_ascii_case(&east_asian))
    {
        run.font_family = format!("{}, {east_asian}", run.font_family);
    }
}

#[derive(Clone, Debug)]
struct PageSetup {
    width: f64,
    height: f64,
    margin_top: f64,
    margin_right: f64,
    margin_bottom: f64,
    margin_left: f64,
    /// `<w:textDirection>` of the section: `tbRl` is Japanese or Chinese
    /// vertical writing, set in columns read top to bottom and right to left;
    /// `lrTbV` is horizontal with East Asian characters turned.
    flow: TextFlow,
}

/// Word stops at 22 inches a side; this leaves room for any real page while
/// keeping a hostile `pgSz` from making a page no renderer will allocate.
const MAX_PAGE_POINTS: f64 = 14_400.0;

impl PageSetup {
    /// Keeps the page drawable and its margins on it. Returns whether
    /// anything had to change.
    fn bound(&mut self) -> bool {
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
        self.margin_top = self.margin_top.clamp(-half_height, half_height);
        self.margin_bottom = self.margin_bottom.clamp(-half_height, half_height);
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
            flow: TextFlow::Horizontal,
        }
    }
}

impl PageSetup {
    /// The page as the vertical layout sees it: turned a quarter
    /// anticlockwise, so that a column read top to bottom is a line read left
    /// to right and the columns follow one another down the turned page. The
    /// physical top margin is where a line starts, the right margin is where
    /// the first line sits, and the left margin is the foot of the page.
    fn turned(&self) -> Self {
        Self {
            width: self.height,
            height: self.width,
            margin_top: self.margin_right,
            margin_right: self.margin_bottom,
            margin_bottom: self.margin_left,
            margin_left: self.margin_top,
            flow: self.flow,
        }
    }

    fn vertical(&self) -> bool {
        self.flow == TextFlow::Downward
    }

    /// The setup the body is laid out in: the page itself, or the turned page
    /// for a vertical section.
    fn flow(&self) -> Self {
        if self.vertical() {
            self.turned()
        } else {
            self.clone()
        }
    }

    /// Carries a point of the turned page onto the physical one: the turned
    /// page's top left corner is the physical top right, its lines run down
    /// the page and its line after line runs to the left.
    fn turn_matrix(&self) -> Matrix {
        [0.0, 1.0, -1.0, 0.0, self.width, 0.0]
    }
}

/// `<w:spacing w:line w:lineRule>`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LineSpacing {
    /// `auto`: a multiple of the font's single line height.
    Multiple(f64),
    /// `exact`: every line is this many points tall.
    Exact(f64),
    /// `atLeast`: single spacing, but never less than this many points.
    AtLeast(f64),
}

/// A font's single line height, and how far below a line's top its
/// baseline sits, as fractions of the font size: the metrics Word and
/// LibreOffice lay lines out with. Arial, Helvetica, Times and their
/// metric-compatible stand-ins share one set; Calibri's is taller.
fn single_line(family: &str) -> (f64, f64) {
    let family = family.to_ascii_lowercase();
    if family.contains("calibri") || family.contains("carlito") {
        (1.22, 0.952)
    } else {
        (1.15, 0.905)
    }
}

/// How tall a line set in `size` points of `family` is under `spacing`, and
/// how far below the line's top its baseline sits. A multiple adds its room
/// below the text; an exact or minimum height adds it above.
fn line_metrics(spacing: LineSpacing, size: f64, family: &str) -> (f64, f64) {
    let (single, ascent) = single_line(family);
    let natural = size * single;
    match spacing {
        LineSpacing::Multiple(multiple) => (natural * multiple, size * ascent),
        LineSpacing::AtLeast(minimum) => {
            let height = natural.max(minimum);
            (height, size * ascent + (height - natural))
        }
        LineSpacing::Exact(height) => (height, height - size * EXACT_LINE_DESCENT),
    }
}

/// The size and face a line's height comes from: its largest run.
fn line_font(runs: &[TextRun]) -> (f64, &str) {
    runs.iter().fold((0.0f64, ""), |(size, family), run| {
        if run.font_size > size {
            (run.font_size, run.font_family.as_str())
        } else {
            (size, family)
        }
    })
}

/// Word's default left and right cell margin, 108 twips. Cells have no top
/// or bottom margin unless the table sets one.
const CELL_MARGIN: f64 = 5.4;
/// The border the reader draws between rows, which a row's height includes.
const CELL_BORDER: f64 = 0.5;

/// Where the baseline sits above the bottom of an exactly spaced line, in
/// ems: Word ends the line box at the font's descent.
const EXACT_LINE_DESCENT: f64 = 0.212;
/// Word's own limit on tab stops in one paragraph.
const MAX_TAB_STOPS: usize = 64;

#[derive(Clone, Debug, Default)]
struct ParagraphStyle {
    font_family: Option<String>,
    font_size: Option<f64>,
    bold: Option<bool>,
    italic: Option<bool>,
    /// `<w:u>`: any underline but `none`.
    underline: Option<bool>,
    /// `<w:strike>` or `<w:dstrike>`.
    strike: Option<bool>,
    color: Option<String>,
    alignment: Option<TextAnchor>,
    space_before: Option<f64>,
    space_after: Option<f64>,
    line_spacing: Option<LineSpacing>,
    left_indent: Option<f64>,
    right_indent: Option<f64>,
    first_line_indent: Option<f64>,
    /// Custom tab stops from `<w:tabs>`, sorted by position.
    tabs: Vec<TabStop>,
    /// `<w:framePr>`: the paragraph sits in a frame at its own place.
    frame: Option<Frame>,
    /// `<w:vanish>`: hidden text, which Word does not print.
    hidden: Option<bool>,
    /// `<w:caps>` or `<w:smallCaps>`: lower-case letters print as capitals.
    caps: Option<bool>,
    /// `<w:bidi>`: a right-to-left paragraph, as in Arabic or Hebrew.
    bidi: Option<bool>,
    /// `<w:textDirection>` of the paragraph. Word uses it only for a
    /// paragraph in a frame ([MS-OI29500] on §17.3.1.41), and so does this
    /// layout.
    text_direction: Option<TextFlow>,
}

/// Where a framed paragraph sits, in points, and what the position is
/// measured from.
#[derive(Clone, Debug, PartialEq)]
struct Frame {
    x: f64,
    y: f64,
    width: f64,
    /// `w:h` with `w:hRule`: the frame's height and whether it is exact
    /// rather than a minimum. `auto`, the default, leaves it to the text.
    height: Option<(f64, bool)>,
    horizontal: String,
    vertical: String,
}

/// One `<w:tab>` inside `<w:tabs>`.
#[derive(Clone, Debug, PartialEq)]
struct TabStop {
    /// Points from the start of the text column (the page margin, or a table
    /// cell's text area), not from the paragraph's own indent.
    position: f64,
    kind: TabKind,
    leader: TabLeader,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabKind {
    Left,
    Center,
    Right,
    Decimal,
    /// `clear` removes an inherited stop at the same position.
    Clear,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TabLeader {
    #[default]
    None,
    Dot,
    Hyphen,
    Underscore,
}

impl ParagraphStyle {
    /// Where the lines sit. Word reads `w:jc` from the start of the text, so
    /// in a right-to-left paragraph `left` and `start` mean the right side.
    fn anchor(&self) -> TextAnchor {
        match (
            self.alignment.unwrap_or(TextAnchor::Start),
            self.right_to_left(),
        ) {
            (TextAnchor::Start, true) => TextAnchor::End,
            (TextAnchor::End, true) => TextAnchor::Start,
            (anchor, _) => anchor,
        }
    }

    fn right_to_left(&self) -> bool {
        self.bidi == Some(true)
    }

    fn merge(&mut self, other: &Self) {
        macro_rules! inherit {
            ($field:ident) => {
                if other.$field.is_some() {
                    self.$field.clone_from(&other.$field);
                }
            };
        }
        inherit!(font_family);
        inherit!(font_size);
        inherit!(bold);
        inherit!(italic);
        inherit!(underline);
        inherit!(strike);
        inherit!(color);
        inherit!(alignment);
        inherit!(space_before);
        inherit!(space_after);
        inherit!(line_spacing);
        inherit!(left_indent);
        inherit!(right_indent);
        inherit!(first_line_indent);
        inherit!(frame);
        inherit!(hidden);
        inherit!(caps);
        inherit!(bidi);
        inherit!(text_direction);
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
}

#[derive(Clone, Debug)]
struct Styles {
    default: ParagraphStyle,
    by_id: HashMap<String, ParagraphStyle>,
    based_on: HashMap<String, String>,
    /// `<w:tblBorders>` of each table style.
    table_borders: HashMap<String, TableBorders>,
}

impl Default for Styles {
    fn default() -> Self {
        Self {
            default: ParagraphStyle {
                font_family: Some(
                    "Calibri, Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif".into(),
                ),
                font_size: Some(11.0),
                color: Some("#000000".into()),
                space_after: Some(8.0),
                line_spacing: Some(LineSpacing::Multiple(1.0)),
                ..ParagraphStyle::default()
            },
            by_id: HashMap::new(),
            based_on: HashMap::new(),
            table_borders: HashMap::new(),
        }
    }
}

impl Styles {
    fn parse(xml: &[u8], max_events: usize) -> Result<Self> {
        let mut styles = Self::default();
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut buffer = Vec::new();
        let mut stack = Vec::<String>::new();
        let mut current_id = None::<String>;
        let mut current_based_on = None::<String>;
        let mut current = ParagraphStyle::default();
        let mut current_borders = TableBorders::default();
        let mut in_defaults = false;
        let mut events = 0usize;
        loop {
            events += 1;
            if events > max_events {
                return Err(Error::LimitExceeded(
                    "styles.xml event limit exceeded".into(),
                ));
            }
            match reader.read_event_into(&mut buffer)? {
                Event::Start(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    if name == "style" {
                        current_id = attribute(&start, b"styleId");
                        current_based_on = None;
                        current = ParagraphStyle::default();
                        current_borders = TableBorders::default();
                    } else if name == "docDefaults" {
                        in_defaults = true;
                    } else if name == "basedOn" && current_id.is_some() {
                        current_based_on = attribute(&start, b"val");
                    }
                    if stack.last().is_some_and(|item| item == "tblBorders")
                        && !stack.iter().any(|item| item == "tblStylePr")
                    {
                        current_borders.apply(&start, &name);
                    }
                    apply_style_property(&start, &name, &stack, &mut current);
                    stack.push(name);
                }
                Event::Empty(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    if name == "basedOn" && current_id.is_some() {
                        current_based_on = attribute(&start, b"val");
                    }
                    // Only the style's own table properties: a conditional
                    // `<w:tblStylePr>` (header row, banding) is not modelled.
                    if stack.last().is_some_and(|item| item == "tblBorders")
                        && !stack.iter().any(|item| item == "tblStylePr")
                    {
                        current_borders.apply(&start, &name);
                    }
                    apply_style_property(&start, &name, &stack, &mut current);
                }
                Event::End(end) => {
                    match local_name(end.name().as_ref()) {
                        b"style" => {
                            if let Some(id) = current_id.take() {
                                if let Some(parent) = current_based_on.take() {
                                    styles.based_on.insert(id.clone(), parent);
                                }
                                if !current_borders.is_empty() {
                                    styles
                                        .table_borders
                                        .insert(id.clone(), std::mem::take(&mut current_borders));
                                }
                                styles.by_id.insert(id, current.clone());
                            }
                        }
                        b"docDefaults" => {
                            styles.default.merge(&current);
                            current = ParagraphStyle::default();
                            in_defaults = false;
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
        let _ = in_defaults;
        Ok(styles)
    }

    /// The borders a table style and the styles it is based on give, or
    /// `None` when no style of that name exists.
    fn resolve_table_borders(&self, id: &str) -> Option<TableBorders> {
        if !self.by_id.contains_key(id) {
            return None;
        }
        let mut chain = Vec::new();
        let mut current = id;
        let mut visited = HashSet::new();
        while visited.insert(current.to_owned()) && chain.len() < 32 {
            if let Some(borders) = self.table_borders.get(current) {
                chain.push(borders);
            }
            let Some(parent) = self.based_on.get(current) else {
                break;
            };
            current = parent;
        }
        let mut result = TableBorders::default();
        for borders in chain.into_iter().rev() {
            result.merge(borders);
        }
        Some(result)
    }

    fn resolve(&self, id: &str) -> ParagraphStyle {
        let mut result = self.default.clone();
        let mut chain = Vec::new();
        let mut current = id;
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
        for style in chain.into_iter().rev() {
            result.merge(style);
        }
        result
    }
}

#[derive(Clone, Debug, Default)]
struct Numbering {
    instances: HashMap<String, String>,
    levels: HashMap<(String, usize), NumberLevel>,
}

#[derive(Clone, Debug)]
struct NumberLevel {
    format: String,
    text: String,
    start: usize,
    left_indent: Option<f64>,
    hanging_indent: Option<f64>,
    /// The font of the level's `<w:rPr>`, which draws a bullet such as
    /// Word's default Symbol `U+F0B7`.
    font: Option<String>,
    /// `<w:suff>`: what follows the number. Word's default is a tab, which
    /// takes the text to the hanging indent.
    suffix: &'static str,
}

impl Default for NumberLevel {
    fn default() -> Self {
        Self {
            format: "decimal".into(),
            text: "%1.".into(),
            start: 1,
            left_indent: None,
            hanging_indent: None,
            font: None,
            suffix: "\t",
        }
    }
}

impl Numbering {
    fn parse(xml: &[u8], max_events: usize) -> Result<Self> {
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut buffer = Vec::new();
        let mut result = Self::default();
        let mut abstract_id = None::<String>;
        let mut level = None::<(usize, NumberLevel)>;
        let mut number_id = None::<String>;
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
                    match local_name(start.name().as_ref()) {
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
                                    parse_i64(attribute(&start, b"val"), 1).max(1) as usize;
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
                                level.hanging_indent = attribute(&start, b"hanging")
                                    .and_then(|value| value.parse::<f64>().ok())
                                    .map(|value| value / TWIPS_PER_POINT);
                            }
                        }
                        b"rFonts" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.font = attribute(&start, b"ascii")
                                    .or_else(|| attribute(&start, b"hAnsi"));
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
                    b"lvl" => {
                        if let (Some(abstract_id), Some((level_index, level))) =
                            (abstract_id.as_ref(), level.take())
                        {
                            result
                                .levels
                                .insert((abstract_id.clone(), level_index), level);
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
        Ok(result)
    }

    fn level(&self, number_id: &str, level: usize) -> Option<&NumberLevel> {
        let abstract_id = self.instances.get(number_id)?;
        self.levels
            .get(&(abstract_id.clone(), level))
            .or_else(|| self.levels.get(&(abstract_id.clone(), 0)))
    }

    fn marker(
        &self,
        number_id: &str,
        level: usize,
        counters: &mut HashMap<(String, usize), usize>,
    ) -> Option<String> {
        let specification = self.level(number_id, level)?;
        counters.retain(|(id, item_level), _| id != number_id || *item_level <= level);
        let counter = counters
            .entry((number_id.to_owned(), level))
            .or_insert(specification.start.saturating_sub(1));
        *counter += 1;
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
                .get(&(number_id.to_owned(), referenced_level))
                .copied()
                .unwrap_or(referenced.start);
            marker = marker.replace(&placeholder, &format_list_number(value, &referenced.format));
        }
        Some(marker)
    }
}

fn format_list_number(value: usize, format: &str) -> String {
    match format {
        "lowerLetter" => alphabetic_number(value, false),
        "upperLetter" => alphabetic_number(value, true),
        "lowerRoman" => roman_number(value).to_ascii_lowercase(),
        "upperRoman" => roman_number(value),
        _ => value.to_string(),
    }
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

fn apply_style_property(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    style: &mut ParagraphStyle,
) {
    match name {
        "rFonts" => {
            style.font_family = docx_font_family(start);
        }
        "sz" if stack
            .iter()
            .any(|item| matches!(item.as_str(), "rPr" | "rPrDefault")) =>
        {
            style.font_size = Some(parse_i64(attribute(start, b"val"), 22) as f64 / 2.0);
        }
        "b" => style.bold = Some(toggle_value(start)),
        "i" => style.italic = Some(toggle_value(start)),
        "u" if stack.iter().any(|item| item == "rPr") && !in_paragraph_mark(stack) => {
            style.underline = Some(underline_value(start));
        }
        "strike" | "dstrike"
            if stack.iter().any(|item| item == "rPr") && !in_paragraph_mark(stack) =>
        {
            style.strike = Some(toggle_value(start));
        }
        "vanish" if stack.iter().any(|item| item == "rPr") && !in_paragraph_mark(stack) => {
            style.hidden = Some(toggle_value(start));
        }
        "caps" | "smallCaps" if stack.iter().any(|item| item == "rPr") => {
            style.caps = Some(toggle_value(start));
        }
        "color" => {
            if let Some(value) = attribute(start, b"val")
                && value != "auto"
            {
                style.color = Some(color_from_hex(&value, "#000000"));
            }
        }
        "jc" => {
            style.alignment = Some(match attribute(start, b"val").as_deref() {
                Some("center") => TextAnchor::Middle,
                Some("right" | "end") => TextAnchor::End,
                _ => TextAnchor::Start,
            });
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
            style.space_before = attribute(start, b"before")
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value / TWIPS_PER_POINT);
            style.space_after = attribute(start, b"after")
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value / TWIPS_PER_POINT);
            let rule = attribute(start, b"lineRule");
            style.line_spacing = attribute(start, b"line")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .map(|value| match rule.as_deref() {
                    Some("exact") => LineSpacing::Exact((value / TWIPS_PER_POINT).max(1.0)),
                    Some("atLeast") => LineSpacing::AtLeast((value / TWIPS_PER_POINT).max(0.0)),
                    _ => LineSpacing::Multiple((value / 240.0).max(0.8)),
                });
        }
        "textDirection" if stack.iter().any(|item| item == "pPr") => {
            style.text_direction =
                attribute(start, b"val").and_then(|value| TextFlow::from_value(&value));
        }
        "framePr" => {
            let twips = |key: &[u8]| {
                attribute(start, key)
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite())
                    .map_or(0.0, |value| value / TWIPS_PER_POINT)
            };
            style.frame = Some(Frame {
                x: twips(b"x"),
                y: twips(b"y"),
                width: twips(b"w"),
                height: match attribute(start, b"hRule").as_deref() {
                    _ if twips(b"h") <= 0.0 => None,
                    Some("exact") => Some((twips(b"h"), true)),
                    Some("atLeast") => Some((twips(b"h"), false)),
                    _ => None,
                },
                horizontal: attribute(start, b"hAnchor").unwrap_or_else(|| "text".into()),
                vertical: attribute(start, b"vAnchor").unwrap_or_else(|| "text".into()),
            });
        }
        "ind" => {
            style.left_indent = attribute(start, b"left")
                .or_else(|| attribute(start, b"start"))
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value / TWIPS_PER_POINT);
            style.right_indent = attribute(start, b"right")
                .or_else(|| attribute(start, b"end"))
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value / TWIPS_PER_POINT);
            style.first_line_indent = attribute(start, b"firstLine")
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value / TWIPS_PER_POINT);
        }
        _ => {}
    }
}

#[derive(Clone, Debug, Default)]
struct Paragraph {
    runs: Vec<TextRun>,
    style: ParagraphStyle,
    page_break_before: bool,
    images: Vec<InlineImage>,
    numbering_id: String,
    numbering_level: usize,
    text_boxes: Vec<FloatingTextBox>,
}

#[derive(Clone, Debug)]
struct InlineImage {
    href: String,
    /// A chart (`<c:chart>` in the drawing) drawn from its cached values in
    /// place of a picture; `href` is then empty.
    chart: Option<crate::ooxml::chart::ChartData>,
    /// `behindDoc`: drawn under the text and the other drawings.
    behind: bool,
    width: f64,
    height: f64,
    alt_text: String,
    floating: bool,
    x: f64,
    y: f64,
    horizontal_relative: String,
    vertical_relative: String,
}

#[derive(Clone, Debug)]
struct FloatingTextBox {
    paragraphs: Vec<Paragraph>,
    width: f64,
    height: f64,
    x: f64,
    y: f64,
    horizontal_relative: String,
    vertical_relative: String,
    fill: Paint,
    stroke: Stroke,
    alt_text: String,
    floating: bool,
    /// The left, top and right insets its `bodyPr` names, in points.
    insets: Option<[f64; 3]>,
}

impl Default for FloatingTextBox {
    fn default() -> Self {
        Self {
            paragraphs: Vec::new(),
            width: 144.0,
            height: 72.0,
            x: 0.0,
            y: 0.0,
            horizontal_relative: "paragraph".into(),
            vertical_relative: "paragraph".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint: Paint::solid("#808080"),
                width: 0.75,
                miter_limit: 10.0,
                ..Stroke::default()
            },
            alt_text: String::new(),
            floating: true,
            insets: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Table {
    rows: Vec<TableRow>,
    grid_widths: Vec<f64>,
    /// `<w:tblStyle>`.
    style_id: Option<String>,
    /// Direct `<w:tblBorders>` while parsing; the resolved borders, style
    /// included, once the table has ended.
    borders: TableBorders,
}

/// One border edge: a colour and a width in points.
#[derive(Clone, Debug, PartialEq)]
struct BorderLine {
    color: String,
    width: f64,
}

/// Each edge is `None` when unspecified and `Some(None)` when the document
/// says there is no line (`w:val="nil"` or `"none"`).
#[derive(Clone, Debug, Default, PartialEq)]
struct TableBorders {
    top: Option<Option<BorderLine>>,
    left: Option<Option<BorderLine>>,
    bottom: Option<Option<BorderLine>>,
    right: Option<Option<BorderLine>>,
    inside_horizontal: Option<Option<BorderLine>>,
    inside_vertical: Option<Option<BorderLine>>,
}

impl TableBorders {
    fn merge(&mut self, other: &Self) {
        for (target, source) in [
            (&mut self.top, &other.top),
            (&mut self.left, &other.left),
            (&mut self.bottom, &other.bottom),
            (&mut self.right, &other.right),
            (&mut self.inside_horizontal, &other.inside_horizontal),
            (&mut self.inside_vertical, &other.inside_vertical),
        ] {
            if source.is_some() {
                target.clone_from(source);
            }
        }
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The thin grey grid the reader drew before borders were read, kept for
    /// a table whose named style is not in the package.
    fn fallback_grid() -> Self {
        let line = Some(Some(BorderLine {
            color: "#808080".into(),
            width: 0.5,
        }));
        Self {
            top: line.clone(),
            left: line.clone(),
            bottom: line.clone(),
            right: line.clone(),
            inside_horizontal: line.clone(),
            inside_vertical: line,
        }
    }

    /// Records a `<w:top>`, `<w:insideH>` or similar edge element.
    fn apply(&mut self, start: &quick_xml::events::BytesStart<'_>, name: &str) {
        let slot = match name {
            "top" => &mut self.top,
            "left" | "start" => &mut self.left,
            "bottom" => &mut self.bottom,
            "right" | "end" => &mut self.right,
            "insideH" => &mut self.inside_horizontal,
            "insideV" => &mut self.inside_vertical,
            _ => return,
        };
        let value = attribute(start, b"val").unwrap_or_default();
        *slot = Some(if matches!(value.as_str(), "nil" | "none" | "") {
            None
        } else {
            let color = attribute(start, b"color")
                .filter(|color| !color.eq_ignore_ascii_case("auto"))
                .map_or_else(
                    || "#000000".into(),
                    |color| color_from_hex(&color, "#000000"),
                );
            // `sz` is in eighths of a point; Word draws at least a quarter.
            let width = (parse_f64(attribute(start, b"sz"), 4.0) / 8.0).clamp(0.25, 12.0);
            Some(BorderLine { color, width })
        });
    }
}

#[derive(Clone, Debug, Default)]
struct TableRow {
    cells: Vec<TableCell>,
    /// `<w:trHeight>`: the row's height in points, and whether it is exact
    /// rather than a minimum.
    height: Option<(f64, bool)>,
    /// `<w:tblHeader>`: the row repeats at the top of each page the table
    /// continues on, when it is one of the table's leading rows.
    header: bool,
}

/// `<w:vMerge>`: a cell merged with the cells below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VerticalMerge {
    /// The top cell of the merged block, which holds its text.
    Restart,
    /// A cell under it, which Word leaves blank.
    Continue,
}

/// `<w:vAlign>`: where the text sits in a cell taller than it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CellAlign {
    #[default]
    Top,
    Center,
    Bottom,
}

#[derive(Clone, Debug, Default)]
struct TableCell {
    paragraphs: Vec<Paragraph>,
    width: Option<f64>,
    fill: Option<String>,
    grid_span: usize,
    /// `<w:tcBorders>`, which win over the table's own borders.
    borders: TableBorders,
    vertical_merge: Option<VerticalMerge>,
    vertical_align: CellAlign,
    /// `<w:textDirection>` of the cell, when it names one this layout sets.
    direction: Option<TextFlow>,
}

/// Which way the lines of a block of text run: `w:textDirection`, in the
/// Transitional names and the Strict ones that mean the same. Strict names
/// the way the lines follow one another: `tb` is `lrTb`, `rl` is `tbRl`,
/// `lr` is `btLr`, and `tbV`, `rlV` and `lrV` are `lrTbV`, `tbRlV` and
/// `tbLrV` ([MS-OI29500] 2.1.1594 on §17.18.93 ST_TextDirection;
/// LibreOffice reads them the same way).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TextFlow {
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
    fn from_value(value: &str) -> Option<Self> {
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
    /// vertical writing and `lrTbV` (`tbV`) at section level; it does not
    /// respect `btLr`, `rlV` (`tbRlV`) or `lrV` (`tbLrV`) there and lays such
    /// a section out horizontally ([MS-OI29500] on §17.18.93, notes b to d).
    fn of_section(value: &str) -> Self {
        match value {
            "tbRl" | "rl" => Self::Downward,
            "lrTbV" | "tbV" => Self::HorizontalTurnedEastAsian,
            _ => Self::Horizontal,
        }
    }

    fn value(self) -> &'static str {
        match self {
            Self::Horizontal => "lrTb",
            Self::HorizontalTurnedEastAsian => "lrTbV",
            Self::Downward => "tbRl",
            Self::DownwardLeftToRight => "tbLrV",
            Self::Upward => "btLr",
        }
    }

    /// The text is laid out turned on its side.
    fn turned(self) -> bool {
        matches!(
            self,
            Self::Downward | Self::DownwardLeftToRight | Self::Upward
        )
    }

    /// Kana and kanji stand at a quarter turn back from the line: upright in
    /// vertical text, lying in `lrTbV`.
    fn turns_east_asian(self) -> bool {
        matches!(
            self,
            Self::Downward | Self::DownwardLeftToRight | Self::HorizontalTurnedEastAsian
        )
    }

    /// The lines follow one another the other way across the turned frame.
    fn lines_reversed(self) -> bool {
        self == Self::DownwardLeftToRight
    }

    /// Carries the cell's turned frame, laid out from (0, 0), onto the page
    /// at the cell whose top left corner is (`x`, `y`).
    fn cell_matrix(self, x: f64, y: f64, width: f64, height: f64) -> Matrix {
        match self {
            Self::Horizontal | Self::HorizontalTurnedEastAsian => IDENTITY,
            Self::Downward | Self::DownwardLeftToRight => [0.0, 1.0, -1.0, 0.0, x + width, y],
            Self::Upward => [0.0, -1.0, 1.0, 0.0, x, y + height],
        }
    }
}

#[derive(Clone, Debug)]
enum Block {
    Paragraph(Box<Paragraph>),
    Table(Box<Table>),
}

#[derive(Clone, Debug)]
struct DocumentModel {
    page: PageSetup,
    blocks: Vec<Block>,
    section_ranges: Vec<SectionRange>,
    stories: HashMap<String, Vec<Block>>,
    warnings: Vec<String>,
}

#[derive(Clone, Debug)]
struct SectionRange {
    end_block: usize,
    setup: PageSetup,
    stories: StoryReferences,
}

#[derive(Clone, Debug, Default)]
struct StoryReferences {
    header_default: Option<String>,
    header_first: Option<String>,
    header_even: Option<String>,
    footer_default: Option<String>,
    footer_first: Option<String>,
    footer_even: Option<String>,
    title_page: bool,
}

impl StoryReferences {
    fn inherit_references(&mut self, previous: &Self) {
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

    fn ids(&self) -> impl Iterator<Item = (&str, &'static str)> {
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

#[allow(clippy::too_many_arguments)]
fn parse_document(
    xml: &[u8],
    styles: &Styles,
    numbering: &Numbering,
    relationships: &Relationships,
    document_part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    max_events: usize,
) -> Result<DocumentModel> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut page = PageSetup::default();
    let mut blocks = Vec::new();
    let mut section_ranges = Vec::<SectionRange>::new();
    let mut section_stories = StoryReferences::default();
    let mut section_after_paragraph = None::<(PageSetup, StoryReferences)>;
    let mut paragraph = None::<Paragraph>;
    let mut run = None::<TextRun>;
    let mut direct_paragraph_style = ParagraphStyle::default();
    let mut run_effects = RunEffects::default();
    // Text of a `w:ruby` reading (`w:rt`). Word stores the reading before its
    // base; it is drawn after the base, in parentheses, once `w:ruby` ends.
    let mut ruby_reading = String::new();
    let mut style_id = String::new();
    let mut text = String::new();
    let mut table = None::<Table>;
    // Tables inside a table cell are read as paragraphs of that cell; their
    // own table, row and cell properties are not applied to the outer table.
    let mut nested_tables = 0usize;
    let mut no_table = None::<Table>;
    let mut no_cell = None::<TableCell>;
    let mut row = None::<TableRow>;
    let mut cell = None::<TableCell>;
    let mut image_relationship_id = String::new();
    let mut chart_relationship_id = String::new();
    let mut image_width = 0.0;
    let mut image_height = 0.0;
    let mut image_alt_text = String::new();
    let mut image_floating = false;
    let mut image_behind = false;
    let mut image_x = 0.0;
    let mut image_y = 0.0;
    let mut image_horizontal_relative = String::new();
    let mut image_vertical_relative = String::new();
    let mut position_capture = None::<bool>;
    let mut position_text = String::new();
    // Complex fields open so far, innermost last. Text shows only in the
    // cached result of every open field: what comes before `separate` is the
    // field code, and that includes the results of fields nested in it.
    let mut fields = FieldStack::default();
    // A `<w:fldSimple w:instr="PAGE">` with a cached result inside it.
    let mut simple_page_field = false;
    // A PAGE field's number is placed in the first run of its cached result,
    // so it takes that run's formatting rather than the field code's.
    let mut page_field_pending = false;
    let mut text_box = None::<FloatingTextBox>;
    let mut text_box_has_content = false;
    let mut paragraph_context_stack =
        Vec::<(Option<Paragraph>, Option<TextRun>, ParagraphStyle, String)>::new();
    let mut alternate_choices = Vec::<bool>::new();
    let mut warnings = Vec::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "document.xml exceeds {max_events} XML events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if stack
                    .iter()
                    .any(|item| matches!(item.as_str(), "oMath" | "oMathPara"))
                    && matches!(
                        name.as_str(),
                        "acc"
                            | "bar"
                            | "box"
                            | "eqArr"
                            | "func"
                            | "groupChr"
                            | "limLow"
                            | "limUpp"
                            | "m"
                            | "nary"
                    )
                {
                    warnings.push(format!(
                        "DOCX OMML element {name} is rendered as linear text"
                    ));
                }
                apply_section_story_property(&start, &name, &stack, &mut section_stories);
                if name == "textDirection"
                    && let Some(warning) = text_direction_warning(&start, &stack, nested_tables > 0)
                {
                    warnings.push(warning);
                }
                if name == "AlternateContent" {
                    alternate_choices.push(false);
                } else if name == "Choice"
                    && attribute(&start, b"Requires").is_some_and(|value| {
                        value
                            .split_whitespace()
                            .any(|requirement| requirement == "wps")
                    })
                    && let Some(choice) = alternate_choices.last_mut()
                {
                    *choice = true;
                }
                if alternate_choices.last().copied().unwrap_or(false)
                    && (name == "Fallback" || stack.iter().any(|item| item == "Fallback"))
                {
                    stack.push(name);
                    buffer.clear();
                    continue;
                }
                match name.as_str() {
                    "tbl" if table.is_some() => {
                        if nested_tables == 0
                            && !warnings
                                .iter()
                                .any(|warning: &String| warning.starts_with("DOCX tables inside"))
                        {
                            warnings.push(
                                "DOCX tables inside table cells are shown as paragraphs of the cell"
                                    .into(),
                            );
                        }
                        nested_tables = nested_tables.saturating_add(1);
                    }
                    "tr" | "tc" if nested_tables > 0 => {}
                    "tbl" => table = Some(Table::default()),
                    "tr" => row = Some(TableRow::default()),
                    "tc" => cell = Some(TableCell::default()),
                    "p" => {
                        paragraph = Some(Paragraph::default());
                        direct_paragraph_style = ParagraphStyle::default();
                        style_id.clear();
                    }
                    "r" => {
                        run_effects = styles.resolve(&style_id).into();
                        let mut math_run =
                            paragraph_text_run(styles, &style_id, &direct_paragraph_style);
                        if stack.iter().any(|item| item == "sub") {
                            apply_docx_vertical_alignment(&mut math_run, "subscript");
                        } else if stack.iter().any(|item| item == "sup") {
                            apply_docx_vertical_alignment(&mut math_run, "superscript");
                        }
                        run = Some(math_run);
                    }
                    "rad" if stack.iter().any(|item| item == "oMath") => {
                        push_docx_math_marker(
                            &mut paragraph,
                            styles,
                            &style_id,
                            &direct_paragraph_style,
                            "√(",
                        );
                    }
                    "d" if stack.iter().any(|item| item == "oMath") => {
                        push_docx_math_marker(
                            &mut paragraph,
                            styles,
                            &style_id,
                            &direct_paragraph_style,
                            "(",
                        );
                    }
                    "num" if stack.iter().any(|item| item == "f") => {
                        push_docx_math_marker(
                            &mut paragraph,
                            styles,
                            &style_id,
                            &direct_paragraph_style,
                            "(",
                        );
                    }
                    "anchor" => {
                        image_floating = true;
                        image_behind = attribute(&start, b"behindDoc")
                            .is_some_and(|value| value == "1" || value == "true");
                    }
                    "inline" => image_floating = false,
                    "positionH" => {
                        image_horizontal_relative =
                            attribute(&start, b"relativeFrom").unwrap_or_default();
                    }
                    "positionV" => {
                        image_vertical_relative =
                            attribute(&start, b"relativeFrom").unwrap_or_default();
                    }
                    "wsp" => {
                        text_box.get_or_insert_with(FloatingTextBox::default);
                    }
                    "bodyPr" if stack.iter().any(|item| item == "wsp") => {
                        apply_text_box_insets(&start, text_box.as_mut(), paragraph.as_mut());
                    }
                    "shape" if stack.iter().any(|item| item == "pict") => {
                        let mut builder = text_box.take().unwrap_or_default();
                        apply_vml_text_box_shape(&start, &mut builder);
                        text_box = Some(builder);
                    }
                    "txbxContent" => {
                        let builder = text_box.get_or_insert_with(FloatingTextBox::default);
                        if image_width > 0.0 {
                            builder.width = image_width;
                        }
                        if image_height > 0.0 {
                            builder.height = image_height;
                        }
                        builder.x = image_x;
                        builder.y = image_y;
                        if !image_horizontal_relative.is_empty() {
                            builder
                                .horizontal_relative
                                .clone_from(&image_horizontal_relative);
                        }
                        if !image_vertical_relative.is_empty() {
                            builder
                                .vertical_relative
                                .clone_from(&image_vertical_relative);
                        }
                        builder.alt_text.clone_from(&image_alt_text);
                        builder.floating = image_floating;
                        paragraph_context_stack.push((
                            paragraph.take(),
                            run.take(),
                            std::mem::take(&mut direct_paragraph_style),
                            std::mem::take(&mut style_id),
                        ));
                        text_box_has_content = true;
                    }
                    "srgbClr"
                        if text_box.is_some()
                            && stack.iter().any(|item| item == "spPr")
                            && !is_compatibility_extension(&stack) =>
                    {
                        let color = color_from_hex(
                            &attribute(&start, b"val").unwrap_or_default(),
                            "#000000",
                        );
                        if let Some(text_box) = text_box.as_mut() {
                            if stack.iter().any(|item| item == "ln") {
                                text_box.stroke.paint = Paint::solid(color);
                            } else {
                                text_box.fill = Paint::solid(color);
                            }
                        }
                    }
                    "noFill"
                        if text_box.is_some()
                            && stack.iter().any(|item| item == "spPr")
                            && !is_compatibility_extension(&stack) =>
                    {
                        if let Some(text_box) = text_box.as_mut() {
                            if stack.iter().any(|item| item == "ln") {
                                text_box.stroke.paint = Paint::None;
                            } else {
                                text_box.fill = Paint::None;
                            }
                        }
                    }
                    "ln" if text_box.is_some()
                        && stack.iter().any(|item| item == "spPr")
                        && !is_compatibility_extension(&stack) =>
                    {
                        if let Some(text_box) = text_box.as_mut() {
                            text_box.stroke.width =
                                parse_f64(attribute(&start, b"w"), 9_525.0) / EMU_PER_POINT;
                        }
                    }
                    "posOffset" => {
                        position_capture = Some(stack.iter().any(|item| item == "positionH"));
                        position_text.clear();
                    }
                    "rStyle" => {
                        if let (Some(run), Some(style_id)) =
                            (run.as_mut(), attribute(&start, b"val"))
                        {
                            let character_style = styles.resolve(&style_id);
                            run_effects.apply(&character_style);
                            apply_run_style(run, &character_style);
                        }
                    }
                    "eastAsianLayout"
                        if run.is_some()
                            && stack.last().is_some_and(|item| item == "rPr")
                            && !in_paragraph_mark(&stack) =>
                    {
                        // Word turns the run 90° to the left, and ignores `vert`
                        // on a run that `combine` sets in two lines
                        // ([MS-OI29500] on §17.3.2.10).
                        let on = |key: &[u8]| {
                            attribute(&start, key).is_some_and(|value| {
                                !matches!(value.as_str(), "0" | "false" | "off")
                            })
                        };
                        run_effects.horizontal_in_vertical = on(b"vert") && !on(b"combine");
                    }
                    "vanish" | "caps" | "smallCaps"
                        if run.is_some()
                            && stack.last().is_some_and(|item| item == "rPr")
                            && !in_paragraph_mark(&stack) =>
                    {
                        let value = Some(toggle_value(&start));
                        if name == "vanish" {
                            run_effects.hidden = value;
                        } else {
                            run_effects.caps = value;
                        }
                    }
                    "t" => text.clear(),
                    "br" => append_document_break(&start, &mut run, styles),
                    "fldChar" => apply_field_character(
                        &start,
                        &mut fields,
                        &mut page_field_pending,
                        &mut run,
                        styles,
                    ),
                    "fldSimple" => {
                        let instruction = attribute(&start, b"instr").unwrap_or_default();
                        if instruction.split_whitespace().any(|item| item == "PAGE") {
                            simple_page_field = true;
                            page_field_pending = true;
                        }
                    }
                    "trHeight" if nested_tables == 0 => {
                        if let Some(row) = row.as_mut() {
                            row.height = row_height_rule(&start);
                        }
                    }
                    "tblHeader" if nested_tables == 0 => {
                        if let Some(row) = row.as_mut() {
                            row.header = toggle_value(&start);
                        }
                    }
                    "footnoteReference" | "endnoteReference" | "commentReference" => {
                        append_note_reference(&start, &name, &mut run, styles)
                    }
                    _ => apply_document_property(
                        &start,
                        &name,
                        &stack,
                        &mut page,
                        &mut paragraph,
                        &mut run,
                        &mut direct_paragraph_style,
                        &mut style_id,
                        if nested_tables > 0 {
                            &mut no_table
                        } else {
                            &mut table
                        },
                        if nested_tables > 0 {
                            &mut no_cell
                        } else {
                            &mut cell
                        },
                        &mut image_relationship_id,
                        &mut image_width,
                        &mut image_height,
                        &mut image_alt_text,
                    ),
                }
                stack.push(name);
            }
            Event::Empty(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                apply_section_story_property(&start, &name, &stack, &mut section_stories);
                if name == "textDirection"
                    && let Some(warning) = text_direction_warning(&start, &stack, nested_tables > 0)
                {
                    warnings.push(warning);
                }
                if alternate_choices.last().copied().unwrap_or(false)
                    && stack.iter().any(|item| item == "Fallback")
                {
                    buffer.clear();
                    continue;
                }
                match name.as_str() {
                    "bodyPr" if stack.iter().any(|item| item == "wsp") => {
                        apply_text_box_insets(&start, text_box.as_mut(), paragraph.as_mut());
                    }
                    "chart" if stack.iter().any(|item| item == "graphicData") => {
                        if let Some(id) = attribute(&start, b"id").filter(|id| !id.is_empty()) {
                            chart_relationship_id = id;
                        }
                    }
                    "srgbClr" | "noFill" | "ln"
                        if text_box.is_some()
                            && stack.iter().any(|item| item == "spPr")
                            && !is_compatibility_extension(&stack) =>
                    {
                        apply_text_box_shape_property(&start, &name, &stack, text_box.as_mut());
                    }
                    // A tab stop definition, not a tab character.
                    "tab" if stack.iter().any(|item| item == "tabs") => {
                        apply_style_property(&start, &name, &stack, &mut direct_paragraph_style);
                    }
                    "tab" => {
                        run.get_or_insert_with(|| default_text_run(styles))
                            .text
                            .push('\t');
                    }
                    // A hyphen that does not break the line; it used to be
                    // dropped, joining the two words.
                    "noBreakHyphen" => {
                        run.get_or_insert_with(|| default_text_run(styles))
                            .text
                            .push('\u{2011}');
                    }
                    // `<w:sym w:font="Wingdings" w:char="F0FC"/>`: a character
                    // from a symbol font, here a check mark. It used to be
                    // dropped.
                    "sym" => {
                        if let Some(character) = attribute(&start, b"char")
                            .and_then(|code| u32::from_str_radix(&code, 16).ok())
                            .and_then(char::from_u32)
                        {
                            let text = character.to_string();
                            let font = attribute(&start, b"font").unwrap_or_default();
                            run.get_or_insert_with(|| default_text_run(styles))
                                .text
                                .push_str(&symbol_font_text(&font, &text).unwrap_or(text));
                        }
                    }
                    "br" => append_document_break(&start, &mut run, styles),
                    "fldChar" => apply_field_character(
                        &start,
                        &mut fields,
                        &mut page_field_pending,
                        &mut run,
                        styles,
                    ),
                    "fldSimple" => {
                        let instruction = attribute(&start, b"instr").unwrap_or_default();
                        if instruction.split_whitespace().any(|item| item == "PAGE") {
                            // Inside a run the number continues that run;
                            // between runs it is a run of its own, so the next
                            // `<w:r>` cannot replace it.
                            if let Some(run) = run.as_mut() {
                                run.text.push_str(PAGE_FIELD_MARKER);
                            } else if let Some(paragraph) = paragraph.as_mut() {
                                let mut number =
                                    paragraph_text_run(styles, &style_id, &direct_paragraph_style);
                                number.text = PAGE_FIELD_MARKER.into();
                                paragraph.runs.push(number);
                            }
                        }
                    }
                    "rStyle" => {
                        if let (Some(run), Some(style_id)) =
                            (run.as_mut(), attribute(&start, b"val"))
                        {
                            let character_style = styles.resolve(&style_id);
                            run_effects.apply(&character_style);
                            apply_run_style(run, &character_style);
                        }
                    }
                    "eastAsianLayout"
                        if run.is_some()
                            && stack.last().is_some_and(|item| item == "rPr")
                            && !in_paragraph_mark(&stack) =>
                    {
                        // Word turns the run 90° to the left, and ignores `vert`
                        // on a run that `combine` sets in two lines
                        // ([MS-OI29500] on §17.3.2.10).
                        let on = |key: &[u8]| {
                            attribute(&start, key).is_some_and(|value| {
                                !matches!(value.as_str(), "0" | "false" | "off")
                            })
                        };
                        run_effects.horizontal_in_vertical = on(b"vert") && !on(b"combine");
                    }
                    "vanish" | "caps" | "smallCaps"
                        if run.is_some()
                            && stack.last().is_some_and(|item| item == "rPr")
                            && !in_paragraph_mark(&stack) =>
                    {
                        let value = Some(toggle_value(&start));
                        if name == "vanish" {
                            run_effects.hidden = value;
                        } else {
                            run_effects.caps = value;
                        }
                    }
                    "trHeight" if nested_tables == 0 => {
                        if let Some(row) = row.as_mut() {
                            row.height = row_height_rule(&start);
                        }
                    }
                    "tblHeader" if nested_tables == 0 => {
                        if let Some(row) = row.as_mut() {
                            row.header = toggle_value(&start);
                        }
                    }
                    "footnoteReference" | "endnoteReference" | "commentReference" => {
                        append_note_reference(&start, &name, &mut run, styles)
                    }
                    _ => apply_document_property(
                        &start,
                        &name,
                        &stack,
                        &mut page,
                        &mut paragraph,
                        &mut run,
                        &mut direct_paragraph_style,
                        &mut style_id,
                        if nested_tables > 0 {
                            &mut no_table
                        } else {
                            &mut table
                        },
                        if nested_tables > 0 {
                            &mut no_cell
                        } else {
                            &mut cell
                        },
                        &mut image_relationship_id,
                        &mut image_width,
                        &mut image_height,
                        &mut image_alt_text,
                    ),
                }
            }
            Event::Text(value) if stack.last().is_some_and(|name| name == "instrText") => {
                fields.push_instruction(&value.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid DOCX field instruction: {error}"))
                })?);
            }
            Event::GeneralRef(reference)
                if stack.last().is_some_and(|name| name == "instrText") =>
            {
                fields
                    .push_instruction(&decode_xml_reference(&reference, "DOCX field instruction")?);
            }
            Event::Text(value) if stack.last().is_some_and(|name| name == "posOffset") => {
                position_text.push_str(&value.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid DOCX drawing position: {error}"))
                })?);
            }
            Event::Text(value)
                if stack.last().is_some_and(|name| name == "t")
                    && !(simple_page_field || fields.hides_text()) =>
            {
                text.push_str(
                    &value.decode().map_err(|error| {
                        Error::InvalidInput(format!("invalid DOCX text: {error}"))
                    })?,
                );
            }
            Event::GeneralRef(reference)
                if stack.last().is_some_and(|name| name == "t")
                    && !(simple_page_field || fields.hides_text()) =>
            {
                text.push_str(&decode_xml_reference(&reference, "DOCX text")?);
            }
            Event::End(end) => {
                if alternate_choices.last().copied().unwrap_or(false)
                    && stack.iter().any(|item| item == "Fallback")
                {
                    stack.pop();
                    buffer.clear();
                    continue;
                }
                match local_name(end.name().as_ref()) {
                    b"posOffset" => {
                        let value = position_text.parse::<f64>().unwrap_or(0.0) / EMU_PER_POINT;
                        if position_capture.take().unwrap_or(false) {
                            image_x = value;
                        } else {
                            image_y = value;
                        }
                    }
                    b"t" => {
                        if !(simple_page_field || fields.hides_text()) {
                            run.get_or_insert_with(|| default_text_run(styles))
                                .text
                                .push_str(&text);
                        } else if std::mem::take(&mut page_field_pending) {
                            run.get_or_insert_with(|| default_text_run(styles))
                                .text
                                .push_str(PAGE_FIELD_MARKER);
                        }
                        text.clear();
                    }
                    b"fldSimple" => {
                        // A simple field with no cached result still shows
                        // its number, in the paragraph's formatting.
                        if std::mem::take(&mut page_field_pending)
                            && let Some(paragraph) = paragraph.as_mut()
                        {
                            let mut number =
                                paragraph_text_run(styles, &style_id, &direct_paragraph_style);
                            number.text = PAGE_FIELD_MARKER.into();
                            paragraph.runs.push(number);
                        }
                        simple_page_field = false;
                    }
                    b"txbxContent" => {
                        if let Some((saved_paragraph, saved_run, saved_style, saved_style_id)) =
                            paragraph_context_stack.pop()
                        {
                            paragraph = saved_paragraph;
                            run = saved_run;
                            direct_paragraph_style = saved_style;
                            style_id = saved_style_id;
                        }
                        if text_box_has_content && let Some(text_box) = text_box.take() {
                            paragraph
                                .get_or_insert_with(Paragraph::default)
                                .text_boxes
                                .push(text_box);
                        }
                        text_box_has_content = false;
                    }
                    b"r" => {
                        let effects = std::mem::take(&mut run_effects);
                        if let (Some(paragraph), Some(mut run)) = (paragraph.as_mut(), run.take())
                            && effects.hidden != Some(true)
                        {
                            if effects.caps == Some(true) {
                                run.text = run.text.to_uppercase();
                            }
                            if effects.horizontal_in_vertical && !run.text.is_empty() {
                                run.text = format!(
                                    "{HORIZONTAL_IN_VERTICAL_START}{}{HORIZONTAL_IN_VERTICAL_END}",
                                    run.text
                                );
                            }
                            if stack.iter().any(|item| item == "rt") {
                                ruby_reading.push_str(&run.text);
                            } else {
                                paragraph.runs.push(run);
                            }
                        }
                    }
                    b"ruby" => {
                        let reading = std::mem::take(&mut ruby_reading);
                        let reading = reading.trim();
                        if !reading.is_empty()
                            && let Some(paragraph) = paragraph.as_mut()
                        {
                            let mut run = paragraph.runs.last().cloned().unwrap_or_else(|| {
                                paragraph_text_run(styles, &style_id, &direct_paragraph_style)
                            });
                            run.text = format!(
                                "{}{reading}{}",
                                crate::document::html::RUBY_OPEN,
                                crate::document::html::RUBY_CLOSE
                            );
                            paragraph.runs.push(run);
                        }
                    }
                    b"drawing" | b"pict" => {
                        if relationships
                            .relationship_type(&chart_relationship_id)
                            .is_some_and(|kind| kind.ends_with("/chartEx"))
                        {
                            // Word puts a picture or a note in the
                            // `mc:Fallback` beside it, which is read instead.
                            warnings.push(
                                "a chart uses an Office 2016 chart type (chartex), which is not rendered"
                                    .into(),
                            );
                            chart_relationship_id.clear();
                        }
                        if !chart_relationship_id.is_empty() {
                            match relationships.target(&chart_relationship_id, document_part) {
                                Some(part) => match package.read_optional(&part)?.map(|chart_xml| {
                                    crate::ooxml::chart::parse_chart(&chart_xml, max_events)
                                }) {
                                    Some(Ok(chart)) => paragraph
                                        .get_or_insert_with(Paragraph::default)
                                        .images
                                        .push(InlineImage {
                                            href: String::new(),
                                            chart: Some(chart),
                                            behind: image_behind,
                                            width: image_width.max(1.0),
                                            height: image_height.max(1.0),
                                            alt_text: image_alt_text.clone(),
                                            floating: image_floating,
                                            x: image_x,
                                            y: image_y,
                                            horizontal_relative: image_horizontal_relative.clone(),
                                            vertical_relative: image_vertical_relative.clone(),
                                        }),
                                    Some(Err(error)) => warnings.push(format!(
                                        "chart part {part} is not rendered: {error}"
                                    )),
                                    None => warnings.push(format!("chart part {part} is missing")),
                                },
                                None => warnings.push(format!(
                                    "chart relationship {chart_relationship_id} is missing"
                                )),
                            }
                            chart_relationship_id.clear();
                        } else if !image_relationship_id.is_empty() {
                            if let Some(part) =
                                relationships.target(&image_relationship_id, document_part)
                            {
                                if let Some(bytes) = package.read_optional(&part)? {
                                    let href = format!(
                                        "data:{};base64,{}",
                                        sniff_image_mime(&bytes)
                                            .unwrap_or_else(|| mime_type(&part)),
                                        base64::engine::general_purpose::STANDARD.encode(bytes)
                                    );
                                    paragraph
                                        .get_or_insert_with(Paragraph::default)
                                        .images
                                        .push(InlineImage {
                                            href,
                                            chart: None,
                                            behind: image_behind,
                                            width: image_width.max(1.0),
                                            height: image_height.max(1.0),
                                            alt_text: image_alt_text.clone(),
                                            floating: image_floating,
                                            x: image_x,
                                            y: image_y,
                                            horizontal_relative: image_horizontal_relative.clone(),
                                            vertical_relative: image_vertical_relative.clone(),
                                        });
                                }
                            } else {
                                warnings.push(format!(
                                    "image relationship {image_relationship_id} is missing"
                                ));
                            }
                        }
                        if paragraph_context_stack.is_empty() {
                            if text_box_has_content && let Some(text_box) = text_box.take() {
                                paragraph
                                    .get_or_insert_with(Paragraph::default)
                                    .text_boxes
                                    .push(text_box);
                            }
                            text_box_has_content = false;
                            text_box = None;
                        }
                        image_relationship_id.clear();
                        image_width = 0.0;
                        image_height = 0.0;
                        image_alt_text.clear();
                        image_floating = false;
                        image_behind = false;
                        image_x = 0.0;
                        image_y = 0.0;
                        image_horizontal_relative.clear();
                        image_vertical_relative.clear();
                    }
                    b"p" => {
                        if let Some(mut finished) = paragraph.take() {
                            if let Some(run) = run.take() {
                                finished.runs.push(run);
                            }
                            let mut resolved = styles.resolve(&style_id);
                            resolved.merge(&direct_paragraph_style);
                            if let Some(level) =
                                numbering.level(&finished.numbering_id, finished.numbering_level)
                            {
                                if resolved.left_indent.is_none() {
                                    resolved.left_indent = level.left_indent;
                                }
                                if resolved.first_line_indent.is_none() {
                                    resolved.first_line_indent =
                                        level.hanging_indent.map(|value| -value);
                                }
                            }
                            finished.style = resolved;
                            if !paragraph_context_stack.is_empty() {
                                if let Some(text_box) = text_box.as_mut() {
                                    text_box.paragraphs.push(finished);
                                }
                            } else if let Some(cell) = cell.as_mut() {
                                cell.paragraphs.push(finished);
                            } else {
                                blocks.push(Block::Paragraph(Box::new(finished)));
                            }
                        }
                        if let Some((setup, stories)) = section_after_paragraph.take() {
                            push_section_range(&mut section_ranges, blocks.len(), setup, stories);
                        }
                    }
                    b"num" if stack.iter().any(|item| item == "f") => {
                        push_docx_math_marker(
                            &mut paragraph,
                            styles,
                            &style_id,
                            &direct_paragraph_style,
                            ")/(",
                        );
                    }
                    b"den" if stack.iter().any(|item| item == "f") => {
                        push_docx_math_marker(
                            &mut paragraph,
                            styles,
                            &style_id,
                            &direct_paragraph_style,
                            ")",
                        );
                    }
                    b"rad" if stack.iter().any(|item| item == "oMath") => {
                        push_docx_math_marker(
                            &mut paragraph,
                            styles,
                            &style_id,
                            &direct_paragraph_style,
                            ")",
                        );
                    }
                    b"d" if stack.iter().any(|item| item == "oMath") => {
                        push_docx_math_marker(
                            &mut paragraph,
                            styles,
                            &style_id,
                            &direct_paragraph_style,
                            ")",
                        );
                    }
                    b"tbl" if nested_tables > 0 => nested_tables -= 1,
                    b"tr" | b"tc" if nested_tables > 0 => {}
                    b"tc" => {
                        if let (Some(row), Some(cell)) = (row.as_mut(), cell.take()) {
                            row.cells.push(cell);
                        }
                    }
                    b"tr" => {
                        if let (Some(table), Some(row)) = (table.as_mut(), row.take()) {
                            let contains_page_break = row.cells.iter().any(|cell| {
                                cell.paragraphs.iter().any(|paragraph| {
                                    paragraph
                                        .runs
                                        .iter()
                                        .any(|run| run.text.contains(PAGE_BREAK_MARKER))
                                })
                            });
                            if contains_page_break {
                                warnings.push(
                                    "DOCX page break inside a table cell was hidden; table pagination may differ from Word"
                                        .into(),
                                );
                            }
                            table.rows.push(row);
                        }
                    }
                    b"tbl" => {
                        if let Some(mut table) = table.take() {
                            let direct = std::mem::take(&mut table.borders);
                            // Word draws no borders for a table with neither a
                            // style nor its own borders ("Normal Table").
                            table.borders = match table.style_id.as_deref() {
                                Some(id) => styles
                                    .resolve_table_borders(id)
                                    .unwrap_or_else(TableBorders::fallback_grid),
                                None => TableBorders::default(),
                            };
                            table.borders.merge(&direct);
                            blocks.push(Block::Table(Box::new(table)));
                        }
                    }
                    b"sectPr" => {
                        let stories = std::mem::take(&mut section_stories);
                        if stack.iter().any(|item| item == "p") {
                            section_after_paragraph = Some((page.clone(), stories));
                        } else {
                            push_section_range(
                                &mut section_ranges,
                                blocks.len(),
                                page.clone(),
                                stories,
                            );
                        }
                    }
                    _ => {}
                }
                if local_name(end.name().as_ref()) == b"AlternateContent" {
                    alternate_choices.pop();
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if section_ranges.last().map_or(0, |section| section.end_block) < blocks.len()
        || section_ranges.is_empty()
    {
        push_section_range(
            &mut section_ranges,
            blocks.len(),
            page.clone(),
            StoryReferences::default(),
        );
    }
    let mut clamped = false;
    for section in &mut section_ranges {
        clamped |= section.setup.bound();
    }
    clamped |= page.bound();
    if clamped {
        warnings.push(format!(
            "DOCX page size or margins are outside the drawable range; pages are kept within {MAX_PAGE_POINTS} points and margins within half the page"
        ));
    }
    let initial_page = section_ranges
        .first()
        .map(|section| section.setup.clone())
        .unwrap_or_else(|| page.clone());
    Ok(DocumentModel {
        page: initial_page,
        blocks,
        section_ranges,
        stories: HashMap::new(),
        warnings,
    })
}

fn push_section_range(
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

/// Word lays out a section, table cell or frame top to bottom when its
/// `w:textDirection` asks for it. Every value is set here as Word sets it;
/// what is left is a value no version of the format names, and a cell of a
/// table inside a table, which is read as paragraphs of the outer cell.
fn text_direction_warning(
    start: &quick_xml::events::BytesStart<'_>,
    stack: &[String],
    nested_table: bool,
) -> Option<String> {
    let value = attribute(start, b"val")?;
    let flow = TextFlow::from_value(&value);
    if flow == Some(TextFlow::Horizontal) {
        return None;
    }
    let place = text_direction_place(stack)?;
    let supported = flow.is_some() && !(nested_table && place == "table cell");
    (!supported).then(|| {
        format!(
            "DOCX {place} text direction {value} is not supported; its text is laid out horizontally"
        )
    })
}

/// Whether a `w:textDirection` belongs to a section, a table cell or a
/// paragraph.
fn text_direction_place(stack: &[String]) -> Option<&'static str> {
    stack.iter().rev().find_map(|item| match item.as_str() {
        "sectPr" => Some("section"),
        "tcPr" => Some("table cell"),
        "pPr" => Some("paragraph"),
        _ => None,
    })
}

fn apply_section_story_property(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    stories: &mut StoryReferences,
) {
    if !stack.iter().any(|item| item == "sectPr") {
        return;
    }
    match name {
        "headerReference" | "footerReference" => {
            let Some(relationship_id) = qualified_attribute(start, b"r:id") else {
                return;
            };
            let reference_type = attribute(start, b"type").unwrap_or_else(|| "default".into());
            match (name, reference_type.as_str()) {
                ("headerReference", "first") => stories.header_first = Some(relationship_id),
                ("headerReference", "even") => stories.header_even = Some(relationship_id),
                ("headerReference", _) => stories.header_default = Some(relationship_id),
                ("footerReference", "first") => stories.footer_first = Some(relationship_id),
                ("footerReference", "even") => stories.footer_even = Some(relationship_id),
                ("footerReference", _) => stories.footer_default = Some(relationship_id),
                _ => {}
            }
        }
        "titlePg" => stories.title_page = toggle_value(start),
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_document_property(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    page: &mut PageSetup,
    paragraph: &mut Option<Paragraph>,
    run: &mut Option<TextRun>,
    paragraph_style: &mut ParagraphStyle,
    style_id: &mut String,
    table: &mut Option<Table>,
    cell: &mut Option<TableCell>,
    image_relationship_id: &mut String,
    image_width: &mut f64,
    image_height: &mut f64,
    image_alt_text: &mut String,
) {
    match name {
        "pgSz" => {
            page.width = parse_i64(attribute(start, b"w"), 12_240) as f64 / TWIPS_PER_POINT;
            page.height = parse_i64(attribute(start, b"h"), 15_840) as f64 / TWIPS_PER_POINT;
            if attribute(start, b"orient").as_deref() == Some("landscape")
                && page.width < page.height
            {
                std::mem::swap(&mut page.width, &mut page.height);
            }
        }
        "pgMar" => {
            page.margin_top = parse_i64(attribute(start, b"top"), 1_440) as f64 / TWIPS_PER_POINT;
            page.margin_right =
                parse_i64(attribute(start, b"right"), 1_440) as f64 / TWIPS_PER_POINT;
            page.margin_bottom =
                parse_i64(attribute(start, b"bottom"), 1_440) as f64 / TWIPS_PER_POINT;
            page.margin_left = parse_i64(attribute(start, b"left"), 1_440) as f64 / TWIPS_PER_POINT;
        }
        "pStyle" => *style_id = attribute(start, b"val").unwrap_or_default(),
        "numId" if stack.iter().any(|item| item == "numPr") => {
            if let Some(paragraph) = paragraph.as_mut() {
                paragraph.numbering_id = attribute(start, b"val").unwrap_or_default();
            }
        }
        "ilvl" if stack.iter().any(|item| item == "numPr") => {
            if let Some(paragraph) = paragraph.as_mut() {
                paragraph.numbering_level = parse_i64(attribute(start, b"val"), 0).max(0) as usize;
            }
        }
        "pageBreakBefore" => {
            if let Some(paragraph) = paragraph.as_mut() {
                paragraph.page_break_before = toggle_value(start);
            }
        }
        "rFonts" => {
            if let Some(run) = run.as_mut() {
                apply_docx_run_fonts(run, start);
            }
        }
        "sz" if stack.iter().any(|item| item == "rPr") => {
            if let Some(run) = run.as_mut() {
                run.font_size = parse_i64(attribute(start, b"val"), 22) as f64 / 2.0;
            }
        }
        "b" if stack.iter().any(|item| item == "rPr") => {
            if let Some(run) = run.as_mut() {
                run.bold = toggle_value(start);
            }
        }
        "i" if stack.iter().any(|item| item == "rPr") => {
            if let Some(run) = run.as_mut() {
                run.italic = toggle_value(start);
            }
        }
        "u" if stack.iter().any(|item| item == "rPr") => {
            if let Some(run) = run.as_mut() {
                run.underline = underline_value(start);
            }
        }
        "strike" | "dstrike" if stack.iter().any(|item| item == "rPr") => {
            if let Some(run) = run.as_mut() {
                run.line_through = toggle_value(start);
            }
        }
        "vertAlign" if stack.iter().any(|item| item == "rPr") => {
            if let Some(run) = run.as_mut() {
                apply_docx_vertical_alignment(
                    run,
                    attribute(start, b"val").as_deref().unwrap_or_default(),
                );
            }
        }
        "color" if stack.iter().any(|item| item == "rPr") => {
            if let (Some(run), Some(value)) = (run.as_mut(), attribute(start, b"val"))
                && value != "auto"
            {
                run.fill = Paint::solid(color_from_hex(&value, "#000000"));
            }
        }
        "jc" => {
            paragraph_style.alignment = Some(match attribute(start, b"val").as_deref() {
                Some("center") => TextAnchor::Middle,
                Some("right" | "end") => TextAnchor::End,
                _ => TextAnchor::Start,
            });
        }
        "spacing" => apply_style_property(start, name, stack, paragraph_style),
        "ind" | "framePr" | "bidi" => apply_style_property(start, name, stack, paragraph_style),
        "tab" if stack.iter().any(|item| item == "tabs") => {
            apply_style_property(start, name, stack, paragraph_style);
        }
        "tblStyle" => {
            if let Some(table) = table.as_mut() {
                table.style_id = attribute(start, b"val");
            }
        }
        _ if stack.last().is_some_and(|item| item == "tblBorders") => {
            if let Some(table) = table.as_mut() {
                table.borders.apply(start, name);
            }
        }
        _ if stack.last().is_some_and(|item| item == "tcBorders") => {
            if let Some(cell) = cell.as_mut() {
                cell.borders.apply(start, name);
            }
        }
        "gridCol" => {
            if let Some(table) = table.as_mut() {
                table
                    .grid_widths
                    .push(parse_i64(attribute(start, b"w"), 0).max(0) as f64 / TWIPS_PER_POINT);
            }
        }
        "tcW" => {
            if let Some(cell) = cell.as_mut() {
                cell.width =
                    Some(parse_i64(attribute(start, b"w"), 0).max(0) as f64 / TWIPS_PER_POINT);
            }
        }
        "gridSpan" => {
            if let Some(cell) = cell.as_mut() {
                cell.grid_span = parse_i64(attribute(start, b"val"), 1).max(1) as usize;
            }
        }
        "vMerge" if stack.iter().any(|item| item == "tcPr") => {
            if let Some(cell) = cell.as_mut() {
                cell.vertical_merge = Some(match attribute(start, b"val").as_deref() {
                    Some("restart") => VerticalMerge::Restart,
                    _ => VerticalMerge::Continue,
                });
            }
        }
        // Each section states its own direction; one without it is horizontal.
        "sectPr" => page.flow = TextFlow::Horizontal,
        "textDirection" => {
            let value = attribute(start, b"val").unwrap_or_default();
            match text_direction_place(stack) {
                Some("section") => page.flow = TextFlow::of_section(&value),
                Some("table cell") => {
                    if let Some(cell) = cell.as_mut() {
                        cell.direction = TextFlow::from_value(&value);
                    }
                }
                Some("paragraph") => {
                    paragraph_style.text_direction = TextFlow::from_value(&value);
                }
                _ => {}
            }
        }
        "vAlign" if stack.iter().any(|item| item == "tcPr") => {
            if let Some(cell) = cell.as_mut() {
                cell.vertical_align = match attribute(start, b"val").as_deref() {
                    Some("center") => CellAlign::Center,
                    Some("bottom") => CellAlign::Bottom,
                    _ => CellAlign::Top,
                };
            }
        }
        "shd" => {
            if let (Some(cell), Some(fill)) = (cell.as_mut(), attribute(start, b"fill"))
                && fill != "auto"
            {
                cell.fill = Some(color_from_hex(&fill, "#FFFFFF"));
            }
        }
        // An SVG picture's vector original (`asvg:svgBlip`, inside the
        // blip) wins over its PNG stand-in, as in Word.
        "blip" | "svgBlip" => {
            if let Some(value) = attribute(start, b"embed").filter(|value| !value.is_empty()) {
                *image_relationship_id = value;
            }
        }
        "extent" => {
            *image_width = parse_f64(attribute(start, b"cx"), 0.0) / EMU_PER_POINT;
            *image_height = parse_f64(attribute(start, b"cy"), 0.0) / EMU_PER_POINT;
        }
        "docPr" => {
            *image_alt_text = attribute(start, b"descr")
                .or_else(|| attribute(start, b"name"))
                .unwrap_or_default();
        }
        _ => {}
    }
}

/// Run properties the IR has no field for, applied when the run ends.
#[derive(Clone, Copy, Debug, Default)]
struct RunEffects {
    hidden: Option<bool>,
    caps: Option<bool>,
    /// `<w:eastAsianLayout w:vert="1">`: 縦中横, the run set horizontally in
    /// one em of vertical text.
    horizontal_in_vertical: bool,
}

impl RunEffects {
    fn apply(&mut self, style: &ParagraphStyle) {
        if style.hidden.is_some() {
            self.hidden = style.hidden;
        }
        if style.caps.is_some() {
            self.caps = style.caps;
        }
    }
}

impl From<ParagraphStyle> for RunEffects {
    fn from(style: ParagraphStyle) -> Self {
        Self {
            hidden: style.hidden,
            caps: style.caps,
            horizontal_in_vertical: false,
        }
    }
}

/// `<w:pPr><w:rPr>` formats the paragraph mark, not the text.
fn in_paragraph_mark(stack: &[String]) -> bool {
    stack
        .iter()
        .rev()
        .skip_while(|item| *item != "rPr")
        .nth(1)
        .is_some_and(|item| item == "pPr")
}

fn default_text_run(styles: &Styles) -> TextRun {
    TextRun {
        font_family: styles
            .default
            .font_family
            .clone()
            .unwrap_or_else(|| "Calibri, Arial, sans-serif".into()),
        font_size: styles.default.font_size.unwrap_or(11.0),
        bold: styles.default.bold.unwrap_or(false),
        italic: styles.default.italic.unwrap_or(false),
        fill: Paint::solid(styles.default.color.as_deref().unwrap_or("#000000")),
        ..TextRun::default()
    }
}

fn paragraph_text_run(
    styles: &Styles,
    style_id: &str,
    direct_paragraph_style: &ParagraphStyle,
) -> TextRun {
    let mut run = default_text_run(styles);
    let mut style = styles.resolve(style_id);
    style.merge(direct_paragraph_style);
    apply_run_style(&mut run, &style);
    run
}

fn push_docx_math_marker(
    paragraph: &mut Option<Paragraph>,
    styles: &Styles,
    style_id: &str,
    direct_paragraph_style: &ParagraphStyle,
    text: &str,
) {
    let mut marker = paragraph_text_run(styles, style_id, direct_paragraph_style);
    marker.text = text.into();
    paragraph
        .get_or_insert_with(Paragraph::default)
        .runs
        .push(marker);
}

fn apply_run_style(run: &mut TextRun, style: &ParagraphStyle) {
    if let Some(font_family) = &style.font_family {
        run.font_family.clone_from(font_family);
    }
    if let Some(font_size) = style.font_size {
        run.font_size = font_size;
    }
    if let Some(bold) = style.bold {
        run.bold = bold;
    }
    if let Some(italic) = style.italic {
        run.italic = italic;
    }
    if let Some(underline) = style.underline {
        run.underline = underline;
    }
    if let Some(strike) = style.strike {
        run.line_through = strike;
    }
    if let Some(color) = &style.color {
        run.fill = Paint::solid(color);
    }
}

fn apply_docx_vertical_alignment(run: &mut TextRun, alignment: &str) {
    let original_size = run.font_size;
    match alignment {
        "superscript" => {
            run.font_size *= 0.75;
            run.baseline_shift += original_size * 0.35;
        }
        "subscript" => {
            run.font_size *= 0.75;
            run.baseline_shift -= original_size * 0.2;
        }
        _ => {}
    }
}

/// `<w:u w:val="…">`: every kind of line underlines but `none`. With no
/// value Word draws a single line.
fn underline_value(start: &quick_xml::events::BytesStart<'_>) -> bool {
    attribute(start, b"val").as_deref() != Some("none")
}

fn toggle_value(start: &quick_xml::events::BytesStart<'_>) -> bool {
    !matches!(
        attribute(start, b"val").as_deref(),
        Some("0" | "false" | "off")
    )
}

/// Complex fields (`fldChar` begin / separate / end) open at this point of a
/// story. Fields nest: the code of an `IF` or a `TOC` can hold other fields.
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
    separated: bool,
    page: bool,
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

    fn push_instruction(&mut self, text: &str) {
        if self.overflow > 0 {
            return;
        }
        if let Some(field) = self.open.last_mut()
            && !field.separated
            && field.instruction.len() + text.len() <= MAX_FIELD_INSTRUCTION_BYTES
        {
            field.instruction.push_str(text);
        }
    }
}

fn is_page_field(instruction: &str) -> bool {
    instruction
        .split_whitespace()
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("PAGE"))
}

fn apply_field_character(
    start: &quick_xml::events::BytesStart<'_>,
    fields: &mut FieldStack,
    page_pending: &mut bool,
    run: &mut Option<TextRun>,
    styles: &Styles,
) {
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
            *page_pending = false;
        }
        Some("separate") => {
            if fields.overflow > 0 {
                return;
            }
            // The number goes into the first cached-result text, which
            // carries the formatting Word shows; see the `t` end handler.
            if let Some(field) = fields.open.last_mut() {
                field.page = is_page_field(&field.instruction);
                field.separated = true;
                *page_pending = field.page;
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
            // `separate` is optional: a field Word has never calculated runs
            // begin -> instrText -> end with no cached result. Without this the
            // page number in such a footer is simply missing. A result that
            // had no text leaves the number pending too.
            let page = if field.separated {
                std::mem::take(page_pending)
            } else {
                is_page_field(&field.instruction)
            };
            if page && !fields.hides_text() {
                run.get_or_insert_with(|| default_text_run(styles))
                    .text
                    .push_str(PAGE_FIELD_MARKER);
            }
            *page_pending = false;
        }
        _ => {}
    }
}

fn append_note_reference(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    run: &mut Option<TextRun>,
    styles: &Styles,
) {
    let id = attribute(start, b"id").unwrap_or_default();
    if id.parse::<i64>().is_ok_and(|value| value >= 0) {
        let kind = match name {
            "endnoteReference" => 'E',
            "commentReference" => 'C',
            _ => 'F',
        };
        run.get_or_insert_with(|| default_text_run(styles))
            .text
            .push_str(&format!("{NOTE_FIELD_START}{kind}{id}{NOTE_FIELD_END}"));
    }
}

/// Whether the element at `stack` sits inside a `<a:extLst>` compatibility
/// extension such as `a14:hiddenFill` or `a14:hiddenLine`.
///
/// Those carry the colours Word would use if the shape's real `noFill` were
/// ever removed. Reading them as the shape's own paint fills every such text
/// box with `a14:hiddenLine`'s black, hiding the text behind it.
fn is_compatibility_extension(stack: &[String]) -> bool {
    stack.iter().any(|item| item == "extLst")
}

fn apply_text_box_shape_property(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    text_box: Option<&mut FloatingTextBox>,
) {
    let Some(text_box) = text_box else {
        return;
    };
    if is_compatibility_extension(stack) {
        return;
    }
    match name {
        "srgbClr" => {
            let color = color_from_hex(&attribute(start, b"val").unwrap_or_default(), "#000000");
            if stack.iter().any(|item| item == "ln") {
                text_box.stroke.paint = Paint::solid(color);
            } else {
                text_box.fill = Paint::solid(color);
            }
        }
        "noFill" => {
            if stack.iter().any(|item| item == "ln") {
                text_box.stroke.paint = Paint::None;
            } else {
                text_box.fill = Paint::None;
            }
        }
        "ln" => {
            text_box.stroke.width = parse_f64(attribute(start, b"w"), 9_525.0) / EMU_PER_POINT;
        }
        _ => {}
    }
}

/// A text box's insets from its `bodyPr`, which follows its content, so the
/// box may already sit in its paragraph.
fn apply_text_box_insets(
    start: &quick_xml::events::BytesStart<'_>,
    text_box: Option<&mut FloatingTextBox>,
    paragraph: Option<&mut Paragraph>,
) {
    let inset = |key: &[u8], default: f64| {
        attribute(start, key)
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .map_or(default, |value| value.max(0.0) / EMU_PER_POINT)
    };
    if [b"lIns".as_slice(), b"tIns", b"rIns"]
        .iter()
        .all(|key| attribute(start, key).is_none())
    {
        return;
    }
    // Word's defaults: 0.1 in either side, 0.05 in at the top.
    let insets = [
        inset(b"lIns", 7.2),
        inset(b"tIns", 3.6),
        inset(b"rIns", 7.2),
    ];
    let target = match text_box {
        Some(text_box) => Some(text_box),
        None => paragraph.and_then(|paragraph| paragraph.text_boxes.last_mut()),
    };
    if let Some(text_box) = target {
        text_box.insets = Some(insets);
    }
}

fn apply_vml_text_box_shape(
    start: &quick_xml::events::BytesStart<'_>,
    text_box: &mut FloatingTextBox,
) {
    text_box.floating = true;
    if let Some(style) = attribute(start, b"style") {
        for declaration in style.split(';') {
            let Some((name, value)) = declaration.split_once(':') else {
                continue;
            };
            let Some(points) = vml_length_points(value.trim()) else {
                continue;
            };
            match name.trim() {
                "margin-left" | "left" => text_box.x = points,
                "margin-top" | "top" => text_box.y = points,
                "width" => text_box.width = points.max(1.0),
                "height" => text_box.height = points.max(1.0),
                _ => {}
            }
        }
    }
    if attribute(start, b"filled").as_deref() == Some("f") {
        text_box.fill = Paint::None;
    } else if let Some(fill) = attribute(start, b"fillcolor") {
        text_box.fill = Paint::solid(color_from_hex(fill.trim_start_matches('#'), "#FFFFFF"));
    }
    if attribute(start, b"stroked").as_deref() == Some("f") {
        text_box.stroke.paint = Paint::None;
    } else if let Some(stroke) = attribute(start, b"strokecolor") {
        text_box.stroke.paint =
            Paint::solid(color_from_hex(stroke.trim_start_matches('#'), "#000000"));
    }
    if let Some(weight) =
        attribute(start, b"strokeweight").and_then(|value| vml_length_points(&value))
    {
        text_box.stroke.width = weight;
    }
}

fn append_document_break(
    start: &quick_xml::events::BytesStart<'_>,
    run: &mut Option<TextRun>,
    styles: &Styles,
) {
    let text = &mut run.get_or_insert_with(|| default_text_run(styles)).text;
    if attribute(start, b"type").as_deref() == Some("page") {
        text.push_str(PAGE_BREAK_MARKER);
    } else {
        text.push('\n');
    }
}

fn vml_length_points(value: &str) -> Option<f64> {
    let split = value.find(|character: char| {
        !(character.is_ascii_digit() || matches!(character, '.' | '-' | '+'))
    });
    let (number, unit) = split.map_or((value, "pt"), |index| value.split_at(index));
    let number = number.trim().parse::<f64>().ok()?;
    Some(match unit.trim().to_ascii_lowercase().as_str() {
        "in" => number * 72.0,
        "cm" => number * 72.0 / 2.54,
        "mm" => number * 72.0 / 25.4,
        "px" => number * 0.75,
        _ => number,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NoteReference {
    kind: char,
    id: String,
}

struct Layout<'a> {
    /// The page the body is laid out in: the section's page, or that page
    /// turned on its side for a vertical section.
    setup: PageSetup,
    /// The section's page as it is printed.
    physical: PageSetup,
    /// Nodes of the page already in place on the printed page, which a
    /// vertical section does not turn: headers, footers, pictures and text
    /// boxes.
    upright: Vec<std::ops::Range<usize>>,
    numbering: &'a Numbering,
    footnotes: &'a HashMap<String, Vec<Paragraph>>,
    endnotes: &'a HashMap<String, Vec<Paragraph>>,
    comments: &'a HashMap<String, Vec<Paragraph>>,
    stories: &'a HashMap<String, Vec<Block>>,
    story_references: StoryReferences,
    section_first_page: usize,
    sink: &'a mut dyn PageConsumer,
    max_pages: usize,
    page: Page,
    y: f64,
    warnings: Vec<String>,
    node_counter: usize,
    numbering_counters: HashMap<(String, usize), usize>,
    pending_notes: Vec<NoteReference>,
    default_tab: f64,
    pages_emitted: usize,
}

#[allow(clippy::too_many_arguments)]
fn render_document(
    document: DocumentModel,
    numbering: &Numbering,
    footnotes: &HashMap<String, Vec<Paragraph>>,
    endnotes: &HashMap<String, Vec<Paragraph>>,
    comments: &HashMap<String, Vec<Paragraph>>,
    default_tab: f64,
    sink: &mut dyn PageConsumer,
    max_pages: usize,
) -> Result<Vec<String>> {
    let initial_story_references = document
        .section_ranges
        .first()
        .map(|section| section.stories.clone())
        .unwrap_or_default();
    let mut layout = Layout {
        setup: document.page.flow(),
        physical: document.page.clone(),
        upright: Vec::new(),
        numbering,
        footnotes,
        endnotes,
        comments,
        stories: &document.stories,
        story_references: initial_story_references,
        section_first_page: 1,
        sink,
        max_pages,
        page: Page::new(1, document.page.width, document.page.height, "docx"),
        y: document.page.flow().margin_top,
        warnings: document.warnings,
        node_counter: 0,
        numbering_counters: HashMap::new(),
        pending_notes: Vec::new(),
        default_tab,
        pages_emitted: 0,
    };
    layout.page.description = "DOCX page approximated with deterministic Rust layout".into();
    layout.add_repeating_stories()?;
    let mut block_start = 0usize;
    for (section_index, section) in document.section_ranges.iter().enumerate() {
        if section_index > 0 {
            layout.switch_section(&section.setup, &section.stories)?;
        }
        let block_end = section
            .end_block
            .min(document.blocks.len())
            .max(block_start);
        for block in &document.blocks[block_start..block_end] {
            match block {
                Block::Paragraph(paragraph) => layout.paragraph(paragraph)?,
                Block::Table(table) => layout.table(table)?,
            }
        }
        block_start = block_end;
    }
    for block in &document.blocks[block_start..] {
        match block {
            Block::Paragraph(paragraph) => layout.paragraph(paragraph)?,
            Block::Table(table) => layout.table(table)?,
        }
    }
    layout.finish_document()?;
    Ok(deduplicate(layout.warnings))
}

impl Layout<'_> {
    /// Headers and footers stay horizontal on the printed page, in a vertical
    /// section too, as in Word.
    fn add_repeating_stories(&mut self) -> Result<()> {
        let start = self.page.nodes.len();
        let flow = std::mem::replace(&mut self.setup, self.physical.clone());
        let result = self.add_page_stories();
        self.setup = flow;
        self.keep_upright(start);
        result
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

    /// Where a box laid out at (`x`, `y`) in the turned page of a vertical
    /// section, `along` long down its column and `across` wide, sits on the
    /// printed page: its left, top, width and height.
    fn upright_box(&self, x: f64, y: f64, along: f64, across: f64) -> (f64, f64, f64, f64) {
        (self.physical.width - y - across, x, across, along)
    }

    fn warn_once(&mut self, warning: String) {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    fn add_page_stories(&mut self) -> Result<()> {
        let first_page = self.page.number == self.section_first_page;
        let even_page = self.page.number.is_multiple_of(2);
        let header_id = if first_page && self.story_references.title_page {
            self.story_references
                .header_first
                .as_ref()
                .or(self.story_references.header_default.as_ref())
        } else if even_page {
            self.story_references
                .header_even
                .as_ref()
                .or(self.story_references.header_default.as_ref())
        } else {
            self.story_references.header_default.as_ref()
        }
        .cloned();
        let footer_id = if first_page && self.story_references.title_page {
            self.story_references
                .footer_first
                .as_ref()
                .or(self.story_references.footer_default.as_ref())
        } else if even_page {
            self.story_references
                .footer_even
                .as_ref()
                .or(self.story_references.footer_default.as_ref())
        } else {
            self.story_references.footer_default.as_ref()
        }
        .cloned();
        let header = header_id
            .as_deref()
            .and_then(|id| self.stories.get(id))
            .map_or(&[][..], Vec::as_slice);
        let footer = footer_id
            .as_deref()
            .and_then(|id| self.stories.get(id))
            .map_or(&[][..], Vec::as_slice);
        self.add_story(header, false)?;
        self.add_story(footer, true)
    }

    fn add_story(&mut self, blocks: &[Block], footer: bool) -> Result<()> {
        if blocks.is_empty() {
            return Ok(());
        }
        let available =
            (self.setup.width - self.setup.margin_left - self.setup.margin_right).max(12.0);
        let mut y = if footer {
            self.setup.height - self.setup.margin_bottom + 10.0
        } else {
            10.0
        };
        for block in blocks {
            match block {
                Block::Paragraph(paragraph) => {
                    let materialized = materialize_page_fields(&paragraph.runs, self.page.number);
                    let lines = wrap_runs(&materialized, available);
                    for runs in lines {
                        let font_size = runs.iter().map(|run| run.font_size).fold(10.0, f64::max);
                        y += font_size;
                        let anchor = paragraph.style.anchor();
                        let x = match anchor {
                            TextAnchor::Start => self.setup.margin_left,
                            TextAnchor::Middle => self.setup.width / 2.0,
                            TextAnchor::End => self.setup.width - self.setup.margin_right,
                        };
                        let mut segments = place_tabbed_line(
                            runs,
                            x,
                            anchor,
                            self.setup.margin_left,
                            &paragraph.style.tabs,
                            None,
                            self.default_tab,
                        );
                        if paragraph.style.right_to_left() {
                            embed_right_to_left(&mut segments);
                        }
                        let kind = if footer { "footer" } else { "header" };
                        self.push_line_segments(
                            segments,
                            y,
                            &format!("docx-{kind}-{}", self.page.number),
                            &SourceMeta {
                                kind: kind.into(),
                                semantic_role: "repeating-story".into(),
                                ..SourceMeta::default()
                            },
                            None,
                        );
                        y += font_size * 0.15;
                    }
                    for image in &paragraph.images {
                        self.node_counter += 1;
                        self.page.nodes.push(Node::Image {
                            id: format!(
                                "docx-{}-image-{}-{}",
                                if footer { "footer" } else { "header" },
                                self.page.number,
                                self.node_counter
                            ),
                            href: image.href.clone(),
                            x: self.setup.margin_left,
                            y,
                            width: image.width.min(available),
                            height: image.height,
                            transform: IDENTITY,
                            opacity: 1.0,
                            clip_id: None,
                            meta: SourceMeta {
                                kind: if footer {
                                    "footer-image"
                                } else {
                                    "header-image"
                                }
                                .into(),
                                alt_text: image.alt_text.clone(),
                                ..SourceMeta::default()
                            },
                        });
                    }
                }
                Block::Table(table) => self.add_story_table(table, &mut y, footer),
            }
        }
        Ok(())
    }

    fn add_story_table(&mut self, table: &Table, y: &mut f64, footer: bool) {
        let available =
            (self.setup.width - self.setup.margin_left - self.setup.margin_right).max(12.0);
        let column_count = table
            .rows
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|cell| cell.grid_span.max(1))
                    .sum::<usize>()
            })
            .max()
            .unwrap_or(0)
            .max(table.grid_widths.len());
        if column_count == 0 {
            return;
        }
        let widths = if table.grid_widths.len() >= column_count {
            let total = table.grid_widths.iter().take(column_count).sum::<f64>();
            if total > 0.0 {
                table
                    .grid_widths
                    .iter()
                    .take(column_count)
                    .map(|width| width / total * available)
                    .collect::<Vec<_>>()
            } else {
                vec![available / column_count as f64; column_count]
            }
        } else {
            vec![available / column_count as f64; column_count]
        };
        // Headers and footers are laid out on the printed page, so their
        // cells take their own direction in a vertical section too.
        let room = CellRoom {
            vertical_section: false,
            longest_column: (self.setup.height - self.setup.margin_top - self.setup.margin_bottom)
                .max(12.0),
        };
        for (row_index, row) in table.rows.iter().enumerate() {
            let row_height = table_row_height(row, &widths, room);
            let mut x = self.setup.margin_left;
            let mut column_index = 0usize;
            for cell in &row.cells {
                if column_index >= widths.len() {
                    break;
                }
                let span = cell.grid_span.max(1).min(widths.len() - column_index);
                let width = widths[column_index..column_index + span]
                    .iter()
                    .sum::<f64>();
                self.node_counter += 1;
                self.page.nodes.push(Node::Path {
                    id: format!("docx-story-table-cell-{}", self.node_counter),
                    d: format!(
                        "M {} {} H {} V {} H {} Z",
                        fmt(x),
                        fmt(*y),
                        fmt(x + width),
                        fmt(*y + row_height),
                        fmt(x)
                    ),
                    fill_rule: "nonzero".into(),
                    fill: cell.fill.as_deref().map_or(Paint::None, Paint::solid),
                    stroke: Stroke::default(),
                    transform: IDENTITY,
                    clip_id: None,
                    meta: SourceMeta {
                        kind: if footer {
                            "footer-table-cell"
                        } else {
                            "header-table-cell"
                        }
                        .into(),
                        source_id: format!("R{}C{}", row_index + 1, column_index + 1),
                        semantic_role: "repeating-story-cell".into(),
                        ..SourceMeta::default()
                    },
                });
                let edges = cell_edges(
                    &table.borders,
                    &cell.borders,
                    row_index == 0,
                    row_index + 1 == table.rows.len(),
                    column_index == 0,
                    column_index + span >= widths.len(),
                );
                self.push_cell_borders(
                    edges,
                    x,
                    *y,
                    width,
                    row_height,
                    if footer {
                        "footer-table-border"
                    } else {
                        "header-table-border"
                    },
                    &format!("R{}C{}", row_index + 1, column_index + 1),
                );
                let flow = cell.flow(room);
                let (origin_x, origin_y, frame_width, frame_height, inset_x, inset_y) =
                    if flow.turned() {
                        (0.0, 0.0, row_height, width, CELL_BORDER / 2.0, CELL_MARGIN)
                    } else {
                        (x, *y, width, row_height, CELL_MARGIN, CELL_BORDER / 2.0)
                    };
                let first_node = self.page.nodes.len();
                let mut cell_y = origin_y + inset_y;
                for paragraph in &cell.paragraphs {
                    let materialized = materialize_page_fields(&paragraph.runs, self.page.number);
                    let anchor = paragraph.style.anchor();
                    let text_x = match anchor {
                        TextAnchor::Start => origin_x + inset_x,
                        TextAnchor::Middle => origin_x + frame_width / 2.0,
                        TextAnchor::End => origin_x + frame_width - inset_x,
                    };
                    let spacing = paragraph
                        .style
                        .line_spacing
                        .unwrap_or(LineSpacing::Multiple(1.0));
                    cell_y += paragraph.style.space_before.unwrap_or(0.0);
                    for runs in wrap_runs(&materialized, (frame_width - 2.0 * inset_x).max(6.0)) {
                        if runs.is_empty() {
                            continue;
                        }
                        let (font_size, family) = line_font(&runs);
                        let (line_height, ascent) =
                            line_metrics(spacing, font_size.max(1.0), family);
                        let baseline = line_baseline(
                            flow,
                            cell_y,
                            line_height,
                            ascent,
                            (origin_y, origin_y + frame_height),
                        );
                        cell_y += line_height;
                        let mut segments = place_tabbed_line(
                            runs,
                            text_x,
                            anchor,
                            origin_x + inset_x,
                            &paragraph.style.tabs,
                            None,
                            self.default_tab,
                        );
                        if paragraph.style.right_to_left() {
                            embed_right_to_left(&mut segments);
                        }
                        self.push_line_segments(
                            segments,
                            baseline,
                            "docx-story-table-text",
                            &SourceMeta {
                                kind: if footer {
                                    "footer-table-text"
                                } else {
                                    "header-table-text"
                                }
                                .into(),
                                semantic_role: "repeating-story-cell".into(),
                                ..SourceMeta::default()
                            },
                            None,
                        );
                    }
                    cell_y += paragraph.style.space_after.unwrap_or(0.0);
                }
                self.turn_laid_out_text(
                    first_node,
                    flow,
                    flow.cell_matrix(x, *y, width, row_height),
                );
                x += width;
                column_index += span;
            }
            *y += row_height;
        }
    }

    /// Turns the text of a vertical cell or frame, laid out from
    /// `first_node` on in its turned frame, onto the page, and turns its East
    /// Asian characters back where its direction asks for that.
    fn turn_laid_out_text(&mut self, first_node: usize, flow: TextFlow, matrix: Matrix) {
        if flow == TextFlow::Horizontal || first_node >= self.page.nodes.len() {
            return;
        }
        let laid_out = self.page.nodes.split_off(first_node);
        for node in laid_out {
            self.page
                .nodes
                .extend(turn_node(node, matrix, flow.turns_east_asian()));
        }
    }

    fn push_line_segments(
        &mut self,
        segments: Vec<LineSegment>,
        y: f64,
        id_prefix: &str,
        meta: &SourceMeta,
        clip_id: Option<&str>,
    ) {
        for segment in segments {
            if let Some((start, end, leader, paint)) = segment.leader {
                let (offset, dash_array, line_cap, width) = match leader {
                    TabLeader::Dot => (0.0, vec![0.01, 2.6], LineCap::Round, 0.9),
                    TabLeader::Hyphen => (-2.5, vec![3.0, 2.0], LineCap::Butt, 0.6),
                    _ => (1.5, Vec::new(), LineCap::Butt, 0.6),
                };
                self.node_counter += 1;
                self.page.nodes.push(Node::Path {
                    id: format!("{id_prefix}-leader-{}", self.node_counter),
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
                    clip_id: clip_id.map(str::to_owned),
                    meta: SourceMeta {
                        kind: "tab-leader".into(),
                        ..meta.clone()
                    },
                });
            }
            if segment.runs.is_empty() {
                continue;
            }
            self.node_counter += 1;
            self.page.nodes.push(Node::Text {
                id: format!("{id_prefix}-{}", self.node_counter),
                x: segment.x,
                y,
                runs: segment.runs,
                anchor: segment.anchor,
                transform: IDENTITY,
                opacity: 1.0,
                stroke: Stroke::default(),
                clip_id: clip_id.map(str::to_owned),
                meta: meta.clone(),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_cell_borders(
        &mut self,
        edges: [Option<BorderLine>; 4],
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        kind: &str,
        source_id: &str,
    ) {
        let paths = [
            format!("M {} {} H {}", fmt(x), fmt(y), fmt(x + width)),
            format!("M {} {} V {}", fmt(x + width), fmt(y), fmt(y + height)),
            format!("M {} {} H {}", fmt(x), fmt(y + height), fmt(x + width)),
            format!("M {} {} V {}", fmt(x), fmt(y), fmt(y + height)),
        ];
        for (edge, d) in edges.into_iter().zip(paths) {
            let Some(line) = edge else {
                continue;
            };
            self.node_counter += 1;
            self.page.nodes.push(Node::Path {
                id: format!("docx-{kind}-{}", self.node_counter),
                d,
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                stroke: Stroke {
                    paint: Paint::solid(&line.color),
                    width: line.width,
                    line_cap: LineCap::Square,
                    miter_limit: 10.0,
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

    fn paragraph(&mut self, paragraph: &Paragraph) -> Result<()> {
        let Some(frame) = paragraph
            .style
            .frame
            .as_ref()
            .filter(|_| self.physical.vertical())
        else {
            return self.paragraph_in_flow(paragraph, None);
        };
        // A frame in a vertical section stands on the printed page, placed
        // from its margins, and its text runs the section's way unless the
        // paragraph names its own direction.
        if paragraph.page_break_before && !self.page.nodes.is_empty() {
            self.flush_page(true)?;
        }
        if !matches!(frame.vertical.as_str(), "page" | "margin") {
            self.warn_paragraph_anchor("paragraph");
        }
        let start = self.page.nodes.len();
        let turned = std::mem::replace(&mut self.setup, self.physical.clone());
        let section_flow = std::mem::take(&mut self.physical.flow);
        let flow_y = std::mem::replace(&mut self.y, self.setup.margin_top);
        let result = self.paragraph_in_flow(paragraph, Some(section_flow));
        self.y = flow_y;
        self.physical.flow = section_flow;
        self.setup = turned;
        if start < self.page.nodes.len() {
            self.upright.push(start..self.page.nodes.len());
        }
        result
    }

    /// Lays out a paragraph in the flow, or at its frame. `upright_frame` is
    /// the direction of a vertical section whose framed paragraph is being
    /// laid out on the printed page.
    fn paragraph_in_flow(
        &mut self,
        paragraph: &Paragraph,
        upright_frame: Option<TextFlow>,
    ) -> Result<()> {
        if upright_frame.is_none() && paragraph.page_break_before && !self.page.nodes.is_empty() {
            self.flush_page(true)?;
        }
        let style = &paragraph.style;
        let vertical = self.physical.vertical();
        // Word turns a paragraph's own text direction only in a frame.
        let frame_flow = style
            .frame
            .as_ref()
            .map(|_| {
                style
                    .text_direction
                    .unwrap_or(upright_frame.unwrap_or_default())
            })
            .unwrap_or_default();
        // A framed paragraph is laid out at its frame and leaves the flow
        // where it was.
        let frame = style.frame.as_ref().map(|frame| {
            let x = match frame.horizontal.as_str() {
                "page" => frame.x,
                _ => self.setup.margin_left + frame.x,
            };
            let y = match frame.vertical.as_str() {
                "page" => frame.y,
                "margin" => self.setup.margin_top + frame.y,
                _ => self.y + frame.y,
            };
            let width = if frame.width > 0.0 {
                frame.width
            } else {
                self.setup.width - self.setup.margin_right - x
            };
            (x, y, width)
        });
        let flow_y = self.y;
        if let Some((_, y, _)) = frame {
            self.y = y;
        }
        self.y += style.space_before.unwrap_or(0.0);
        let (left, available) = match frame {
            Some((x, _, width)) => (
                x + style.left_indent.unwrap_or(0.0),
                (width - style.left_indent.unwrap_or(0.0) - style.right_indent.unwrap_or(0.0))
                    .max(12.0),
            ),
            None => {
                let left = self.setup.margin_left + style.left_indent.unwrap_or(0.0);
                let right = self.setup.margin_right + style.right_indent.unwrap_or(0.0);
                (left, (self.setup.width - left - right).max(12.0))
            }
        };
        // Pictures behind the text come first, then text boxes, then the
        // other pictures, as Word stacks them.
        for image in paragraph
            .images
            .iter()
            .filter(|image| image.floating && image.behind)
        {
            self.place_image(image, left, available)?;
        }
        for text_box in &paragraph.text_boxes {
            if vertical {
                self.upright_text_box(text_box)?;
                continue;
            }
            if !text_box.floating && self.y + text_box.height > self.bottom() {
                self.flush_page(true)?;
            }
            let position = floating_text_box_position(text_box, &self.setup, self.y);
            self.floating_text_box(text_box, position);
            if !text_box.floating {
                self.y += text_box.height + 4.0;
            }
        }
        for image in paragraph
            .images
            .iter()
            .filter(|image| !(image.floating && image.behind))
        {
            self.place_image(image, left, available)?;
        }
        let numbered_runs = self.numbered_runs(paragraph);
        if let (Some((x, y, _)), Some(frame_style)) = (frame, style.frame.as_ref())
            && frame_flow.turned()
        {
            let runs = self.materialize_fields(&numbered_runs);
            self.turned_frame_text(&runs, style, (x, y), frame_style, frame_flow);
            self.y = flow_y;
            return Ok(());
        }
        let first_text_node = self.page.nodes.len();
        let line_spacing = style.line_spacing.unwrap_or(LineSpacing::Multiple(1.0));
        let page_segments = split_runs_on_page_breaks(&numbered_runs);
        let mut paragraph_line_index = 0usize;
        for (segment_index, segment) in page_segments.iter().enumerate() {
            let materialized = self.materialize_fields(segment);
            for runs in wrap_runs(&materialized, available) {
                if runs.is_empty() {
                    continue;
                }
                let (font_size, family) = line_font(&runs);
                // How tall the line is, and how far below its top the
                // baseline sits.
                let (line_height, ascent) = line_metrics(line_spacing, font_size.max(1.0), family);
                if frame.is_none() && self.y + line_height > self.bottom() {
                    self.flush_page(true)?;
                }
                let baseline = self.y + ascent;
                let anchor = style.anchor();
                let first_indent = if paragraph_line_index == 0 {
                    style.first_line_indent.unwrap_or(0.0)
                } else {
                    0.0
                };
                // A right-to-left paragraph indents its first line from the
                // right.
                let x = match anchor {
                    TextAnchor::Start => left + first_indent,
                    TextAnchor::Middle => left + available / 2.0,
                    TextAnchor::End if style.right_to_left() => left + available - first_indent,
                    TextAnchor::End => left + available,
                };
                // A hanging indent is also a tab stop for the first line,
                // which is how a list number's tab reaches the text column.
                let hanging = (first_indent < 0.0).then_some(left);
                let mut segments = place_tabbed_line(
                    runs,
                    x,
                    anchor,
                    self.setup.margin_left,
                    &style.tabs,
                    hanging,
                    self.default_tab,
                );
                if style.right_to_left() {
                    embed_right_to_left(&mut segments);
                }
                self.push_line_segments(
                    segments,
                    baseline,
                    "docx-text",
                    &SourceMeta {
                        kind: "text".into(),
                        semantic_role: "paragraph".into(),
                        ..SourceMeta::default()
                    },
                    None,
                );
                self.y += line_height;
                paragraph_line_index += 1;
            }
            if segment_index + 1 < page_segments.len() {
                self.flush_page(true)?;
            }
        }
        if frame.is_some() {
            // `lrTbV`: the lines stay, their East Asian characters lie down.
            self.turn_laid_out_text(first_text_node, frame_flow, IDENTITY);
            self.y = flow_y;
            return Ok(());
        }
        self.y += style.space_after.unwrap_or(8.0);
        Ok(())
    }

    fn place_image(&mut self, image: &InlineImage, left: f64, available: f64) -> Result<()> {
        let vertical = self.physical.vertical();
        // The picture's extent along the line, and the room it takes from
        // the flow. An anchored picture keeps its own extent; one in the
        // text flow is narrowed to the line. In a vertical section that line
        // is a column, down which the upright picture's height runs.
        let (along, across) = if image.floating {
            (
                image.width,
                image.height * (image.width / image.width.max(1.0)),
            )
        } else if vertical {
            let height = image.height.min(available);
            (height, image.width * (height / image.height.max(1.0)))
        } else {
            let width = image.width.min(available);
            (width, image.height * (width / image.width.max(1.0)))
        };
        if !image.floating && self.y + across > self.bottom() {
            self.flush_page(true)?;
        }
        let start = self.page.nodes.len();
        let (image_x, image_y, displayed_width, displayed_height) = if image.floating {
            let (x, y) = if vertical {
                self.warn_paragraph_anchor(&image.vertical_relative);
                floating_image_position(image, &self.physical, self.physical.margin_top)
            } else {
                floating_image_position(image, &self.setup, self.y)
            };
            (x, y, along, across)
        } else if vertical {
            self.upright_box(left, self.y, along, across)
        } else {
            (left, self.y, along, across)
        };
        self.node_counter += 1;
        if let Some(chart) = &image.chart {
            self.page.nodes.extend(crate::ooxml::chart::render_chart(
                chart,
                image_x,
                image_y,
                displayed_width,
                displayed_height,
                &format!("docx-chart-{}", self.node_counter),
            ));
        } else {
            self.page.nodes.push(Node::Image {
                id: format!("docx-image-{}", self.node_counter),
                href: image.href.clone(),
                x: image_x,
                y: image_y,
                width: displayed_width,
                height: displayed_height,
                transform: IDENTITY,
                opacity: 1.0,
                clip_id: None,
                meta: SourceMeta {
                    kind: if image.floating {
                        "floating-image"
                    } else {
                        "image"
                    }
                    .into(),
                    alt_text: image.alt_text.clone(),
                    ..SourceMeta::default()
                },
            });
        }
        self.keep_upright(start);
        if !image.floating {
            self.y += across + 4.0;
        }
        Ok(())
    }

    /// Lays out the text of a frame whose direction turns it, in the frame
    /// turned on its side from (0, 0), and turns it onto the page at
    /// (`x`, `y`). Its lines are as long as the frame is tall, or as its
    /// longest line when the frame leaves its height to the text; the frame
    /// is as wide as its lines when it names no width.
    fn turned_frame_text(
        &mut self,
        runs: &[TextRun],
        style: &ParagraphStyle,
        (x, y): (f64, f64),
        frame: &Frame,
        flow: TextFlow,
    ) {
        let longest =
            (self.setup.height - self.setup.margin_top - self.setup.margin_bottom).max(12.0);
        let natural = wrap_runs(runs, f64::INFINITY)
            .iter()
            .map(|line| runs_width(line))
            .fold(0.0, f64::max)
            .min(longest)
            + 0.01;
        let along = match frame.height {
            Some((height, true)) => height,
            Some((height, false)) => natural.max(height),
            None => natural,
        }
        .max(6.0);
        let spacing = style.line_spacing.unwrap_or(LineSpacing::Multiple(1.0));
        let lines: Vec<_> = wrap_runs(runs, along)
            .into_iter()
            .filter(|line| !line.is_empty())
            .map(|line| {
                let (font, family) = line_font(&line);
                let (height, ascent) = line_metrics(spacing, font.max(1.0), family);
                (line, height, ascent)
            })
            .collect();
        let across = if frame.width > 0.0 {
            frame.width
        } else {
            lines.iter().map(|(_, height, _)| height).sum()
        };
        let anchor = style.anchor();
        let line_x = match anchor {
            TextAnchor::Start => 0.0,
            TextAnchor::Middle => along / 2.0,
            TextAnchor::End => along,
        };
        let first_node = self.page.nodes.len();
        let mut top = 0.0;
        for (line, height, ascent) in lines {
            let baseline = line_baseline(flow, top, height, ascent, (0.0, across));
            top += height;
            let mut segments = place_tabbed_line(
                line,
                line_x,
                anchor,
                0.0,
                &style.tabs,
                None,
                self.default_tab,
            );
            if style.right_to_left() {
                embed_right_to_left(&mut segments);
            }
            self.push_line_segments(
                segments,
                baseline,
                "docx-frame-text",
                &SourceMeta {
                    kind: "text".into(),
                    semantic_role: "paragraph".into(),
                    ..SourceMeta::default()
                },
                None,
            );
        }
        self.turn_laid_out_text(first_node, flow, flow.cell_matrix(x, y, across, along));
    }

    /// A vertical section places Word's anchored pictures, text boxes and frames on
    /// the printed page, from its margins. One anchored to its paragraph
    /// would need the paragraph's column, which is not followed.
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

    /// A text box in a vertical section stays upright on the printed page,
    /// with its own text horizontal, as Word draws it. One in the text flow
    /// takes its width from the columns.
    fn upright_text_box(&mut self, text_box: &FloatingTextBox) -> Result<()> {
        if !text_box.floating && self.y + text_box.width > self.bottom() {
            self.flush_page(true)?;
        }
        let start = self.page.nodes.len();
        let position = if text_box.floating {
            self.warn_paragraph_anchor(&text_box.vertical_relative);
            floating_text_box_position(text_box, &self.physical, self.physical.margin_top)
        } else {
            let (x, y, _, _) = self.upright_box(
                self.setup.margin_left,
                self.y,
                text_box.height,
                text_box.width,
            );
            (x, y)
        };
        self.floating_text_box(text_box, position);
        self.keep_upright(start);
        if !text_box.floating {
            self.y += text_box.width + 4.0;
        }
        Ok(())
    }

    fn floating_text_box(&mut self, text_box: &FloatingTextBox, (x, y): (f64, f64)) {
        let width = text_box.width.max(1.0);
        let height = text_box.height.max(1.0);
        self.node_counter += 1;
        let clip_id = format!("docx-text-box-clip-{}", self.node_counter);
        // The clip is sized once the content is laid out. Word's default for a
        // text box is `noAutofit`, which lets text spill past the frame rather
        // than disappear, so a clip fixed to the declared height would hide
        // paragraphs the author can see.
        let clip_index = self.page.clips.len();
        self.page.clips.push(crate::ir::ClipPath {
            id: clip_id.clone(),
            d: String::new(),
            transform: IDENTITY,
            fill_rule: "nonzero".into(),
            parent_id: None,
            additional_paths: Vec::new(),
        });
        self.page.nodes.push(Node::Path {
            id: format!("docx-floating-text-box-{}", self.node_counter),
            d: format!(
                "M {} {} H {} V {} H {} Z",
                fmt(x),
                fmt(y),
                fmt(x + width),
                fmt(y + height),
                fmt(x)
            ),
            fill_rule: "nonzero".into(),
            fill: text_box.fill.clone(),
            stroke: text_box.stroke.clone(),
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta {
                kind: "floating-text-box".into(),
                alt_text: text_box.alt_text.clone(),
                ..SourceMeta::default()
            },
        });
        // Without insets of its own, the box keeps 4 points all round.
        let [inset_left, inset_top, inset_right] = text_box.insets.unwrap_or([4.0; 3]);
        let mut text_y = y + inset_top;
        for paragraph in &text_box.paragraphs {
            for image in &paragraph.images {
                let image_width = image.width.min((width - 8.0).max(1.0));
                let image_height = image.height * (image_width / image.width.max(1.0));
                self.node_counter += 1;
                self.page.nodes.push(Node::Image {
                    id: format!("docx-text-box-image-{}", self.node_counter),
                    href: image.href.clone(),
                    x: x + 4.0,
                    y: text_y,
                    width: image_width,
                    height: image_height,
                    transform: IDENTITY,
                    opacity: 1.0,
                    clip_id: Some(clip_id.clone()),
                    meta: SourceMeta {
                        kind: "text-box-image".into(),
                        alt_text: image.alt_text.clone(),
                        ..SourceMeta::default()
                    },
                });
                text_y += image_height + 2.0;
            }
            let numbered = self.numbered_runs(paragraph);
            let materialized = self.materialize_fields(&numbered);
            let spacing = paragraph.style.line_spacing;
            for runs in wrap_runs(&materialized, (width - inset_left - inset_right).max(6.0)) {
                // A paragraph that names its line spacing is laid out as in
                // the body; otherwise one line per font size, as before.
                let advance = match spacing {
                    Some(spacing) => {
                        let (size, family) = line_font(&runs);
                        let (height, ascent) = line_metrics(spacing, size.max(1.0), family);
                        text_y += ascent;
                        height - ascent
                    }
                    None => {
                        let size = runs.iter().map(|run| run.font_size).fold(11.0, f64::max);
                        text_y += size;
                        size * 0.2
                    }
                };
                let anchor = paragraph.style.anchor();
                let text_x = match anchor {
                    TextAnchor::Start => x + inset_left,
                    TextAnchor::Middle => x + inset_left + (width - inset_left - inset_right) / 2.0,
                    TextAnchor::End => x + width - inset_right,
                };
                let mut segments = place_tabbed_line(
                    runs,
                    text_x,
                    anchor,
                    x + inset_left,
                    &paragraph.style.tabs,
                    None,
                    self.default_tab,
                );
                if paragraph.style.right_to_left() {
                    embed_right_to_left(&mut segments);
                }
                self.push_line_segments(
                    segments,
                    text_y,
                    "docx-text-box-text",
                    &SourceMeta {
                        kind: "text-box-text".into(),
                        semantic_role: "text-box".into(),
                        ..SourceMeta::default()
                    },
                    Some(&clip_id),
                );
                text_y += advance;
            }
        }
        // Clip to the frame or to the overflow, whichever is taller, and never
        // past the page so a runaway box cannot paint over everything.
        let clip_bottom = (text_y + 2.0).max(y + height).min(self.page.height);
        if let Some(clip) = self.page.clips.get_mut(clip_index) {
            clip.d = format!(
                "M {} {} H {} V {} H {} Z",
                fmt(x),
                fmt(y),
                fmt(x + width),
                fmt(clip_bottom),
                fmt(x)
            );
        }
    }

    fn numbered_runs(&mut self, paragraph: &Paragraph) -> Vec<TextRun> {
        if paragraph.numbering_id.is_empty() || paragraph.numbering_id == "0" {
            return paragraph.runs.clone();
        }
        let Some(marker) = self.numbering.marker(
            &paragraph.numbering_id,
            paragraph.numbering_level,
            &mut self.numbering_counters,
        ) else {
            return paragraph.runs.clone();
        };
        let mut marker_run = paragraph.runs.first().cloned().unwrap_or(TextRun {
            text: String::new(),
            font_family: "Calibri, Arial, sans-serif".into(),
            font_size: 11.0,
            fill: Paint::solid("#000000"),
            ..TextRun::default()
        });
        let suffix = self
            .numbering
            .level(&paragraph.numbering_id, paragraph.numbering_level)
            .map_or("\t", |level| level.suffix);
        marker_run.text = format!("{marker}{suffix}");
        std::iter::once(marker_run)
            .chain(paragraph.runs.iter().cloned())
            .collect()
    }

    fn materialize_fields(&mut self, runs: &[TextRun]) -> Vec<TextRun> {
        let (runs, references) = materialize_note_fields(runs, self.page.number);
        for reference in references {
            if !self.pending_notes.contains(&reference) {
                self.pending_notes.push(reference);
            }
        }
        runs
    }

    fn table(&mut self, table: &Table) -> Result<()> {
        let available = self.setup.width - self.setup.margin_left - self.setup.margin_right;
        let column_count = table
            .rows
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|cell| cell.grid_span.max(1))
                    .sum::<usize>()
            })
            .max()
            .unwrap_or(0)
            .max(table.grid_widths.len());
        if column_count == 0 {
            return Ok(());
        }
        let widths = if table.grid_widths.len() >= column_count {
            let total: f64 = table.grid_widths.iter().take(column_count).sum();
            if total > 0.0 {
                table
                    .grid_widths
                    .iter()
                    .take(column_count)
                    .map(|width| width / total * available)
                    .collect::<Vec<_>>()
            } else {
                vec![available / column_count as f64; column_count]
            }
        } else {
            vec![available / column_count as f64; column_count]
        };
        let room = CellRoom {
            vertical_section: self.physical.vertical(),
            longest_column: (self.setup.height - self.setup.margin_top - self.setup.margin_bottom)
                .max(12.0),
        };
        if room.vertical_section
            && let Some(direction) = table
                .rows
                .iter()
                .flat_map(|row| &row.cells)
                .filter_map(|cell| cell.direction)
                .find(|direction| !matches!(direction, TextFlow::Horizontal | TextFlow::Downward))
        {
            self.warn_once(format!(
                "DOCX table cell text direction {} in a vertical tbRl section is laid out top to bottom with the section",
                direction.value()
            ));
        }
        let row_spans = vertical_spans(table, &widths);
        let row_heights = table_row_heights(table, &widths, &row_spans, room);
        // `<w:tblHeader>` on the table's leading rows repeats them at the top
        // of every page the table continues on. Word repeats only the unbroken
        // run of flagged rows that starts the table; a flagged row after an
        // unflagged one is an ordinary row.
        let header_rows = table.rows.iter().take_while(|row| row.header).count();
        let header_height: f64 = row_heights[..header_rows].iter().sum();
        for row_index in 0..table.rows.len() {
            if self.y + row_heights[row_index] > self.bottom() {
                self.flush_page(true)?;
                // Header rows taller than the page are not repeated, as in
                // Word, so they cannot push every row off its page.
                if row_index >= header_rows
                    && header_rows > 0
                    && self.y + header_height <= self.bottom()
                {
                    for header_index in 0..header_rows {
                        self.table_row(
                            table,
                            &widths,
                            &row_spans,
                            &row_heights,
                            header_index,
                            header_rows,
                            room,
                        );
                    }
                }
            }
            self.table_row(
                table,
                &widths,
                &row_spans,
                &row_heights,
                row_index,
                table.rows.len(),
                room,
            );
        }
        // The paragraph after a table starts at its bottom border; its own
        // spacing before is the only gap.
        Ok(())
    }

    /// Draws one table row at `self.y` and moves below it. `drawn_rows` ends
    /// the run of rows drawn together: a merged block is cut off there, so a
    /// repeated header row does not reach into the data rows under it.
    #[allow(clippy::too_many_arguments)]
    fn table_row(
        &mut self,
        table: &Table,
        widths: &[f64],
        row_spans: &[Vec<usize>],
        row_heights: &[f64],
        row_index: usize,
        drawn_rows: usize,
        room: CellRoom,
    ) {
        let row = &table.rows[row_index];
        let row_height = row_heights[row_index];
        let mut x = self.setup.margin_left;
        let mut column_index = 0usize;
        for (cell_index, cell) in row.cells.iter().enumerate() {
            if column_index >= widths.len() {
                break;
            }
            let span = cell.grid_span.max(1).min(widths.len() - column_index);
            let width = widths[column_index..column_index + span]
                .iter()
                .sum::<f64>();
            let rows_covered = row_spans[row_index][cell_index];
            // Whether the row below continues this cell's merged block.
            let merged_below = row_index + 1 < drawn_rows
                && row_spans
                    .get(row_index + 1)
                    .zip(table.rows.get(row_index + 1))
                    .is_some_and(|(spans, below)| {
                        placed_cells(below, widths)
                            .iter()
                            .zip(spans)
                            .any(|(&(start, _, _), &covered)| start == column_index && covered == 0)
                    });
            self.node_counter += 1;
            self.page.nodes.push(Node::Path {
                id: format!("docx-table-cell-{}", self.node_counter),
                // A fill reaches a quarter point into the next cell and
                // row, which paint over it, so anti-aliasing leaves no
                // light seam between two shaded cells.
                d: format!(
                    "M {} {} H {} V {} H {} Z",
                    fmt(x),
                    fmt(self.y),
                    fmt(x
                        + width
                        + if column_index + span < widths.len() {
                            0.25
                        } else {
                            0.0
                        }),
                    fmt(self.y
                        + row_height
                        + if row_index + 1 < table.rows.len() {
                            0.25
                        } else {
                            0.0
                        }),
                    fmt(x)
                ),
                fill_rule: "nonzero".into(),
                fill: cell.fill.as_deref().map_or(Paint::None, Paint::solid),
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta {
                    kind: "table-cell".into(),
                    source_id: format!("R{}C{}", row_index + 1, column_index + 1),
                    semantic_role: "cell".into(),
                    ..SourceMeta::default()
                },
            });
            let mut edges = cell_edges(
                &table.borders,
                &cell.borders,
                row_index == 0,
                row_index + 1 == table.rows.len(),
                column_index == 0,
                column_index + span >= widths.len(),
            );
            // Cells merged down several rows draw no line between them.
            if rows_covered == 0 {
                edges[0] = None;
            }
            if merged_below {
                edges[2] = None;
            }
            self.push_cell_borders(
                edges,
                x,
                self.y,
                width,
                row_height,
                "table-border",
                &format!("R{}C{}", row_index + 1, column_index + 1),
            );
            if rows_covered == 0 {
                // Word shows nothing of a cell merged into the one above.
                x += width;
                column_index += span;
                continue;
            }
            // A merged block's text sits in the whole block when the
            // block fits on this page.
            let rows_covered = rows_covered.min(drawn_rows - row_index);
            let block_height = if rows_covered > 1 {
                let height: f64 = row_heights[row_index..row_index + rows_covered]
                    .iter()
                    .sum();
                if self.y + height <= self.bottom() {
                    height
                } else {
                    row_height
                }
            } else {
                row_height
            };
            // A vertical cell is laid out in its frame turned on its side,
            // from (0, 0), and turned onto the page afterwards: its lines
            // run along the cell's height and stack across its width.
            let flow = cell.flow(room);
            let (origin_x, origin_y, frame_width, frame_height, inset_x, inset_y) =
                if !flow.turned() {
                    (
                        x,
                        self.y,
                        width,
                        block_height,
                        CELL_MARGIN,
                        CELL_BORDER / 2.0,
                    )
                } else {
                    (
                        0.0,
                        0.0,
                        block_height,
                        width,
                        CELL_BORDER / 2.0,
                        CELL_MARGIN,
                    )
                };
            let first_node = self.page.nodes.len();
            let stack = cell_stack_height(cell, (frame_width - 2.0 * inset_x).max(6.0));
            let free = (frame_height - stack - 2.0 * inset_y).max(0.0);
            let mut cell_y = origin_y
                + inset_y
                + match cell.vertical_align {
                    CellAlign::Top => 0.0,
                    CellAlign::Center => free / 2.0,
                    CellAlign::Bottom => free,
                };
            for paragraph in &cell.paragraphs {
                let numbered_runs = self.numbered_runs(paragraph);
                let materialized = self.materialize_fields(&numbered_runs);
                let spacing = paragraph
                    .style
                    .line_spacing
                    .unwrap_or(LineSpacing::Multiple(1.0));
                cell_y += paragraph.style.space_before.unwrap_or(0.0);
                let left_indent = paragraph.style.left_indent.unwrap_or(0.0).max(0.0);
                let lines = wrap_runs(
                    &materialized,
                    (frame_width - 2.0 * inset_x - left_indent).max(6.0),
                );
                // `w:jc` on a cell paragraph aligns it within the cell.
                let anchor = paragraph.style.anchor();
                for (line_index, runs) in lines.into_iter().enumerate() {
                    if runs.is_empty() {
                        continue;
                    }
                    let first_indent = if line_index == 0 {
                        paragraph.style.first_line_indent.unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    let text_x = match anchor {
                        TextAnchor::Start => (origin_x + inset_x + left_indent + first_indent)
                            .max(origin_x + inset_x),
                        TextAnchor::Middle => origin_x + frame_width / 2.0,
                        TextAnchor::End => origin_x + frame_width - inset_x,
                    };
                    let (font, family) = line_font(&runs);
                    let (line_height, ascent) = line_metrics(spacing, font.max(1.0), family);
                    let baseline = line_baseline(
                        flow,
                        cell_y,
                        line_height,
                        ascent,
                        (origin_y, origin_y + frame_height),
                    );
                    cell_y += line_height;
                    let mut segments = place_tabbed_line(
                        runs,
                        text_x,
                        anchor,
                        origin_x + inset_x,
                        &paragraph.style.tabs,
                        (first_indent < 0.0).then_some(origin_x + inset_x + left_indent),
                        self.default_tab,
                    );
                    if paragraph.style.right_to_left() {
                        embed_right_to_left(&mut segments);
                    }
                    self.push_line_segments(
                        segments,
                        baseline,
                        "docx-table-text",
                        &SourceMeta {
                            kind: "table-text".into(),
                            semantic_role: "cell".into(),
                            ..SourceMeta::default()
                        },
                        None,
                    );
                }
                cell_y += paragraph.style.space_after.unwrap_or(0.0);
            }
            self.turn_laid_out_text(
                first_node,
                flow,
                flow.cell_matrix(x, self.y, width, block_height),
            );
            x += width;
            column_index += span;
        }
        self.y += row_height;
    }

    fn estimated_note_height(&self) -> f64 {
        if self.pending_notes.is_empty() {
            return 0.0;
        }
        let paragraph_count = self
            .pending_notes
            .iter()
            .map(|reference| {
                let notes = match reference.kind {
                    'E' => self.endnotes,
                    'C' => self.comments,
                    _ => self.footnotes,
                };
                notes
                    .get(&reference.id)
                    .map_or(1, |paragraphs| paragraphs.len().max(1))
            })
            .sum::<usize>();
        8.0 + paragraph_count as f64 * 11.0
    }

    fn add_page_notes(&mut self) {
        if self.pending_notes.is_empty() {
            return;
        }
        let references = std::mem::take(&mut self.pending_notes);
        let available =
            (self.setup.width - self.setup.margin_left - self.setup.margin_right).max(12.0);
        let mut rendered = Vec::<(NoteReference, Vec<Vec<TextRun>>)>::new();
        let mut total_height = 8.0;
        for reference in references {
            let notes = match reference.kind {
                'E' => self.endnotes,
                'C' => self.comments,
                _ => self.footnotes,
            };
            let Some(paragraphs) = notes.get(&reference.id) else {
                self.warnings.push(format!(
                    "DOCX {} {} is referenced but missing",
                    match reference.kind {
                        'E' => "endnote",
                        'C' => "comment",
                        _ => "footnote",
                    },
                    reference.id
                ));
                continue;
            };
            let mut lines = Vec::new();
            for (paragraph_index, paragraph) in paragraphs.iter().enumerate() {
                let mut runs = materialize_page_fields(&paragraph.runs, self.page.number);
                for run in &mut runs {
                    run.font_size = run.font_size.min(9.0);
                }
                if paragraph_index == 0 {
                    let mut marker = runs.first().cloned().unwrap_or(TextRun {
                        font_family: "Calibri, Arial, sans-serif".into(),
                        font_size: 9.0,
                        fill: Paint::solid("#000000"),
                        ..TextRun::default()
                    });
                    marker.text = format!("{} ", reference.id);
                    marker.baseline_shift = 2.0;
                    runs.insert(0, marker);
                }
                let wrapped = wrap_runs(&runs, available);
                total_height += wrapped.len().max(1) as f64 * 10.5;
                lines.extend(wrapped);
            }
            rendered.push((reference, lines));
        }
        if rendered.is_empty() {
            return;
        }
        let mut y = (self.setup.height - self.setup.margin_bottom - total_height)
            .max(self.setup.margin_top);
        self.node_counter += 1;
        self.page.nodes.push(Node::Path {
            id: format!("docx-note-separator-{}", self.node_counter),
            d: format!(
                "M {} {} H {}",
                fmt(self.setup.margin_left),
                fmt(y),
                fmt(self.setup.margin_left + available.min(72.0))
            ),
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint: Paint::solid("#606060"),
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
        y += 8.0;
        for (reference, lines) in rendered {
            for runs in lines {
                let font_size = runs.iter().map(|run| run.font_size).fold(9.0, f64::max);
                y += font_size;
                self.node_counter += 1;
                self.page.nodes.push(Node::Text {
                    id: format!("docx-note-{}-{}", reference.id, self.node_counter),
                    x: self.setup.margin_left,
                    y,
                    runs,
                    anchor: TextAnchor::Start,
                    transform: IDENTITY,
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: None,
                    meta: SourceMeta {
                        kind: match reference.kind {
                            'E' => "endnote",
                            'C' => "comment",
                            _ => "footnote",
                        }
                        .into(),
                        semantic_role: "note".into(),
                        ..SourceMeta::default()
                    },
                });
                y += 10.5 - font_size;
            }
        }
    }

    fn bottom(&self) -> f64 {
        self.setup.height - self.setup.margin_bottom - self.estimated_note_height()
    }

    fn switch_section(
        &mut self,
        setup: &PageSetup,
        story_references: &StoryReferences,
    ) -> Result<()> {
        self.flush_page(false)?;
        let page_number = self.page.number;
        self.setup = setup.flow();
        self.physical = setup.clone();
        self.upright.clear();
        self.story_references.clone_from(story_references);
        self.section_first_page = page_number;
        self.page = Page::new(
            page_number,
            self.physical.width,
            self.physical.height,
            "docx",
        );
        self.page.description =
            "DOCX section page approximated with deterministic Rust layout".into();
        self.y = self.setup.margin_top;
        self.add_repeating_stories()
    }

    fn flush_page(&mut self, create_next: bool) -> Result<()> {
        if self.page.number > self.max_pages {
            return Err(Error::LimitExceeded(format!(
                "DOCX pagination exceeds {} pages",
                self.max_pages
            )));
        }
        if self.page.nodes.is_empty() && !create_next {
            return Ok(());
        }
        self.emit_page(create_next)
    }

    /// Word shows a document whose body is empty as one blank page. Dropping
    /// that page like any other empty trailing page left nothing to write, so
    /// a blank document failed with "input contains no renderable pages".
    fn finish_document(&mut self) -> Result<()> {
        if self.pages_emitted == 0 {
            return self.emit_page(false);
        }
        self.flush_page(false)
    }

    fn emit_page(&mut self, create_next: bool) -> Result<()> {
        self.add_page_notes();
        self.turn_page();
        self.settle_horizontal_in_vertical();
        self.page.warnings = self.warnings.clone();
        let next_number = self.page.number + 1;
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
        self.sink.consume(finished)?;
        self.pages_emitted += 1;
        self.y = self.setup.margin_top;
        if create_next {
            self.add_repeating_stories()?;
        }
        Ok(())
    }
}

fn materialize_note_fields(
    runs: &[TextRun],
    page_number: usize,
) -> (Vec<TextRun>, Vec<NoteReference>) {
    let mut output = Vec::new();
    let mut references = Vec::new();
    for source in materialize_page_fields(runs, page_number) {
        let mut remaining = source.text.as_str();
        while let Some(start) = remaining.find(NOTE_FIELD_START) {
            if start > 0 {
                let mut run = source.clone();
                run.text = remaining[..start].to_owned();
                output.push(run);
            }
            let marker_start = start + NOTE_FIELD_START.len_utf8();
            let Some(relative_end) = remaining[marker_start..].find(NOTE_FIELD_END) else {
                let mut run = source.clone();
                run.text = remaining[start..].to_owned();
                output.push(run);
                remaining = "";
                break;
            };
            let marker_end = marker_start + relative_end;
            let marker = &remaining[marker_start..marker_end];
            if let Some(kind) = marker.chars().next() {
                let id = marker[kind.len_utf8()..].to_owned();
                if matches!(kind, 'F' | 'E' | 'C') && !id.is_empty() {
                    references.push(NoteReference {
                        kind,
                        id: id.clone(),
                    });
                    let mut run = source.clone();
                    run.text = id;
                    run.font_size *= 0.75;
                    run.baseline_shift += source.font_size * 0.35;
                    output.push(run);
                }
            }
            remaining = &remaining[marker_end + NOTE_FIELD_END.len_utf8()..];
        }
        if !remaining.is_empty() {
            let mut run = source.clone();
            run.text = remaining.to_owned();
            output.push(run);
        }
    }
    (output, references)
}

/// One piece of a line between tab characters, placed on the line.
struct LineSegment {
    x: f64,
    anchor: TextAnchor,
    runs: Vec<TextRun>,
    /// A tab leader running from `start` to `end` before this piece.
    leader: Option<(f64, f64, TabLeader, Paint)>,
}

/// Opens each piece of a right-to-left line with RIGHT-TO-LEFT EMBEDDING and
/// closes it with POP DIRECTIONAL FORMATTING. SVG text runs left to right
/// unless told otherwise, so without them the full stop of an Arabic
/// sentence, and the brackets around a Latin word in it, land on the wrong
/// side. The marks keep `text-anchor` on the physical side, which the SVG
/// `direction` property would turn around in browsers but not in resvg.
fn embed_right_to_left(segments: &mut [LineSegment]) {
    for segment in segments {
        if let Some(first) = segment.runs.first_mut() {
            first.text.insert(0, '\u{202b}');
        }
        if let Some(last) = segment.runs.last_mut() {
            last.text.push('\u{202c}');
        }
    }
}

fn runs_width(runs: &[TextRun]) -> f64 {
    runs.iter()
        .flat_map(|run| {
            run.text
                .chars()
                .map(move |character| run.font_size * text_advance_factor(character))
        })
        .sum()
}

fn split_runs_at_tabs(runs: Vec<TextRun>) -> Vec<Vec<TextRun>> {
    let mut pieces = vec![Vec::new()];
    for run in runs {
        let mut parts = run.text.split('\t').peekable();
        while let Some(part) = parts.next() {
            if !part.is_empty() {
                let mut piece = run.clone();
                part.clone_into(&mut piece.text);
                pieces.last_mut().expect("piece always exists").push(piece);
            }
            if parts.peek().is_some() {
                pieces.push(Vec::new());
            }
        }
    }
    pieces
}

/// The first tab stop after `cursor`: a custom stop, the implicit stop a
/// hanging indent gives the first line, or the next default stop past the
/// last custom one. Positions are absolute; `origin` is where `w:pos` and
/// the default stops are measured from.
fn next_tab_stop(
    cursor: f64,
    origin: f64,
    stops: &[TabStop],
    hanging: Option<f64>,
    default_tab: f64,
) -> (f64, TabKind, TabLeader) {
    const EPSILON: f64 = 0.5;
    let custom = stops.iter().filter(|stop| stop.kind != TabKind::Clear);
    let mut best = custom
        .clone()
        .map(|stop| (origin + stop.position, stop.kind, stop.leader))
        .filter(|(position, _, _)| *position > cursor + EPSILON)
        .min_by(|left, right| left.0.total_cmp(&right.0));
    if let Some(hanging) = hanging
        && hanging > cursor + EPSILON
        && best
            .as_ref()
            .is_none_or(|(position, _, _)| hanging < *position)
    {
        best = Some((hanging, TabKind::Left, TabLeader::None));
    }
    if let Some(best) = best {
        return best;
    }
    let last_custom = custom
        .map(|stop| origin + stop.position)
        .fold(origin, f64::max);
    let step = default_tab.max(1.0);
    let steps = ((cursor.max(last_custom) - origin) / step + EPSILON / step).floor() + 1.0;
    (origin + steps * step, TabKind::Left, TabLeader::None)
}

/// Lays out one wrapped line, moving each piece after a tab character to
/// its tab stop. Only start-aligned lines have tab stops; elsewhere a tab
/// reads as a space.
fn place_tabbed_line(
    runs: Vec<TextRun>,
    x: f64,
    anchor: TextAnchor,
    origin: f64,
    stops: &[TabStop],
    hanging: Option<f64>,
    default_tab: f64,
) -> Vec<LineSegment> {
    if !runs.iter().any(|run| run.text.contains('\t')) {
        return vec![LineSegment {
            x,
            anchor,
            runs,
            leader: None,
        }];
    }
    if anchor != TextAnchor::Start {
        let runs = runs
            .into_iter()
            .map(|mut run| {
                run.text = run.text.replace('\t', " ");
                run
            })
            .collect();
        return vec![LineSegment {
            x,
            anchor,
            runs,
            leader: None,
        }];
    }
    let mut pieces = split_runs_at_tabs(runs).into_iter();
    let mut segments = Vec::new();
    let mut cursor = x;
    let mut last_fill = Paint::solid("#000000");
    if let Some(first) = pieces.next()
        && !first.is_empty()
    {
        cursor += runs_width(&first);
        last_fill = first.last().map_or(last_fill, |run| run.fill.clone());
        segments.push(LineSegment {
            x,
            anchor: TextAnchor::Start,
            runs: first,
            leader: None,
        });
    }
    for piece in pieces {
        let (stop, kind, leader) = next_tab_stop(cursor, origin, stops, hanging, default_tab);
        let width = runs_width(&piece);
        // Where the piece ends if the stop can be honoured; a right, centre or
        // decimal stop the text would overrun falls back to the cursor.
        let end = match kind {
            TabKind::Right => stop,
            TabKind::Center => stop + width / 2.0,
            TabKind::Decimal => {
                let text = piece
                    .iter()
                    .map(|run| run.text.as_str())
                    .collect::<String>();
                let fraction = text.find('.').map_or(0.0, |index| {
                    let size = piece.first().map_or(11.0, |run| run.font_size);
                    text[index..]
                        .chars()
                        .map(|character| size * text_advance_factor(character))
                        .sum()
                });
                stop + fraction
            }
            TabKind::Left | TabKind::Clear => stop + width,
        };
        // A stop that is honoured anchors the text there, so the renderer's
        // own glyph widths decide where it starts; the estimate only places
        // the leader and the cursor.
        let (end, x, anchor) = if end - width < cursor {
            (cursor + width, cursor, TextAnchor::Start)
        } else {
            match kind {
                TabKind::Right | TabKind::Decimal => (end, end, TextAnchor::End),
                TabKind::Center => (end, stop, TextAnchor::Middle),
                TabKind::Left | TabKind::Clear => (end, stop, TextAnchor::Start),
            }
        };
        let text_start = end - width;
        let leader = (leader != TabLeader::None && text_start - cursor > 2.0)
            .then(|| (cursor, text_start, leader, last_fill.clone()));
        if let Some(run) = piece.last() {
            last_fill = run.fill.clone();
        }
        if !piece.is_empty() || leader.is_some() {
            segments.push(LineSegment {
                x,
                anchor,
                runs: piece,
                leader,
            });
        }
        cursor = end;
    }
    segments
}

/// The edges a table cell draws: its own `tcBorders` first, then the
/// table's outer edge or inside line depending on where the cell sits.
fn cell_edges(
    table: &TableBorders,
    cell: &TableBorders,
    first_row: bool,
    last_row: bool,
    first_column: bool,
    last_column: bool,
) -> [Option<BorderLine>; 4] {
    let pick = |own: &Option<Option<BorderLine>>,
                outer: &Option<Option<BorderLine>>,
                inside: &Option<Option<BorderLine>>,
                at_edge: bool| {
        own.clone()
            .or_else(|| {
                if at_edge {
                    outer.clone()
                } else {
                    inside.clone()
                }
            })
            .flatten()
    };
    [
        pick(&cell.top, &table.top, &table.inside_horizontal, first_row),
        pick(
            &cell.right,
            &table.right,
            &table.inside_vertical,
            last_column,
        ),
        pick(
            &cell.bottom,
            &table.bottom,
            &table.inside_horizontal,
            last_row,
        ),
        pick(
            &cell.left,
            &table.left,
            &table.inside_vertical,
            first_column,
        ),
    ]
}

fn materialize_page_fields(runs: &[TextRun], page_number: usize) -> Vec<TextRun> {
    runs.iter()
        .cloned()
        .map(|mut run| {
            if run.text.contains(PAGE_FIELD_MARKER) {
                run.text = run
                    .text
                    .replace(PAGE_FIELD_MARKER, &page_number.to_string());
            }
            run
        })
        .collect()
}

fn floating_image_position(image: &InlineImage, setup: &PageSetup, paragraph_y: f64) -> (f64, f64) {
    let x = match image.horizontal_relative.as_str() {
        "page" => image.x,
        "margin" | "leftMargin" | "rightMargin" | "column" => setup.margin_left + image.x,
        _ => setup.margin_left + image.x,
    };
    let y = match image.vertical_relative.as_str() {
        "page" => image.y,
        "margin" | "topMargin" | "bottomMargin" => setup.margin_top + image.y,
        "paragraph" | "line" => paragraph_y + image.y,
        _ => paragraph_y + image.y,
    };
    (x, y)
}

fn floating_text_box_position(
    text_box: &FloatingTextBox,
    setup: &PageSetup,
    paragraph_y: f64,
) -> (f64, f64) {
    if !text_box.floating {
        return (setup.margin_left + text_box.x, paragraph_y + text_box.y);
    }
    let x = match text_box.horizontal_relative.as_str() {
        "page" => text_box.x,
        "margin" | "leftMargin" | "rightMargin" | "column" => setup.margin_left + text_box.x,
        _ => setup.margin_left + text_box.x,
    };
    let y = match text_box.vertical_relative.as_str() {
        "page" => text_box.y,
        "margin" | "topMargin" | "bottomMargin" => setup.margin_top + text_box.y,
        "paragraph" | "line" => paragraph_y + text_box.y,
        _ => paragraph_y + text_box.y,
    };
    (x, y)
}

fn split_runs_on_page_breaks(runs: &[TextRun]) -> Vec<Vec<TextRun>> {
    let mut segments = vec![Vec::<TextRun>::new()];
    for source in runs {
        let mut remaining = source.text.as_str();
        while let Some(index) = remaining.find(PAGE_BREAK_MARKER) {
            if index > 0 {
                let mut run = source.clone();
                run.text = remaining[..index].to_owned();
                segments
                    .last_mut()
                    .expect("segment always exists")
                    .push(run);
            }
            segments.push(Vec::new());
            remaining = &remaining[index + PAGE_BREAK_MARKER.len()..];
        }
        if !remaining.is_empty() {
            let mut run = source.clone();
            run.text = remaining.to_owned();
            segments
                .last_mut()
                .expect("segment always exists")
                .push(run);
        }
    }
    segments
}

fn wrap_runs(runs: &[TextRun], width: f64) -> Vec<Vec<TextRun>> {
    if runs.is_empty() {
        return vec![Vec::new()];
    }
    let cleaned_runs = runs
        .iter()
        .cloned()
        .map(|mut run| {
            if run.text.contains(PAGE_BREAK_MARKER) {
                run.text = run.text.replace(PAGE_BREAK_MARKER, " ");
            }
            run
        })
        .collect::<Vec<_>>();
    let runs = cleaned_runs.as_slice();
    let mut lines = vec![Vec::<TextRun>::new()];
    let mut line_width = 0.0;
    let mut pending_space = Vec::<DocxStyledCharacter>::new();
    let mut pending_space_width = 0.0;
    let mut word = Vec::<DocxStyledCharacter>::new();
    let mut word_width = 0.0;
    // Tabs that open a paragraph or follow a line break move the text to a
    // tab stop, so they are kept rather than trimmed like leading spaces.
    let mut line_opening = true;
    for run in runs {
        // Every character carries its run's style. Cloned with its text, a
        // run of n characters cost n copies of n bytes: a 100,000-character
        // word took gigabytes.
        let style = TextRun {
            text: String::new(),
            ..run.clone()
        };
        for character in run.text.chars() {
            if character == '\t' && line_opening && word.is_empty() && pending_space.is_empty() {
                let mut run = run.clone();
                run.text = String::new();
                append_docx_character(
                    &mut lines,
                    DocxStyledCharacter {
                        character,
                        run,
                        width: 0.0,
                    },
                );
                continue;
            }
            line_opening = false;
            if character == '\n' {
                place_docx_word(
                    &mut lines,
                    &mut line_width,
                    &mut pending_space,
                    &mut pending_space_width,
                    &mut word,
                    &mut word_width,
                    width,
                );
                pending_space.clear();
                pending_space_width = 0.0;
                lines.push(Vec::new());
                line_width = 0.0;
                line_opening = true;
                continue;
            }
            let styled = DocxStyledCharacter {
                character,
                run: style.clone(),
                width: run.font_size * text_advance_factor(character),
            };
            if character.is_whitespace() {
                place_docx_word(
                    &mut lines,
                    &mut line_width,
                    &mut pending_space,
                    &mut pending_space_width,
                    &mut word,
                    &mut word_width,
                    width,
                );
                pending_space_width += styled.width;
                pending_space.push(styled);
            } else {
                word_width += styled.width;
                word.push(styled);
            }
        }
    }
    place_docx_word(
        &mut lines,
        &mut line_width,
        &mut pending_space,
        &mut pending_space_width,
        &mut word,
        &mut word_width,
        width,
    );
    lines
}

struct DocxStyledCharacter {
    character: char,
    run: TextRun,
    width: f64,
}

#[allow(clippy::too_many_arguments)]
fn place_docx_word(
    lines: &mut Vec<Vec<TextRun>>,
    line_width: &mut f64,
    pending_space: &mut Vec<DocxStyledCharacter>,
    pending_space_width: &mut f64,
    word: &mut Vec<DocxStyledCharacter>,
    word_width: &mut f64,
    width: f64,
) {
    if word.is_empty() {
        return;
    }
    if *word_width <= width {
        if *line_width > 0.0 && *line_width + *pending_space_width + *word_width > width {
            lines.push(Vec::new());
            *line_width = 0.0;
        }
        if *line_width > 0.0 {
            for character in pending_space.drain(..) {
                append_docx_character(lines, character);
            }
            *line_width += *pending_space_width;
        }
        for character in word.drain(..) {
            append_docx_character(lines, character);
        }
        *line_width += *word_width;
    } else {
        if *line_width > 0.0 {
            lines.push(Vec::new());
            *line_width = 0.0;
        }
        pending_space.clear();
        for character in word.drain(..) {
            if *line_width > 0.0 && *line_width + character.width > width {
                lines.push(Vec::new());
                *line_width = 0.0;
            }
            *line_width += character.width;
            append_docx_character(lines, character);
        }
    }
    pending_space.clear();
    *pending_space_width = 0.0;
    *word_width = 0.0;
}

fn append_docx_character(lines: &mut [Vec<TextRun>], character: DocxStyledCharacter) {
    let line = lines.last_mut().expect("line always exists");
    if let Some(last) = line.last_mut()
        && same_run_style(last, &character.run)
    {
        last.text.push(character.character);
    } else {
        let mut run = character.run;
        run.text = character.character.to_string();
        line.push(run);
    }
}

fn same_run_style(left: &TextRun, right: &TextRun) -> bool {
    left.font_family == right.font_family
        && (left.font_size - right.font_size).abs() < 1e-9
        && left.bold == right.bold
        && left.italic == right.italic
        && left.underline == right.underline
        && left.line_through == right.line_through
        && left.fill == right.fill
        && (left.baseline_shift - right.baseline_shift).abs() < 1e-9
}

/// `<w:trHeight>`: `atLeast`, the default, makes the height a minimum;
/// `auto` leaves the row to its text.
fn row_height_rule(start: &quick_xml::events::BytesStart<'_>) -> Option<(f64, bool)> {
    let height = parse_i64(attribute(start, b"val"), 0).clamp(0, 31_680) as f64 / TWIPS_PER_POINT;
    match attribute(start, b"hRule").as_deref() {
        Some("auto") => None,
        _ if height <= 0.0 => None,
        Some("exact") => Some((height, true)),
        _ => Some((height, false)),
    }
}

fn table_row_height(row: &TableRow, widths: &[f64], room: CellRoom) -> f64 {
    let content = placed_cells(row, widths)
        .iter()
        .zip(&row.cells)
        .map(|(&(_, _, width), cell)| cell_content_height(cell, width, room))
        .fold(CELL_BORDER + 1.0, f64::max);
    apply_row_height_rule(row, content)
}

/// The grid column, the number of columns and the width of each cell of a
/// row, in order. Cells past the last grid column are left out.
fn placed_cells(row: &TableRow, widths: &[f64]) -> Vec<(usize, usize, f64)> {
    let mut placed = Vec::with_capacity(row.cells.len());
    let mut column_index = 0usize;
    for cell in &row.cells {
        if column_index >= widths.len() {
            break;
        }
        let span = cell.grid_span.max(1).min(widths.len() - column_index);
        let width = widths[column_index..column_index + span].iter().sum();
        placed.push((column_index, span, width));
        column_index += span;
    }
    placed
}

fn apply_row_height_rule(row: &TableRow, content: f64) -> f64 {
    match row.height {
        Some((height, true)) => height,
        Some((height, false)) => content.max(height),
        None => content,
    }
}

/// Where the baseline of a line whose top is `top` sits in a frame from
/// `near` to `far` across its lines: below its top, or for lines that follow
/// one another the other way, in the band mirrored across the frame.
fn line_baseline(
    flow: TextFlow,
    top: f64,
    line_height: f64,
    ascent: f64,
    (near, far): (f64, f64),
) -> f64 {
    if flow.lines_reversed() {
        near + far - top - line_height + ascent
    } else {
        top + ascent
    }
}

/// What a table's cells are laid out against.
#[derive(Clone, Copy, Debug)]
struct CellRoom {
    /// The table is in a vertical section, whose turn its cells follow.
    vertical_section: bool,
    /// The longest a column of vertical cell text grows before it wraps:
    /// the height of the page's text area.
    longest_column: f64,
}

impl TableCell {
    /// Which way the cell's lines run within its table. A table in a
    /// vertical section is turned with the page, and its cells with it.
    fn flow(&self, room: CellRoom) -> TextFlow {
        if room.vertical_section {
            TextFlow::Horizontal
        } else {
            self.direction.unwrap_or_default()
        }
    }
}

/// How tall a cell's text is, with its paragraph spacing and borders. A
/// vertical cell is as tall as its longest paragraph set in one column, as
/// Word grows the row for it, up to the height of the page.
fn cell_content_height(cell: &TableCell, width: f64, room: CellRoom) -> f64 {
    if !cell.flow(room).turned() {
        return cell_stack_height(cell, (width - 2.0 * CELL_MARGIN).max(6.0)) + CELL_BORDER;
    }
    let longest = cell
        .paragraphs
        .iter()
        .map(|paragraph| {
            let indent = paragraph.style.left_indent.unwrap_or(0.0).max(0.0);
            let line = wrap_runs(&paragraph.runs, f64::INFINITY)
                .iter()
                .map(|runs| runs_width(runs))
                .fold(0.0, f64::max);
            indent + line
        })
        .fold(0.0, f64::max);
    // A hundredth of a point over, so the column measured here is not
    // wrapped again by rounding when it is laid out.
    longest.min(room.longest_column) + CELL_BORDER + 0.01
}

/// How far a cell's lines and paragraph spacing reach across its lines,
/// each line `line_length` long.
fn cell_stack_height(cell: &TableCell, line_length: f64) -> f64 {
    cell.paragraphs
        .iter()
        .map(|paragraph| {
            let spacing = paragraph
                .style
                .line_spacing
                .unwrap_or(LineSpacing::Multiple(1.0));
            // Body cells wrap inside the paragraph's left indent.
            let indent = paragraph.style.left_indent.unwrap_or(0.0).max(0.0);
            let lines = wrap_runs(&paragraph.runs, (line_length - indent).max(6.0))
                .into_iter()
                .filter(|runs| !runs.is_empty())
                .map(|runs| {
                    let (font, family) = line_font(&runs);
                    line_metrics(spacing, font.max(1.0), family).0
                })
                .sum::<f64>();
            paragraph.style.space_before.unwrap_or(0.0)
                + lines
                + paragraph.style.space_after.unwrap_or(0.0)
        })
        .sum::<f64>()
}

/// How many rows each cell covers: 1 for a plain cell, more for the top of
/// a `w:vMerge` block, and 0 for a cell merged into the one above it.
fn vertical_spans(table: &Table, widths: &[f64]) -> Vec<Vec<usize>> {
    let placed: Vec<_> = table
        .rows
        .iter()
        .map(|row| placed_cells(row, widths))
        .collect();
    let continues = |row_index: usize, column: usize| {
        table.rows.get(row_index).is_some_and(|row| {
            placed[row_index]
                .iter()
                .zip(&row.cells)
                .any(|(&(start, _, _), cell)| {
                    start == column && cell.vertical_merge == Some(VerticalMerge::Continue)
                })
        })
    };
    table
        .rows
        .iter()
        .enumerate()
        .map(|(row_index, row)| {
            placed[row_index]
                .iter()
                .zip(&row.cells)
                .map(|(&(column, _, _), cell)| match cell.vertical_merge {
                    // A continuing cell with nothing above it to join stays
                    // a cell of its own.
                    Some(VerticalMerge::Continue)
                        if row_index > 0
                            && placed[row_index - 1]
                                .iter()
                                .any(|&(start, _, _)| start == column) =>
                    {
                        0
                    }
                    _ => {
                        let mut span = 1;
                        while continues(row_index + span, column) {
                            span += 1;
                        }
                        span
                    }
                })
                .collect()
        })
        .collect()
}

/// The height of each row of a table: its tallest cell, at least its
/// `w:trHeight`, and tall enough together for each merged block's text.
fn table_row_heights(
    table: &Table,
    widths: &[f64],
    spans: &[Vec<usize>],
    room: CellRoom,
) -> Vec<f64> {
    let placed: Vec<_> = table
        .rows
        .iter()
        .map(|row| placed_cells(row, widths))
        .collect();
    let mut heights: Vec<f64> = table
        .rows
        .iter()
        .enumerate()
        .map(|(row_index, row)| {
            let content = placed[row_index]
                .iter()
                .zip(&row.cells)
                .zip(&spans[row_index])
                .filter(|(_, span)| **span == 1)
                .map(|((&(_, _, width), cell), _)| cell_content_height(cell, width, room))
                .fold(CELL_BORDER + 1.0, f64::max);
            apply_row_height_rule(row, content)
        })
        .collect();
    for (row_index, row) in table.rows.iter().enumerate() {
        for ((&(_, _, width), cell), &span) in placed[row_index]
            .iter()
            .zip(&row.cells)
            .zip(&spans[row_index])
        {
            if span < 2 {
                continue;
            }
            let last = row_index + span - 1;
            let have: f64 = heights[row_index..=last].iter().sum();
            let need = cell_content_height(cell, width, room);
            // Word grows the block's last row to fit its text, unless that
            // row's height is exact.
            if need > have && !matches!(table.rows[last].height, Some((_, true))) {
                heights[last] += need - have;
            }
        }
    }
    heights
}

fn mime_type(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        _ => "image/png",
    }
}

fn fmt(value: f64) -> String {
    format!("{value:.4}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn deduplicate(values: Vec<String>) -> Vec<String> {
    let mut result = Vec::new();
    for value in values {
        if !result.contains(&value) {
            result.push(value);
        }
    }
    result
}
