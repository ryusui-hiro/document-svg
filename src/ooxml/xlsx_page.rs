//! What Excel prints around a worksheet: the header and footer.
//!
//! `<headerFooter>` holds each header and footer as one string in Excel's
//! own code language (`&L`, `&C`, `&R` start the three sections; `&P` is the
//! page number, `&G` a picture, `&B` toggles bold, and so on). Header and
//! footer pictures live in a VML part referenced by `<legacyDrawingHF>`, one
//! `<v:shape>` per position, its id naming the position: `LH`, `CH`, `RH`
//! for the header, `LF`, `CF`, `RF` for the footer. First and even pages add
//! `FIRST` or `EVEN` to the position when that variant is enabled.

use std::collections::HashMap;
use std::io::{Read, Seek};

use quick_xml::Reader;
use quick_xml::events::Event;

use super::font_metrics::{FontMetrics, reach_of};
use super::xlsx_print::paper_line;
use crate::error::{Error, Result};
use crate::ir::{ClipPath, IDENTITY, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun};
use crate::ooxml::vml::PictureLook;
use crate::ooxml::xlsx_drawing::{LoadedPicture, PictureCache, rectangle_path};
use crate::ooxml::{Relationships, ZipPackage, attribute, decode_xml_reference, local_name};

#[derive(Clone, Debug, Default)]
pub(super) struct HeaderFooter {
    pub odd_header: String,
    pub odd_footer: String,
    pub even_header: String,
    pub even_footer: String,
    pub first_header: String,
    pub first_footer: String,
    pub different_first: bool,
    pub different_odd_even: bool,
    /// `scaleWithDoc="0"`: the text keeps its size when the sheet is scaled.
    pub keeps_size: bool,
    /// `alignWithMargins="0"`: the text starts at the usual margins, whatever
    /// those of the sheet are.
    pub own_margins: bool,
    /// `<legacyDrawingHF r:id>`: the VML part with the header and footer pictures.
    pub picture_relationship: String,
}

impl HeaderFooter {
    pub fn is_empty(&self) -> bool {
        [
            &self.odd_header,
            &self.odd_footer,
            &self.even_header,
            &self.even_footer,
            &self.first_header,
            &self.first_footer,
        ]
        .iter()
        .all(|value| value.is_empty())
    }

    /// Whether a header or footer prints how many pages there are (`&N`).
    pub fn counts_pages(&self) -> bool {
        [
            &self.odd_header,
            &self.odd_footer,
            &self.even_header,
            &self.even_footer,
            &self.first_header,
            &self.first_footer,
        ]
        .iter()
        .any(|value| value.contains("&N") || value.contains("&n"))
    }

    /// Select the text and VML picture suffix together by 1-based sheet page.
    fn for_page(&self, number: usize) -> (&str, &str, &'static str) {
        if self.different_first && number == 1 {
            (&self.first_header, &self.first_footer, "FIRST")
        } else if self.different_odd_even && number.is_multiple_of(2) {
            (&self.even_header, &self.even_footer, "EVEN")
        } else {
            (&self.odd_header, &self.odd_footer, "")
        }
    }
}

