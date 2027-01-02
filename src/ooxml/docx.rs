mod background;
mod chunk;
mod columns;
mod drawing;
mod equation;
mod fonts;
mod layout;
mod math;
mod model;
mod outlines;
mod parse;
mod references;
mod run;
mod styles;
mod table;
mod text;
mod text_effects;
mod underline;
mod vml;

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};
use crate::ooxml::element::Element;
use crate::ooxml::font_metrics::{is_gone, is_held, is_known, plain_name};
use crate::ooxml::pptx::Theme;
use crate::ooxml::xlsx_drawing::picture_from_bytes;
use crate::ooxml::{ZipPackage, attribute, local_name, parse_f64};
use layout::{Notes, render_document};
use model::{Block, BorderLine, LineSpacing, TableBorders, TextFlow, border_line};
use parse::Parser;
pub(crate) use styles::format_list_number;
use styles::{Numbering, Styles};

const TWIPS_PER_POINT: f64 = 20.0;
const EMU_PER_POINT: f64 = 12_700.0;
const DEFAULT_PAGE_WIDTH: f64 = 612.0;
const DEFAULT_PAGE_HEIGHT: f64 = 792.0;
/// Word stops at 22 inches a side; this leaves room for any real page while
/// keeping a hostile `pgSz` from making a page no renderer will allocate.
const MAX_PAGE_POINTS: f64 = 14_400.0;
/// Characters of a paragraph's text that stand for something else. XML has no
/// such control characters, and the parser takes them out of the text.
const PAGE_FIELD_MARKER: char = '\u{4}';
/// A field that counts pages: `P`, `N` or `S` for `PAGE`, `NUMPAGES` or
/// `SECTIONPAGES`, and the format its `\*` switch asks for.
const COUNT_FIELD_START: char = '\u{19}';
const COUNT_FIELD_END: char = '\u{1a}';
/// A `STYLEREF` field: its style, and the text that Word left in the file.
const STYLE_FIELD_START: char = '\u{12}';
const STYLE_FIELD_PART: char = '\u{13}';
const STYLE_FIELD_END: char = '\u{14}';
const NOTE_FIELD_START: char = '\u{7}';
const NOTE_FIELD_END: char = '\u{8}';
/// `<w:footnoteRef/>`: the number of the note it stands in.
const NOTE_NUMBER: char = '\u{e}';
/// `<w:ptab>`: a tab to the middle or the right end of the line.
const CENTER_TAB: char = '\u{f}';
const RIGHT_TAB: char = '\u{10}';
/// Word's default tab stop interval, half an inch, when settings.xml has none.
const DEFAULT_TAB_STOP: f64 = 36.0;
const MAX_TAB_STOPS: usize = 64;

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

/// What the parts of a document share while they are read.
struct Document<'a, R: Read + Seek> {
    package: &'a mut ZipPackage<R>,
    styles: &'a Styles,
    numbering: &'a Numbering,
    theme: &'a Theme,
    settings: &'a Settings,
    max_events: usize,
    drawings: usize,
    /// Some field shows how many pages there are.
    counts_pages: bool,
}

