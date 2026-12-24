mod layout;
mod styles;

use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;

use base64::Engine;
use quick_xml::Reader;
use quick_xml::events::Event;

pub(crate) use styles::format_list_number;

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};
use crate::ir::{IDENTITY, Matrix, Paint, Stroke, TextAnchor, TextRun};
use crate::ooxml::symbol_font::symbol_font_text;
use crate::ooxml::vertical_text::{HORIZONTAL_IN_VERTICAL_END, HORIZONTAL_IN_VERTICAL_START};
use crate::ooxml::{
    Relationships, ZipPackage, attribute, color_from_hex, decode_xml_reference, local_name,
    parse_f64, parse_i64, qualified_attribute, sniff_image_mime,
};
use layout::render_document;
use styles::{Numbering, ParagraphStyle, Styles, apply_style_property, shading_fill};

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
    /// `w:linePitch` of a `<w:docGrid>` that has lines, in points: the lines
    /// of the body stand on that grid, as Japanese documents have it.
    line_grid: Option<f64>,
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
            line_grid: None,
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
            line_grid: self.line_grid,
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

/// Sets a line of [`line_metrics`] on the section's line grid: it takes as
/// many grid lines as it needs, times its spacing, with the text in the
/// middle. An exact height stays as it is.
fn grid_metrics(spacing: LineSpacing, size: f64, family: &str, grid: Option<f64>) -> (f64, f64) {
    let (height, ascent) = line_metrics(spacing, size, family);
    let (Some(pitch), LineSpacing::Multiple(_) | LineSpacing::AtLeast(_)) = (grid, spacing) else {
        return (height, ascent);
    };
    let multiple = match spacing {
        LineSpacing::Multiple(multiple) => multiple,
        _ => 1.0,
    };
    let single = height / multiple;
    let lines = ((single - 0.01) / pitch).ceil().max(1.0) * pitch;
    (lines * multiple, ascent + (lines - single) / 2.0)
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
struct Paragraph {
    runs: Vec<TextRun>,
    style: ParagraphStyle,
    page_break_before: bool,
    images: Vec<InlineImage>,
    numbering_id: String,
    numbering_level: usize,
    text_boxes: Vec<FloatingTextBox>,
    /// Whether the paragraph above, and the one below, share this one's
    /// shading and borders, which then run on without a gap.
    joined: (bool, bool),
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
    // The preset of the shape being read, to name one that is left out.
    let mut shape_preset = None::<String>;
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
                        shape_preset = None;
                    }
                    "prstGeom" if stack.iter().any(|item| item == "wsp") => {
                        shape_preset = attribute(&start, b"prst");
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
                // A blank line may be written `<w:p/>`.
                if name == "p"
                    && paragraph.is_none()
                    && stack.last().is_some_and(|parent| {
                        matches!(
                            parent.as_str(),
                            "body" | "tc" | "txbxContent" | "sdtContent" | "hdr" | "ftr"
                        )
                    })
                {
                    let mut blank = Paragraph {
                        style: styles.resolve(""),
                        ..Paragraph::default()
                    };
                    blank.style.settle_indents();
                    if !paragraph_context_stack.is_empty() {
                        if let Some(text_box) = text_box.as_mut() {
                            text_box.paragraphs.push(blank);
                        }
                    } else if let Some(cell) = cell.as_mut() {
                        cell.paragraphs.push(blank);
                    } else {
                        blocks.push(Block::Paragraph(Box::new(blank)));
                    }
                    buffer.clear();
                    continue;
                }
                match name.as_str() {
                    "prstGeom" if stack.iter().any(|item| item == "wsp") => {
                        shape_preset = attribute(&start, b"prst");
                    }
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
                    // A shape's text box is taken where its text ends, so
                    // one still here held no text.
                    b"wsp" if text_box.is_some() && !text_box_has_content => {
                        warnings.push(format!(
                            "a shape without text ({}) is not drawn",
                            shape_preset.as_deref().unwrap_or("custom outline")
                        ));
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
                            resolved.settle_indents();
                            // Word puts a list's indents between the style's
                            // and the paragraph's own, unless the list came
                            // from the style.
                            let mut own = direct_paragraph_style.clone();
                            own.font_size = resolved.font_size;
                            own.settle_indents();
                            if finished.numbering_id.is_empty()
                                && let Some(number_id) = resolved.numbering_id.clone()
                            {
                                finished.numbering_level = resolved
                                    .numbering_level
                                    .or_else(|| numbering.style_level(&number_id, &style_id))
                                    .unwrap_or(0);
                                finished.numbering_id = number_id;
                                own.left_indent = resolved.left_indent;
                                own.first_line_indent = resolved.first_line_indent;
                            }
                            if let Some(level) =
                                numbering.level(&finished.numbering_id, finished.numbering_level)
                            {
                                if own.left_indent.is_none() && level.left_indent.is_some() {
                                    resolved.left_indent = level.left_indent;
                                }
                                if own.first_line_indent.is_none()
                                    && level.first_line_indent.is_some()
                                {
                                    resolved.first_line_indent = level.first_line_indent;
                                }
                            }
                            finished.page_break_before =
                                resolved.page_break_before.unwrap_or(false);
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
    join_paragraphs(&mut blocks);
    Ok(DocumentModel {
        page: initial_page,
        blocks,
        section_ranges,
        stories: HashMap::new(),
        warnings,
    })
}

/// Marks the paragraphs next to one another that share their shading,
/// borders and indents: Word draws them as one block.
fn join_paragraphs(blocks: &mut [Block]) {
    let paragraph = |block: &Block| match block {
        Block::Paragraph(paragraph) if paragraph.style.decorated() => Some(paragraph.style.clone()),
        _ => None,
    };
    for index in 1..blocks.len() {
        let (Some(above), Some(below)) = (paragraph(&blocks[index - 1]), paragraph(&blocks[index]))
        else {
            continue;
        };
        if above.same_decoration(&below) {
            for (at, side) in [(index - 1, 1), (index, 0)] {
                if let Block::Paragraph(paragraph) = &mut blocks[at] {
                    if side == 0 {
                        paragraph.joined.0 = true;
                    } else {
                        paragraph.joined.1 = true;
                    }
                }
            }
        }
    }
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
        "docGrid" => {
            page.line_grid = matches!(
                attribute(start, b"type").as_deref(),
                Some("lines" | "linesAndChars" | "snapToChars")
            )
            .then(|| parse_f64(attribute(start, b"linePitch"), 0.0) / TWIPS_PER_POINT)
            .filter(|pitch| pitch.is_finite() && (1.0..=200.0).contains(pitch));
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
        "rFonts" => {
            if let Some(run) = run.as_mut() {
                apply_docx_run_fonts(run, start);
            }
        }
        "sz" if stack.iter().any(|item| item == "rPr") => {
            let size = parse_i64(attribute(start, b"val"), 22) as f64 / 2.0;
            if let Some(run) = run.as_mut() {
                run.font_size = size;
            } else if in_paragraph_mark(stack) {
                paragraph_style.mark_size = Some(size);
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
        _ if stack.last().is_some_and(|item| item == "pBdr") => {
            apply_style_property(start, name, stack, paragraph_style);
        }
        "ind" | "framePr" | "bidi" | "snapToGrid" | "keepNext" | "pageBreakBefore" => {
            apply_style_property(start, name, stack, paragraph_style)
        }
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
        "shd" if stack.last().is_some_and(|item| item == "tcPr") => {
            if let (Some(cell), Some(fill)) = (cell.as_mut(), shading_fill(start)) {
                cell.fill = Some(fill);
            }
        }
        "shd" if stack.last().is_some_and(|item| item == "pPr") => {
            apply_style_property(start, name, stack, paragraph_style);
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
    crate::svg::number(value, 4)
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