/// Read `<headerFooter>` and `<legacyDrawingHF>` from a worksheet or chart sheet.
pub(super) fn parse_header_footer(xml: &[u8], max_events: usize) -> Result<HeaderFooter> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut result = HeaderFooter::default();
    let mut capture = None::<String>;
    let mut text = String::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "XLSX header/footer event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start) => {
                let qualified = start.name();
                let name = local_name(qualified.as_ref());
                match name {
                    b"headerFooter" => {
                        let flag = |key: &[u8]| {
                            attribute(&start, key)
                                .is_some_and(|value| value == "1" || value == "true")
                        };
                        result.different_first = flag(b"differentFirst");
                        result.different_odd_even = flag(b"differentOddEven");
                        let off = |key: &[u8]| {
                            attribute(&start, key)
                                .is_some_and(|value| value == "0" || value == "false")
                        };
                        result.keeps_size = off(b"scaleWithDoc");
                        result.own_margins = off(b"alignWithMargins");
                    }
                    b"oddHeader" | b"oddFooter" | b"evenHeader" | b"evenFooter"
                    | b"firstHeader" | b"firstFooter" => {
                        capture = Some(String::from_utf8_lossy(name).into_owned());
                        text.clear();
                    }
                    b"legacyDrawingHF" => {
                        result.picture_relationship = attribute(&start, b"id").unwrap_or_default();
                    }
                    _ => {}
                }
            }
            Event::Text(value) if capture.is_some() => {
                let decoded = value.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid header/footer text: {error}"))
                })?;
                text.push_str(&quick_xml::escape::unescape(&decoded).map_err(|error| {
                    Error::InvalidInput(format!("invalid header/footer text: {error}"))
                })?);
            }
            Event::GeneralRef(reference) if capture.is_some() => {
                text.push_str(&decode_xml_reference(&reference, "header/footer")?);
            }
            Event::End(end) => {
                if let Some(field) =
                    capture.take_if(|field| field.as_bytes() == local_name(end.name().as_ref()))
                {
                    let value = std::mem::take(&mut text);
                    match field.as_str() {
                        "oddHeader" => result.odd_header = value,
                        "oddFooter" => result.odd_footer = value,
                        "evenHeader" => result.even_header = value,
                        "evenFooter" => result.even_footer = value,
                        "firstHeader" => result.first_header = value,
                        _ => result.first_footer = value,
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(result)
}

#[derive(Clone, Debug)]
pub(super) struct HeaderPicture {
    pub picture: LoadedPicture,
    pub width: f64,
    pub height: f64,
    /// What is cut off it, and what is done to its colours.
    pub look: PictureLook,
}

/// A CSS length from a VML `style`, in points.
fn vml_length(value: &str) -> Option<f64> {
    let value = value.trim();
    let (number, factor) = if let Some(number) = value.strip_suffix("pt") {
        (number, 1.0)
    } else if let Some(number) = value.strip_suffix("px") {
        (number, 0.75)
    } else if let Some(number) = value.strip_suffix("in") {
        (number, 72.0)
    } else if let Some(number) = value.strip_suffix("cm") {
        (number, 72.0 / 2.54)
    } else if let Some(number) = value.strip_suffix("mm") {
        (number, 72.0 / 25.4)
    } else {
        (value, 0.75)
    };
    number
        .trim()
        .parse::<f64>()
        .ok()
        .map(|number| number * factor)
}

/// Read the header and footer pictures from their VML part, keyed by position.
pub(super) fn parse_header_pictures(
    vml: &[u8],
    relationships: &Relationships,
    vml_part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    pictures: &mut PictureCache,
    max_events: usize,
) -> Result<(HashMap<String, HeaderPicture>, Vec<String>)> {
    let mut reader = Reader::from_reader(vml);
    reader.config_mut().trim_text(true);
    reader.config_mut().check_end_names = false;
    let mut buffer = Vec::new();
    let mut found = HashMap::new();
    let mut warnings = Vec::new();
    let mut current = None::<(String, f64, f64)>;
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "XLSX header picture event limit exceeded".into(),
            ));
        }
        let event = match reader.read_event_into(&mut buffer) {
            Ok(event) => event,
            Err(error) => {
                warnings.push(format!(
                    "header and footer pictures in {vml_part} could not be read: {error}"
                ));
                break;
            }
        };
        match event {
            Event::Start(start) | Event::Empty(start) => match local_name(start.name().as_ref()) {
                b"shape" => {
                    let id = attribute(&start, b"id").unwrap_or_default();
                    let style = attribute(&start, b"style").unwrap_or_default();
                    let mut width = 0.0;
                    let mut height = 0.0;
                    for declaration in style.split(';') {
                        if let Some((key, value)) = declaration.split_once(':') {
                            match key.trim() {
                                "width" => width = vml_length(value).unwrap_or(0.0),
                                "height" => height = vml_length(value).unwrap_or(0.0),
                                _ => {}
                            }
                        }
                    }
                    current = Some((id, width, height));
                }
                b"imagedata" => {
                    if let Some((id, width, height)) = current.clone()
                        && let Some(relationship) = attribute(&start, b"relid")
                    {
                        match relationships.target(&relationship, vml_part) {
                            Some(part) => match pictures.load(package, &part)? {
                                Ok(picture) => {
                                    found.insert(
                                        id,
                                        HeaderPicture {
                                            picture,
                                            width,
                                            height,
                                            look: PictureLook::read(|name| {
                                                attribute(&start, name.as_bytes())
                                            }),
                                        },
                                    );
                                }
                                Err(warning) => warnings.push(format!("header/footer {warning}")),
                            },
                            None => warnings.push(format!(
                                "header/footer picture {id} has no image part ({relationship})"
                            )),
                        }
                    }
                }
                _ => {}
            },
            Event::End(end) if local_name(end.name().as_ref()) == b"shape" => current = None,
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok((found, warnings))
}