impl<R: Read + Seek> Document<'_, R> {
    /// Reads one part with `read`, which gets a parser and the part's XML.
    fn part<T>(
        &mut self,
        part: &str,
        xml: &[u8],
        read: impl FnOnce(&mut Parser<'_, R>, &[u8]) -> Result<T>,
    ) -> Result<(T, Vec<String>)> {
        let relationships = self.package.relationships(part, self.max_events)?;
        let mut parser = Parser {
            styles: self.styles,
            numbering: self.numbering,
            theme: self.theme,
            settings: self.settings,
            relationships: &relationships,
            part,
            package: &mut *self.package,
            max_events: self.max_events,
            events: 0,
            shape_types: Default::default(),
            text_box_depth: 0,
            drawing_counter: &mut self.drawings,
            counts_pages: &mut self.counts_pages,
            referenced_styles: None,
            character_space: 0.0,
            warnings: Vec::new(),
        };
        let result = read(&mut parser, xml)?;
        Ok((result, parser.warnings))
    }

    fn notes(
        &mut self,
        part: &str,
        element: &str,
        warnings: &mut Vec<String>,
    ) -> Result<HashMap<String, Vec<Block>>> {
        let Some(xml) = self.package.read_optional(part)? else {
            return Ok(HashMap::new());
        };
        let (notes, found) = self.part(part, &xml, |parser, xml| parser.notes(xml, element))?;
        warnings.extend(
            found
                .into_iter()
                .map(|warning| format!("{element}: {warning}")),
        );
        Ok(notes)
    }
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
    let max_events = options.max_xml_events;
    let brought = chunk::take_in(
        &mut package,
        &chunk::Limits {
            entry_bytes: options.max_zip_entry_bytes,
            events: max_events,
        },
    )?;
    // Held until the last page is written.
    let (_held, faces) =
        fonts::held_fonts(&mut package, max_events, options.outline_embedded_pdf_text)?;
    let mut outliner;
    let sink: &mut dyn PageConsumer = if faces.is_empty() {
        sink
    } else {
        outliner = outlines::Outliner { faces, sink };
        &mut outliner
    };
    let styles = package
        .read_optional("word/styles.xml")?
        .map(|xml| Styles::parse(&xml, max_events))
        .transpose()?
        .unwrap_or_default();
    let mut numbering = package
        .read_optional("word/numbering.xml")?
        .map(|xml| Numbering::parse(&xml, max_events))
        .transpose()?
        .unwrap_or_default();
    if !numbering.pictures.is_empty() {
        let part = "word/numbering.xml";
        let relationships = package.relationships(part, max_events)?;
        for picture in numbering.pictures.values_mut() {
            // Without its picture the level still has a character.
            if let Some(target) = relationships.target(&picture.relationship, part)
                && let Some(bytes) = package.read_optional(&target)?
                && let Ok(loaded) = picture_from_bytes(&target, bytes)
            {
                picture.href = loaded.href;
            }
        }
    }
    let settings = package
        .read_optional("word/settings.xml")?
        .map(|xml| Settings::parse(&xml, max_events))
        .transpose()?
        .unwrap_or_default();
    let settings = Settings {
        properties: package
            .read_optional("docProps/custom.xml")?
            .map(|xml| text_properties(&xml, max_events))
            .unwrap_or_default(),
        ..settings
    };
    let mut styles = styles;
    styles.use_blank_document();
    let relationships = package.relationships(document_part, max_events)?;
    let theme = theme(&mut package, &settings, max_events)?;
    let document_xml = package.read(document_part)?;
    let mut reading = Document {
        package: &mut package,
        styles: &styles,
        numbering: &numbering,
        theme: &theme,
        settings: &settings,
        max_events,
        drawings: 0,
        counts_pages: false,
    };
    let (mut document, _) = reading.part(document_part, &document_xml, |parser, xml| {
        parser.document(xml)
    })?;
    document.warnings.extend(brought);
    let notes = Notes {
        footnotes: reading.notes("word/footnotes.xml", "footnote", &mut document.warnings)?,
        endnotes: reading.notes("word/endnotes.xml", "endnote", &mut document.warnings)?,
        comments: reading.notes("word/comments.xml", "comment", &mut document.warnings)?,
    };
    if !settings.even_and_odd_headers {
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
        let Some(story_xml) = reading.package.read_optional(&story_part)? else {
            document
                .warnings
                .push(format!("{story_kind} part {story_part} is missing"));
            continue;
        };
        let ((blocks, styles), warnings) =
            reading.part(&story_part, &story_xml, |parser, xml| {
                parser.page_story(xml)
            })?;
        document.referenced_styles.extend(styles);
        document.warnings.extend(
            warnings
                .into_iter()
                .map(|warning| format!("{story_kind}: {warning}")),
        );
        document.stories.insert(story_id, blocks);
    }
    document.line_number = run::Run::line_number(&styles);
    document.counts_pages = reading.counts_pages;
    if settings.shows_background {
        document.background = background::Background::read(
            &document_xml,
            reading.package,
            &relationships,
            document_part,
            &theme,
            max_events,
        )?;
    }
    let settings = Settings {
        character_size: run::Run::normal(&styles).font_size,
        ..settings
    };
    render_document(
        &document,
        &numbering,
        &notes,
        &settings,
        sink,
        options.max_pages,
    )
}