#[derive(Clone, Debug, PartialEq)]
enum Item {
    Text {
        text: String,
        font_family: String,
        font_size: f64,
        bold: bool,
        italic: bool,
        color: String,
    },
    Picture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Section {
    Left,
    Center,
    Right,
}

/// What the codes in a header or footer refer to on one page.
pub(super) struct HeaderFooterFields<'a> {
    /// The page's place in the printout, 1 for the first; picks the first,
    /// even or odd header.
    pub sequence: usize,
    /// The number `&P` prints, after `firstPageNumber`.
    pub page: usize,
    pub pages: usize,
    pub sheet: &'a str,
    pub file_name: Option<&'a str>,
    pub font_family: &'a str,
    pub font_size: f64,
}

/// Split a header or footer string into its three sections, each a list of
/// lines of text and picture items. Fields this reader leaves empty are
/// named in `unsupported`.
fn parse_sections(
    value: &str,
    fields: &HeaderFooterFields<'_>,
    unsupported: &mut Vec<&'static str>,
) -> HashMap<Section, Vec<Vec<Item>>> {
    let mut sections: HashMap<Section, Vec<Vec<Item>>> = HashMap::new();
    let mut section = Section::Center;
    let mut font_family = fields.font_family.to_owned();
    let mut font_size = fields.font_size;
    let mut bold = false;
    let mut italic = false;
    let mut color = "#000000".to_owned();
    let mut pending = String::new();
    let characters = value.chars().collect::<Vec<_>>();
    let mut index = 0usize;

    let flush = |sections: &mut HashMap<Section, Vec<Vec<Item>>>,
                 section: Section,
                 pending: &mut String,
                 font_family: &str,
                 font_size: f64,
                 bold: bool,
                 italic: bool,
                 color: &str| {
        if pending.is_empty() {
            return;
        }
        let lines = sections.entry(section).or_insert_with(|| vec![Vec::new()]);
        lines
            .last_mut()
            .expect("a section always has a line")
            .push(Item::Text {
                text: std::mem::take(pending),
                font_family: font_family.to_owned(),
                font_size,
                bold,
                italic,
                color: color.to_owned(),
            });
    };

    while index < characters.len() {
        let character = characters[index];
        if character == '\n' || character == '\r' {
            flush(
                &mut sections,
                section,
                &mut pending,
                &font_family,
                font_size,
                bold,
                italic,
                &color,
            );
            if character == '\n' {
                sections
                    .entry(section)
                    .or_insert_with(|| vec![Vec::new()])
                    .push(Vec::new());
            }
            index += 1;
            continue;
        }
        if character != '&' || index + 1 >= characters.len() {
            pending.push(character);
            index += 1;
            continue;
        }
        let code = characters[index + 1];
        index += 2;
        match code {
            '&' => pending.push('&'),
            'L' | 'C' | 'R' => {
                flush(
                    &mut sections,
                    section,
                    &mut pending,
                    &font_family,
                    font_size,
                    bold,
                    italic,
                    &color,
                );
                section = match code {
                    'L' => Section::Left,
                    'C' => Section::Center,
                    _ => Section::Right,
                };
            }
            'P' | 'N' => {
                let mut number = if code == 'P' {
                    fields.page
                } else {
                    fields.pages
                } as i64;
                // `&P+1`, `&P-2`: Excel adds the offset to the page number.
                if code == 'P' && index < characters.len() && matches!(characters[index], '+' | '-')
                {
                    let sign = if characters[index] == '-' { -1 } else { 1 };
                    let start = index + 1;
                    let mut end = start;
                    while end < characters.len() && characters[end].is_ascii_digit() {
                        end += 1;
                    }
                    if end > start {
                        let offset = characters[start..end]
                            .iter()
                            .collect::<String>()
                            .parse::<i64>()
                            .unwrap_or(0);
                        number += sign * offset;
                        index = end;
                    }
                }
                pending.push_str(&number.to_string());
            }
            'A' => pending.push_str(fields.sheet),
            'F' => match fields.file_name {
                Some(name) => pending.push_str(name),
                None => unsupported.push("&F (file name)"),
            },
            'Z' => unsupported.push("&Z (file path)"),
            'D' => unsupported.push("&D (print date)"),
            'T' => unsupported.push("&T (print time)"),
            'G' => {
                flush(
                    &mut sections,
                    section,
                    &mut pending,
                    &font_family,
                    font_size,
                    bold,
                    italic,
                    &color,
                );
                sections
                    .entry(section)
                    .or_insert_with(|| vec![Vec::new()])
                    .last_mut()
                    .expect("a section always has a line")
                    .push(Item::Picture);
            }
            'B' | 'I' => {
                flush(
                    &mut sections,
                    section,
                    &mut pending,
                    &font_family,
                    font_size,
                    bold,
                    italic,
                    &color,
                );
                if code == 'B' {
                    bold = !bold;
                } else {
                    italic = !italic;
                }
            }
            '"' => {
                flush(
                    &mut sections,
                    section,
                    &mut pending,
                    &font_family,
                    font_size,
                    bold,
                    italic,
                    &color,
                );
                let start = index;
                while index < characters.len() && characters[index] != '"' {
                    index += 1;
                }
                let specification = characters[start..index.min(characters.len())]
                    .iter()
                    .collect::<String>();
                index += 1;
                let (family, style) = specification
                    .split_once(',')
                    .unwrap_or((&specification, ""));
                if !family.is_empty() && family != "-" {
                    font_family = format!("{family}, {}", fields.font_family);
                }
                let style = style.to_ascii_lowercase();
                bold = style.contains("bold");
                italic = style.contains("italic") || style.contains("oblique");
            }
            'K' => {
                flush(
                    &mut sections,
                    section,
                    &mut pending,
                    &font_family,
                    font_size,
                    bold,
                    italic,
                    &color,
                );
                let end = (index + 6).min(characters.len());
                let value = characters[index..end].iter().collect::<String>();
                if value.len() == 6 && value.chars().all(|character| character.is_ascii_hexdigit())
                {
                    color = format!("#{}", value.to_ascii_uppercase());
                }
                index = end;
            }
            digit if digit.is_ascii_digit() => {
                flush(
                    &mut sections,
                    section,
                    &mut pending,
                    &font_family,
                    font_size,
                    bold,
                    italic,
                    &color,
                );
                let start = index - 1;
                while index < characters.len() && characters[index].is_ascii_digit() {
                    index += 1;
                }
                if let Ok(size) = characters[start..index]
                    .iter()
                    .collect::<String>()
                    .parse::<f64>()
                    && size > 0.0
                {
                    font_size = size.min(409.0);
                }
            }
            // Underline, strike-through, superscript, subscript, outline
            // and shadow change how the text looks, not what it says.
            _ => {}
        }
    }
    flush(
        &mut sections,
        section,
        &mut pending,
        &font_family,
        font_size,
        bold,
        italic,
        &color,
    );
    sections
}

/// The room a piece of a line takes, in points.
#[derive(Clone, Copy, Default)]
struct Extent {
    width: f64,
    /// Above and below the baseline.
    above: f64,
    below: f64,
    /// From one line to the next.
    pitch: f64,
}

impl Extent {
    fn of(item: &Item, picture: Option<&HeaderPicture>) -> Self {
        match item {
            Item::Text {
                text,
                font_family,
                font_size,
                bold,
                ..
            } => {
                let (above, below) = reach_of(font_family);
                Self {
                    width: FontMetrics::of(font_family).bold(*bold).width(text) * font_size,
                    above: above * font_size,
                    below: below * font_size,
                    pitch: paper_line(font_family, *font_size) * font_size,
                }
            }
            Item::Picture => picture.map_or_else(Self::default, |picture| Self {
                width: picture.width,
                above: picture.height,
                below: 0.0,
                pitch: picture.height,
            }),
        }
    }

    /// The room of a line with both.
    fn beside(self, other: Self) -> Self {
        Self {
            width: self.width + other.width,
            above: self.above.max(other.above),
            below: self.below.max(other.below),
            pitch: self.pitch.max(other.pitch),
        }
    }

    fn height(self) -> f64 {
        self.above + self.below
    }
}

/// How near to the edge of the paper a printer comes.
const EDGE: f64 = 12.0;
/// What Excel leaves between the margin and a header or a footer.
const HEADER_GAP: f64 = 1.1;
const FOOTER_GAP: f64 = 1.9;