/// The document's theme, whose fonts and colours its styles name.
fn theme<R: Read + Seek>(
    package: &mut ZipPackage<R>,
    settings: &Settings,
    max_events: usize,
) -> Result<Theme> {
    let mut theme = package
        .read_optional("word/theme/theme1.xml")?
        .map(|xml| Theme::parse(&xml, max_events))
        .transpose()?
        .unwrap_or_default();
    theme.use_complex_fonts();
    if let Some(xml) = package.read_optional("word/fontTable.xml")? {
        let fonts = other_font_names(&xml, max_events)?;
        theme.other_names = fonts.other_names;
        theme.device_fonts = fonts.device_fonts;
        theme.missing_complex = fonts.missing_complex;
    }
    if let Some(script) = settings.east_asian_script {
        theme.use_east_asian_fonts(script);
    }
    Ok(theme)
}

/// The name of `<w:altName>` that `fontTable.xml` gives a font, where the
/// measures of the font of that name are known.
fn other_font_names(xml: &[u8], max_events: usize) -> Result<FontTable> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut table = FontTable::default();
    let mut font = String::new();
    // The Chinese fonts that are not known, and whether they have serifs.
    let mut chinese: HashMap<String, bool> = HashMap::new();
    for _ in 0..max_events {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start) => match local_name(start.name().as_ref()) {
                b"font" => {
                    font = attribute(&start, b"name").unwrap_or_default();
                    table.device_fonts.insert(font.clone());
                }
                b"panose1" => {
                    let kind = attribute(&start, b"val").unwrap_or_default();
                    if kind.contains(|digit| digit != '0') {
                        table.device_fonts.remove(&font);
                    }
                }
                // Word takes the document's own font before one of another name.
                b"altName" if !is_held(&font) => {
                    let others = attribute(&start, b"val").unwrap_or_default();
                    if let Some(other) =
                        others.split(',').map(str::trim).find(|name| is_known(name))
                    {
                        table.other_names.insert(font.clone(), other.to_owned());
                    }
                }
                b"notTrueType" => {
                    table.device_fonts.insert(font.clone());
                }
                b"charset" if attribute(&start, b"val").as_deref() == Some("02") => {
                    table.device_fonts.insert(font.clone());
                }
                // Arabic and Hebrew.
                b"charset"
                    if matches!(attribute(&start, b"val").as_deref(), Some("B1" | "B2"))
                        && !is_known(&font)
                        && !table.other_names.contains_key(&font) =>
                {
                    (table.other_names).insert(font.clone(), "Arial".to_owned());
                    table.missing_complex.insert(font.clone());
                }
                b"charset" if attribute(&start, b"val").as_deref() == Some("86") => {
                    if !is_known(&font) || is_gone(&plain_name(&font)) {
                        chinese.entry(font.clone()).or_default();
                    }
                }
                b"family" if attribute(&start, b"val").as_deref() == Some("roman") => {
                    if let Some(has_serifs) = chinese.get_mut(&font) {
                        *has_serifs = true;
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    // What Word shows instead where it knows no more of a font.
    for (font, has_serifs) in chinese {
        let other = if has_serifs {
            "SimSun"
        } else {
            "Microsoft YaHei"
        };
        table.other_names.entry(font).or_insert(other.to_owned());
    }
    Ok(table)
}

/// What `fontTable.xml` says of the fonts.
#[derive(Default)]
struct FontTable {
    /// The known fonts that stand for others.
    other_names: HashMap<String, String>,
    /// Those of a printer, those with signs, and those that it tells nothing
    /// of the look of.
    device_fonts: HashSet<String>,
    /// Those for Arabic and Hebrew that the computer lacks.
    missing_complex: HashSet<String>,
}

/// The properties that someone gave the document, by their names in lower
/// case: those that are text, which Word shows as it is.
fn text_properties(xml: &[u8], max_events: usize) -> HashMap<String, String> {
    let Ok(root) = Element::parse(xml, max_events) else {
        return HashMap::new();
    };
    root.child("Properties")
        .into_iter()
        .flat_map(|properties| &properties.children)
        .filter_map(|property| {
            let value = property
                .children
                .iter()
                .find(|value| matches!(value.name.as_str(), "lpwstr" | "lpstr" | "bstr"))?;
            Some((
                property.attribute("name")?.to_lowercase(),
                value.text.clone(),
            ))
        })
        .collect()
}

/// What `settings.xml` says about the layout.
struct Settings {
    /// `<w:displayBackgroundShape>`: the page's background shows.
    shows_background: bool,
    /// `<w:defaultTabStop>`, in points.
    default_tab: f64,
    even_and_odd_headers: bool,
    /// `<w:mirrorMargins>`: even pages have their margins the other way round.
    mirror_margins: bool,
    /// The script of `<w:themeFontLang w:eastAsia="ja-JP">`.
    east_asian_script: Option<&'static str>,
    /// The version of Word whose layout the file asks for: 15 for Word 2013
    /// and later.
    compatibility_mode: u32,
    /// `<w:adjustLineHeightInTable>`: the lines in table cells stand on the
    /// line grid of the page too.
    grid_in_tables: bool,
    /// `<w:characterSpacingControl>`: punctuation next to punctuation is set
    /// closer.
    compressed_punctuation: bool,
    /// `<w:noPunctuationKerning>`: kerning is for Latin letters only.
    spares_punctuation: bool,
    /// `<w:balanceSingleByteDoubleByteWidth>`: the character grid adds to a
    /// narrow character half of what it adds to one that fills an em.
    balances_widths: bool,
    /// `<w:strictFirstAndLastChars>`: small kana and the long vowel mark start
    /// no line.
    strict_line_ends: bool,
    /// `<w:splitPgBreakAndParaMark>`: the mark of a paragraph that ends in a
    /// page break makes a line on the next page.
    break_before_mark: bool,
    /// `<w:doNotExpandShiftReturn>`: a justified line that ends in a line
    /// break is not spread.
    loose_line_breaks: bool,
    /// `<w:ulTrailSpace>`: the line under a text goes on under the spaces that
    /// its line ends in.
    underlines_last_spaces: bool,
    /// The default tab stops before a hanging indent hold for the tab after a
    /// number too (`w:doNotUseIndentAsNumberingTabStop`).
    numbers_pass_indent: bool,
    /// `<w:doNotUseHTMLParagraphAutoSpacing>`: the space after a paragraph and
    /// the space before the next add up, where the larger one is enough.
    spacing_adds_up: bool,
    /// The size of the text that names no style, which makes the cells of the
    /// character grid.
    character_size: f64,
    /// What `DOCPROPERTY` fields show: the properties of the document that
    /// are text.
    properties: HashMap<String, String>,
    /// The numbers of footnotes and endnotes.
    /// Whether the rules over the footnotes and the endnotes are those of the
    /// file, which the settings name then.
    own_separators: (bool, bool),
    note_numbers: [model::NoteNumbers; 2],
    /// `<m:mathPr>`: where the limits of large operators go.
    math_limits: math::Limits,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shows_background: false,
            default_tab: DEFAULT_TAB_STOP,
            even_and_odd_headers: false,
            mirror_margins: false,
            east_asian_script: None,
            compatibility_mode: 12,
            grid_in_tables: false,
            compressed_punctuation: false,
            spares_punctuation: false,
            balances_widths: false,
            strict_line_ends: false,
            break_before_mark: false,
            loose_line_breaks: false,
            underlines_last_spaces: false,
            numbers_pass_indent: false,
            spacing_adds_up: false,
            properties: HashMap::new(),
            character_size: 10.0,
            own_separators: (false, false),
            note_numbers: Default::default(),
            math_limits: math::Limits::default(),
        }
    }
}