/// The margins at the sides that Excel gives a header that does not follow
/// those of the sheet.
const OWN_MARGIN: f64 = 0.7 * 72.0;

/// Page geometry the header and footer are laid out against, in points.
pub(super) struct PageMargins {
    pub left: f64,
    pub right: f64,
    pub header: f64,
    pub footer: f64,
    /// The print scale, which the text has too.
    pub scale: f64,
}

/// Draw the header and footer of one page onto it.
pub(super) fn render_header_footer(
    page: &mut Page,
    header_footer: &HeaderFooter,
    pictures: &HashMap<String, HeaderPicture>,
    fields: &HeaderFooterFields<'_>,
    margins: &PageMargins,
) {
    let (header, footer, suffix) = header_footer.for_page(fields.sequence);
    let scale = if header_footer.keeps_size {
        1.0
    } else {
        margins.scale
    };
    let (left_margin, right_margin) = if header_footer.own_margins {
        (OWN_MARGIN, OWN_MARGIN)
    } else {
        (margins.left, margins.right)
    };
    let mut unsupported = Vec::new();
    for (value, is_header) in [(header, true), (footer, false)] {
        if value.is_empty() {
            continue;
        }
        let sections = parse_sections(value, fields, &mut unsupported);
        let mut ordered = sections.into_iter().collect::<Vec<_>>();
        ordered.sort_by_key(|(section, _)| *section as u8);
        for (section, lines) in ordered {
            let position = format!(
                "{}{}",
                match section {
                    Section::Left => 'L',
                    Section::Center => 'C',
                    Section::Right => 'R',
                },
                if is_header { 'H' } else { 'F' }
            );
            // Never borrow an ordinary logo when the chosen variant is missing.
            let picture_id = format!("{position}{suffix}");
            let picture = pictures.get(&picture_id);
            if lines.iter().flatten().any(|item| *item == Item::Picture) && picture.is_none() {
                page.warn(format!(
                    "{} picture at {picture_id} has no image; it was left out",
                    if is_header { "header" } else { "footer" }
                ));
            }
            let lines = lines
                .into_iter()
                .filter(|line| !line.is_empty())
                .map(|mut line| {
                    for item in &mut line {
                        if let Item::Text { font_size, .. } = item {
                            *font_size *= scale;
                        }
                    }
                    let sizes = line
                        .iter()
                        .map(|item| Extent::of(item, picture))
                        .collect::<Vec<_>>();
                    let whole = sizes
                        .iter()
                        .copied()
                        .fold(Extent::default(), Extent::beside);
                    (line, sizes, whole)
                })
                .collect::<Vec<_>>();
            let last = lines.last().map_or(0.0, |(.., line)| line.height());
            let others = lines.iter().rev().skip(1);
            let total_height = last + others.map(|(.., line)| line.pitch).sum::<f64>();
            let mut top = if is_header {
                margins.header.max(EDGE) + HEADER_GAP
            } else {
                page.height - margins.footer.max(EDGE) - FOOTER_GAP - total_height
            };
            // Only text keeps a gap to the margin.
            let gap = if is_header { HEADER_GAP } else { -FOOTER_GAP };
            for (line_index, (items, sizes, line)) in lines.into_iter().enumerate() {
                let width = line.width;
                let mut x = match section {
                    Section::Left => left_margin,
                    Section::Center => (page.width - width) / 2.0,
                    Section::Right => page.width - right_margin - width,
                };
                for (item_index, (item, size)) in items.into_iter().zip(sizes).enumerate() {
                    let id = format!(
                        "{}-{}-{}-{}-{}",
                        if is_header {
                            "page-header"
                        } else {
                            "page-footer"
                        },
                        page.number,
                        position,
                        line_index + 1,
                        item_index + 1
                    );
                    match item {
                        Item::Text {
                            text,
                            font_family,
                            font_size,
                            bold,
                            italic,
                            color,
                        } => page.nodes.push(Node::Text {
                            id,
                            x,
                            y: top + line.above,
                            runs: vec![TextRun {
                                text,
                                font_family,
                                font_size,
                                bold,
                                italic,
                                fill: Paint::solid(color),
                                ..TextRun::default()
                            }],
                            anchor: TextAnchor::Start,
                            transform: IDENTITY,
                            opacity: 1.0,
                            stroke: Stroke::default(),
                            clip_id: None,
                            meta: SourceMeta {
                                kind: if is_header {
                                    "page-header"
                                } else {
                                    "page-footer"
                                }
                                .into(),
                                source_id: format!("{}!{position}", fields.sheet),
                                ..SourceMeta::default()
                            },
                        }),
                        Item::Picture => {
                            if let Some(picture) = picture
                                && size.width > 0.0
                                && size.above > 0.0
                            {
                                let y = top + line.height() - size.above - gap;
                                let mut place = [x, y, size.width, size.above];
                                let mut clip_id = None;
                                if let Some([left, upper, right, lower]) = picture.look.crop() {
                                    let clip = format!("{id}-crop");
                                    page.clips.push(ClipPath {
                                        id: clip.clone(),
                                        d: rectangle_path(place),
                                        transform: IDENTITY,
                                        fill_rule: "nonzero".into(),
                                        parent_id: None,
                                        additional_paths: Vec::new(),
                                    });
                                    clip_id = Some(clip);
                                    let whole = [
                                        size.width / (1.0 - left - right),
                                        size.above / (1.0 - upper - lower),
                                    ];
                                    place = [
                                        x - whole[0] * left,
                                        y - whole[1] * upper,
                                        whole[0],
                                        whole[1],
                                    ];
                                }
                                let [image_x, image_y, width, height] = place;
                                page.nodes.push(Node::Image {
                                    id,
                                    href: picture.picture.href.clone(),
                                    x: image_x,
                                    y: image_y,
                                    width,
                                    height,
                                    transform: IDENTITY,
                                    opacity: 1.0,
                                    clip_id,
                                    meta: SourceMeta {
                                        kind: if is_header {
                                            "page-header-image"
                                        } else {
                                            "page-footer-image"
                                        }
                                        .into(),
                                        source_id: format!("{}!{picture_id}", fields.sheet),
                                        image_effects: picture.look.effects.clone(),
                                        ..SourceMeta::default()
                                    },
                                });
                            }
                        }
                    }
                    x += size.width;
                }
                top += line.pitch;
            }
        }
    }
    unsupported.sort_unstable();
    unsupported.dedup();
    for field in unsupported {
        page.warn(format!(
            "header/footer field {field} of worksheet {} was left empty",
            fields.sheet
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::{HeaderFooterFields, Item, Section, parse_sections};

    fn fields() -> HeaderFooterFields<'static> {
        HeaderFooterFields {
            sequence: 2,
            page: 2,
            pages: 5,
            sheet: "Data",
            file_name: Some("book.xlsx"),
            font_family: "Calibri",
            font_size: 11.0,
        }
    }

    fn texts(lines: &[Vec<Item>]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                line.iter()
                    .map(|item| match item {
                        Item::Text { text, .. } => text.clone(),
                        Item::Picture => "[picture]".into(),
                    })
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn uses_the_sheet_page_variant_for_header_and_footer_pictures() {
        use super::{
            HeaderFooter, HeaderPicture, LoadedPicture, Node, Page, PageMargins,
            render_header_footer,
        };
        let mut settings = HeaderFooter {
            different_first: true,
            different_odd_even: true,
            first_header: "&C&G".into(),
            even_header: "&C&G".into(),
            odd_header: "&C&G".into(),
            even_footer: "&C&G".into(),
            ..Default::default()
        };
        let mut pictures = ["CH", "CHFIRST", "CHEVEN", "CFEVEN"]
            .into_iter()
            .map(|slot| {
                (
                    slot.to_owned(),
                    HeaderPicture {
                        picture: LoadedPicture {
                            href: format!("test:{slot}"),
                            pixels: None,
                            kind: "drawing-image",
                        },
                        width: 24.0,
                        height: 18.0,
                        look: super::PictureLook::default(),
                    },
                )
            })
            .collect::<std::collections::HashMap<_, _>>();
        let render = |settings: &HeaderFooter, pictures: &_, sequence| {
            // The output page and displayed page number need not be the sheet page.
            let mut page = Page::new(sequence + 1, 600.0, 800.0, "xlsx");
            render_header_footer(
                &mut page,
                settings,
                pictures,
                &HeaderFooterFields {
                    sequence,
                    page: sequence + 7,
                    ..fields()
                },
                &PageMargins {
                    left: 36.0,
                    right: 36.0,
                    header: 18.0,
                    footer: 18.0,
                    scale: 1.0,
                },
            );
            let images = page
                .nodes
                .iter()
                .map(|node| {
                    let Node::Image { href, meta, .. } = node else {
                        panic!("expected only pictures")
                    };
                    assert_eq!(
                        href,
                        &format!("test:{}", meta.source_id.strip_prefix("Data!").unwrap())
                    );
                    meta.source_id.clone()
                })
                .collect::<Vec<_>>();
            (images, page.warnings)
        };
        for (sequence, expected) in [
            (1, vec!["Data!CHFIRST"]),
            (2, vec!["Data!CHEVEN", "Data!CFEVEN"]),
            (3, vec!["Data!CH"]),
        ] {
            let (images, warnings) = render(&settings, &pictures, sequence);
            assert_eq!(images, expected);
            assert!(warnings.is_empty());
        }
        pictures.remove("CHFIRST");
        let (images, warnings) = render(&settings, &pictures, 1);
        assert!(images.is_empty());
        assert_eq!(
            warnings,
            ["header picture at CHFIRST has no image; it was left out"]
        );
        // An omitted or intentionally blank section does not request a picture.
        for variants in ["", "<firstHeader/><evenHeader></evenHeader>"] {
            let xml = format!(
                r#"<worksheet><headerFooter differentFirst="1" differentOddEven="1"><oddHeader>&amp;C&amp;G</oddHeader>{variants}</headerFooter></worksheet>"#
            );
            let blank = super::parse_header_footer(xml.as_bytes(), 100).unwrap();
            for sequence in [1, 2] {
                assert_eq!(render(&blank, &pictures, sequence), (vec![], vec![]));
            }
            assert_eq!(render(&blank, &pictures, 3).0, ["Data!CH"]);
        }
        settings.different_first = false;
        settings.different_odd_even = false;
        for sequence in [1, 2] {
            assert_eq!(render(&settings, &pictures, sequence).0, ["Data!CH"]);
        }
    }

    #[test]
    fn splits_sections_and_resolves_fields() {
        let mut unsupported = Vec::new();
        let sections = parse_sections("&L&G&A&CPage &P of &N&R&F &D", &fields(), &mut unsupported);
        assert_eq!(texts(&sections[&Section::Left]), ["[picture]Data"]);
        assert_eq!(texts(&sections[&Section::Center]), ["Page 2 of 5"]);
        assert_eq!(texts(&sections[&Section::Right]), ["book.xlsx "]);
        assert_eq!(unsupported, ["&D (print date)"]);
    }

    #[test]
    fn applies_fonts_sizes_colours_and_offsets() {
        let mut unsupported = Vec::new();
        let sections = parse_sections(
            "&\"Georgia,Bold Italic\"&14&KFF0000Title&&Co &P+10\nNext",
            &fields(),
            &mut unsupported,
        );
        let lines = &sections[&Section::Center];
        assert_eq!(texts(lines), ["Title&Co 12", "Next"]);
        let Item::Text {
            font_family,
            font_size,
            bold,
            italic,
            color,
            ..
        } = &lines[0][0]
        else {
            panic!("expected text");
        };
        assert!(font_family.starts_with("Georgia"));
        assert_eq!(*font_size, 14.0);
        assert!(*bold && *italic);
        assert_eq!(color, "#FF0000");
        assert!(unsupported.is_empty());
    }
}