impl Settings {
    /// The tab stop that a hanging indent to `left` gives the first line.
    fn hanging_stop(&self, style: &styles::ParagraphStyle, left: f64) -> styles::HangingStop {
        styles::HangingStop {
            position: left,
            after_steps: self.numbers_pass_indent && style.numbering_id.is_some(),
        }
    }

    /// Whether the pages are the fronts and backs of sheets.
    fn two_sided(&self) -> bool {
        self.even_and_odd_headers || self.mirror_margins
    }

    /// Whether a line may set its punctuation closer to take more text.
    fn squeezes_punctuation(&self, justified: Option<styles::Justified>) -> bool {
        self.compressed_punctuation
            && match justified {
                Some(styles::Justified::AllButLast | styles::Justified::All) => true,
                // Only Word 2010 does so in other lines.
                None | Some(styles::Justified::No) => self.compatibility_mode == 14,
            }
    }

    /// Up to Word 2010, a document that sets punctuation closer sets the
    /// spaces of any line closer too, where one more word fits then.
    fn compresses_spaces(&self) -> bool {
        self.compressed_punctuation && self.compatibility_mode < 15
    }

    fn parse(xml: &[u8], max_events: usize) -> Result<Self> {
        let mut settings = Self::default();
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut buffer = Vec::new();
        let mut endnotes = false;
        for _ in 0..max_events {
            match reader.read_event_into(&mut buffer)? {
                Event::Start(start) | Event::Empty(start) => {
                    let value = attribute(&start, b"val");
                    match local_name(start.name().as_ref()) {
                        b"footnotePr" => endnotes = false,
                        b"endnotePr" => endnotes = true,
                        b"footnote" => settings.own_separators.0 = true,
                        b"endnote" => settings.own_separators.1 = true,
                        name @ (b"numFmt" | b"numStart" | b"numRestart") => {
                            let name = String::from_utf8_lossy(name);
                            settings.note_numbers[usize::from(endnotes)]
                                .read(&name, &value.unwrap_or_default());
                        }
                        b"defaultTabStop" => {
                            let points = parse_f64(value, 0.0) / TWIPS_PER_POINT;
                            if points >= 1.0 {
                                settings.default_tab = points.min(1_584.0);
                            }
                        }
                        b"mirrorMargins" => settings.mirror_margins = toggle_value(&start),
                        b"displayBackgroundShape" => {
                            settings.shows_background = toggle_value(&start);
                        }
                        b"evenAndOddHeaders" => {
                            settings.even_and_odd_headers = toggle_value(&start)
                        }
                        b"themeFontLang" => {
                            settings.east_asian_script =
                                attribute(&start, b"eastAsia").and_then(|language| {
                                    Some(match language.to_ascii_lowercase().as_str() {
                                        "zh-tw" | "zh-hk" | "zh-mo" => "Hant",
                                        name if name.starts_with("ja") => "Jpan",
                                        name if name.starts_with("zh") => "Hans",
                                        name if name.starts_with("ko") => "Hang",
                                        _ => return None,
                                    })
                                });
                        }
                        b"adjustLineHeightInTable" => {
                            settings.grid_in_tables = toggle_value(&start)
                        }
                        b"doNotUseIndentAsNumberingTabStop" => {
                            settings.numbers_pass_indent = toggle_value(&start);
                        }
                        b"splitPgBreakAndParaMark" => {
                            settings.break_before_mark = toggle_value(&start);
                        }
                        b"ulTrailSpace" => {
                            settings.underlines_last_spaces = toggle_value(&start);
                        }
                        b"doNotExpandShiftReturn" => {
                            settings.loose_line_breaks = toggle_value(&start);
                        }
                        b"doNotUseHTMLParagraphAutoSpacing" => {
                            settings.spacing_adds_up = toggle_value(&start);
                        }
                        b"intLim" => {
                            settings.math_limits.integrals_stacked =
                                value.as_deref() == Some("undOvr");
                        }
                        b"naryLim" => {
                            settings.math_limits.others_stacked =
                                value.as_deref() != Some("subSup");
                        }
                        b"balanceSingleByteDoubleByteWidth" => {
                            settings.balances_widths = toggle_value(&start);
                        }
                        b"strictFirstAndLastChars" => {
                            settings.strict_line_ends = toggle_value(&start);
                        }
                        b"noPunctuationKerning" => {
                            settings.spares_punctuation = toggle_value(&start);
                        }
                        b"characterSpacingControl" => {
                            settings.compressed_punctuation =
                                value.is_some_and(|value| value.starts_with("compressPunctuation"));
                        }
                        b"compatSetting"
                            if attribute(&start, b"name").as_deref()
                                == Some("compatibilityMode") =>
                        {
                            settings.compatibility_mode =
                                value.and_then(|value| value.parse().ok()).unwrap_or(12);
                        }
                        _ => {}
                    }
                }
                Event::Eof => return Ok(settings),
                _ => {}
            }
            buffer.clear();
        }
        Err(Error::LimitExceeded(
            "DOCX settings.xml event limit exceeded".into(),
        ))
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

/// `<w:u w:val="…">`: every kind of line underlines but `none`. Without a kind
/// (`<w:u w:color="000000"/>`) Word draws none.
fn underline_value(start: &quick_xml::events::BytesStart<'_>) -> Option<bool> {
    attribute(start, b"val").map(|kind| kind != "none")
}

fn toggle_value(start: &quick_xml::events::BytesStart<'_>) -> bool {
    !matches!(
        attribute(start, b"val").as_deref(),
        Some("0" | "false" | "off")
    )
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
