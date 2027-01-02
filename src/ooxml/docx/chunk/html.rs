//! Writes an HTML page as the paragraphs and tables that Word makes of it.

use std::fmt::Write as _;

use super::css::{self, Declarations, PIXEL, Sheet, Subject};
use super::tree::{Child, Node, parse};
use crate::xml_escape::quoted as escape;

/// What the page needs beside its text.
pub(super) struct Converted {
    /// The elements for `w:body`.
    pub(super) body: String,
    /// The `w:abstractNum` and `w:num` elements of its lists.
    pub(super) numbering: String,
    /// The pictures: their relationship's id, their extension and their bytes.
    pub(super) pictures: Vec<(String, &'static str, Vec<u8>)>,
    pub(super) warnings: Vec<String>,
}

/// Where the numbers of a page's lists start, and its pictures' ids.
#[derive(Clone, Debug)]
pub(super) struct Names {
    pub(super) first_list: usize,
    pub(super) prefix: String,
}

/// Finds the bytes of a picture by the address that the page gives.
pub(super) type FindPicture<'a> = &'a dyn Fn(&str) -> Option<Vec<u8>>;

/// The space that HTML leaves around a paragraph.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Space {
    #[default]
    None,
    /// As much as Word leaves when it is left to it.
    Automatic,
    Points(f64),
}

impl Space {
    fn points(self) -> f64 {
        match self {
            Self::None => 0.0,
            Self::Automatic => 14.0,
            Self::Points(points) => points,
        }
    }

    /// Two spaces next to one another share their room.
    fn with(self, other: Self) -> Self {
        if other.points() > self.points() {
            other
        } else {
            self
        }
    }
}

/// How text looks, which the elements in an element take over.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    font: String,
    size: f64,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    capitals: bool,
    small_capitals: bool,
    raised: Option<bool>,
    spacing: f64,
    color: Option<String>,
    background: Option<String>,
    hidden: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            font: "Times New Roman".into(),
            size: 12.0,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            capitals: false,
            small_capitals: false,
            raised: None,
            spacing: 0.0,
            color: None,
            background: None,
            hidden: false,
        }
    }
}

/// How the lines of a paragraph stand.
#[derive(Clone, Debug, Default)]
struct Lines {
    align: Option<&'static str>,
    left: f64,
    right: f64,
    first: f64,
    /// `w:line` and its `w:lineRule`.
    height: Option<(f64, &'static str)>,
    background: Option<String>,
    /// The lines around it, with the space between them and the text.
    borders: [Option<(css::Line, f64)>; 4],
    /// Spaces and line breaks count.
    keeps_spaces: bool,
    right_to_left: bool,
}

#[derive(Clone, Debug)]
enum Piece {
    Text(String),
    Break,
    PageBreak,
    /// A whole run's content.
    Xml(String),
}

#[derive(Debug)]
struct Paragraph {
    before: Space,
    after: Space,
    page_break_before: bool,
    lines: Lines,
    /// The list and the level of its first paragraph.
    item: Option<(usize, usize)>,
    mark: Look,
    runs: Vec<(Look, Piece)>,
}

enum Block {
    Paragraph(Box<Paragraph>),
    Table(String),
}

/// A list that is open.
struct OpenList {
    number: usize,
    level: usize,
}

/// One list of `numbering.xml`: what stands before the items of each level.
#[derive(Clone, Debug, Default)]
struct ListLevels(Vec<Option<(&'static str, usize)>>);

struct Writer<'a> {
    sheet: Sheet,
    find_picture: FindPicture<'a>,
    names: Names,
    blocks: Vec<Block>,
    open: Option<Paragraph>,
    /// What the next paragraph takes over from the elements that started.
    before: Space,
    breaks_page: bool,
    item: Option<(usize, usize)>,
    lists: Vec<ListLevels>,
    open_lists: Vec<OpenList>,
    /// The elements around the one being written, for selectors.
    path: Vec<(String, Option<String>, Vec<String>)>,
    pictures: Vec<(String, &'static str, Vec<u8>)>,
    warnings: Vec<String>,
}

pub(super) fn convert(
    html: &str,
    limit: usize,
    names: Names,
    find_picture: FindPicture<'_>,
) -> Converted {
    let tree = parse(html, limit);
    let mut sheet = Sheet::default();
    read_sheets(&tree, &mut sheet);
    let mut writer = Writer {
        sheet,
        find_picture,
        names,
        blocks: Vec::new(),
        open: None,
        before: Space::None,
        breaks_page: false,
        item: None,
        lists: Vec::new(),
        open_lists: Vec::new(),
        path: Vec::new(),
        pictures: Vec::new(),
        warnings: Vec::new(),
    };
    writer.children(&tree, &Look::default(), &Lines::default());
    writer.end_paragraph();
    let blocks = std::mem::take(&mut writer.blocks);
    Converted {
        body: write_blocks(&blocks, writer.names.first_list),
        numbering: writer.numbering(),
        pictures: writer.pictures,
        warnings: writer.warnings,
    }
}

fn read_sheets(node: &Node, sheet: &mut Sheet) {
    for child in node.nodes() {
        if child.element == "style" {
            sheet.add(&child.text());
        } else {
            read_sheets(child, sheet);
        }
    }
}

impl Writer<'_> {
    fn children(&mut self, node: &Node, look: &Look, lines: &Lines) {
        for child in &node.children {
            match child {
                Child::Text(text) => self.text(text, look, lines),
                Child::Node(node) => self.node(node, look, lines),
            }
        }
    }

    /// What the page says of an element's look.
    fn style(&self, node: &Node) -> Declarations {
        let subjects: Vec<Subject<'_>> = self
            .path
            .iter()
            .map(|(element, id, classes)| Subject {
                element,
                id: id.as_deref(),
                classes: classes.iter().map(String::as_str).collect(),
            })
            .collect();
        let mut own = given(node);
        own.merge(&self.sheet.style(&subjects));
        if let Some(style) = node.attribute("style") {
            own.merge(&Declarations::parse(style));
        }
        own
    }

    fn node(&mut self, node: &Node, look: &Look, lines: &Lines) {
        let name = node.element.as_str();
        if matches!(
            name,
            "style"
                | "script"
                | "head"
                | "title"
                | "xml"
                | "noscript"
                | "template"
                | "select"
                | "input"
                | "textarea"
                | "object"
                | "iframe"
                | "svg"
                | "video"
                | "audio"
        ) {
            if matches!(name, "object" | "iframe" | "svg" | "video" | "audio") {
                self.warn(format!(
                    "DOCX HTML stored in the file (altChunk): <{name}> is left out"
                ));
            }
            return;
        }
        self.path.push((
            name.to_owned(),
            node.attribute("id").map(str::to_owned),
            node.attribute("class")
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        ));
        let style = self.style(node);
        if style.get("display") != Some("none") {
            let around = look.background.clone();
            let mut look = looked(look, &style);
            // The colour behind a paragraph is not one behind its text.
            if is_block(name) || name == "table" || style.get("display") == Some("block") {
                look.background = around;
            }
            self.styled(node, &style, &look, lines);
        }
        self.path.pop();
    }

    fn styled(&mut self, node: &Node, style: &Declarations, look: &Look, lines: &Lines) {
        let breaks = |name: &str| {
            [format!("page-{name}"), name.to_owned()]
                .iter()
                .any(|name| matches!(style.get(name), Some("always" | "page" | "left" | "right")))
        };
        match node.element.as_str() {
            "br" => {
                let piece = if breaks("break-before") || breaks("break-after") {
                    Piece::PageBreak
                } else {
                    Piece::Break
                };
                self.paragraph(look, lines).runs.push((look.clone(), piece));
            }
            "img" => self.picture(node, style, look, lines),
            "hr" => {
                if breaks("break-before") || breaks("break-after") {
                    self.end_paragraph();
                    self.breaks_page = true;
                } else {
                    self.rule(node, style, look, lines);
                }
            }
            "table" => {
                self.end_paragraph();
                let margins = self.margins(style, look);
                self.before = self.before.with(margins.0);
                self.table(node, style, look, lines);
                self.before = margins.1;
            }
            name if is_block(name) || style.get("display") == Some("block") => {
                self.end_paragraph();
                self.breaks_page |= breaks("break-before");
                self.block(node, style, look, lines);
                self.end_paragraph();
                self.breaks_page |= breaks("break-after");
            }
            _ => self.children(node, look, lines),
        }
    }

    /// The space above and below an element.
    fn margins(&self, style: &Declarations, look: &Look) -> (Space, Space) {
        let side = |name: &str| match style.get(name) {
            None => Space::None,
            Some("auto") => Space::Automatic,
            Some(value) => css::length(value, look.size, 0.0)
                .map_or(Space::None, |points| Space::Points(points.max(0.0))),
        };
        (side("margin-top"), side("margin-bottom"))
    }

    fn block(&mut self, node: &Node, style: &Declarations, look: &Look, lines: &Lines) {
        let (before, after) = self.margins(style, look);
        self.before = self.before.with(before);
        let mut lines = lined(lines, style, look);
        let from = self.blocks.len();
        match node.element.as_str() {
            "ul" | "ol" => {
                let level = self.open_lists.len().min(8);
                let number = self.list(node, style, level);
                self.open_lists.push(OpenList { number, level });
                lines.left += 36.0;
                self.children(node, look, &lines);
                self.open_lists.pop();
            }
            "li" => {
                self.item = self
                    .open_lists
                    .last()
                    .filter(|_| {
                        style.get("list-style-type").or(style.get("list-style")) != Some("none")
                    })
                    .map(|list| (list.number, list.level));
                self.children(node, look, &lines);
                self.end_paragraph();
                // An item without text still has its number.
                if self.item.is_some() {
                    self.paragraph(look, &lines);
                }
                self.item = None;
            }
            _ => self.children(node, look, &lines),
        }
        self.end_paragraph();
        if self.blocks.len() > from
            && let Some(Block::Paragraph(last)) = self.blocks.last_mut()
        {
            last.after = last.after.with(after);
        } else if self.blocks.len() > from {
            self.before = self.before.with(after);
        }
    }

    /// The list of `numbering.xml` for a `ul` or an `ol`.
    fn list(&mut self, node: &Node, style: &Declarations, level: usize) -> usize {
        let asked = style.get("list-style-type").or(style.get("list-style"));
        let ordered = node.element == "ol";
        let kind = match asked.or(node.attribute("type")).unwrap_or_default() {
            "a" | "lower-alpha" | "lower-latin" => "lowerLetter",
            "A" | "upper-alpha" | "upper-latin" => "upperLetter",
            "i" | "lower-roman" => "lowerRoman",
            "I" | "upper-roman" => "upperRoman",
            "1" | "decimal" => "decimal",
            "decimal-leading-zero" => "decimalZero",
            "none" => "none",
            "disc" => "disc",
            "circle" => "circle",
            "square" => "square",
            _ if ordered => "decimal",
            _ => ["disc", "circle", "square"][level.min(2)],
        };
        let start = node
            .attribute("start")
            .and_then(|start| start.trim().parse().ok())
            .unwrap_or(1usize)
            .min(32_767);
        let around = self.open_lists.last().map(|list| list.number);
        let entry = Some((kind, start));
        if let Some(number) = around
            && let Some(levels) = self.lists.get_mut(number)
        {
            if levels.0.len() <= level {
                levels.0.resize(level + 1, None);
            }
            if levels.0[level].is_none() || levels.0[level] == entry {
                levels.0[level] = entry;
                return number;
            }
        }
        let mut levels = ListLevels(vec![None; level + 1]);
        levels.0[level] = entry;
        self.lists.push(levels);
        self.lists.len() - 1
    }

    fn numbering(&self) -> String {
        let mut definitions = String::new();
        let mut numbers = String::new();
        for (index, levels) in self.lists.iter().enumerate() {
            let id = self.names.first_list + index;
            let _ = write!(definitions, r#"<w:abstractNum w:abstractNumId="{id}">"#);
            for (level, entry) in levels.0.iter().enumerate() {
                let Some((kind, start)) = entry else {
                    continue;
                };
                let left = 36 * 20 * (level + 1);
                let (format, text, font) = match *kind {
                    "disc" => ("bullet", "\u{f0b7}".to_owned(), Some("Symbol")),
                    "circle" => ("bullet", "o".to_owned(), Some("Courier New")),
                    "square" => ("bullet", "\u{f0a7}".to_owned(), Some("Wingdings")),
                    "none" => ("none", String::new(), None),
                    kind => (kind, format!("%{}.", level + 1), None),
                };
                let font = font.map_or_else(String::new, |font| {
                    format!(
                        r#"<w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:cs="{font}" w:hint="default"/><w:b w:val="0"/><w:sz w:val="20"/></w:rPr>"#
                    )
                });
                let _ = write!(
                    definitions,
                    r#"<w:lvl w:ilvl="{level}"><w:start w:val="{start}"/><w:numFmt w:val="{format}"/><w:lvlText w:val="{text}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr>{font}</w:lvl>"#
                );
            }
            definitions.push_str("</w:abstractNum>");
            let _ = write!(
                numbers,
                r#"<w:num w:numId="{id}"><w:abstractNumId w:val="{id}"/></w:num>"#
            );
        }
        definitions + &numbers
    }

    /// The open paragraph, or a new one.
    fn paragraph(&mut self, look: &Look, lines: &Lines) -> &mut Paragraph {
        let (before, item, breaks) = (&mut self.before, &mut self.item, &mut self.breaks_page);
        self.open.get_or_insert_with(|| Paragraph {
            before: std::mem::take(before),
            after: Space::None,
            page_break_before: std::mem::take(breaks),
            lines: lines.clone(),
            item: item.take(),
            mark: look.clone(),
            runs: Vec::new(),
        })
    }

    fn end_paragraph(&mut self) {
        let Some(mut paragraph) = self.open.take() else {
            return;
        };
        if let Some((_, Piece::Text(text))) = paragraph.runs.last_mut()
            && !paragraph.lines.keeps_spaces
        {
            text.truncate(text.trim_end_matches(' ').len());
            if text.is_empty() {
                paragraph.runs.pop();
            }
        }
        self.blocks.push(Block::Paragraph(Box::new(paragraph)));
    }

    fn text(&mut self, text: &str, look: &Look, lines: &Lines) {
        if look.hidden {
            return;
        }
        if lines.keeps_spaces {
            let text = text.replace("\r\n", "\n");
            let text = if self.open.is_none() {
                text.strip_prefix('\n').unwrap_or(&text)
            } else {
                &text
            };
            for (index, line) in text.split('\n').enumerate() {
                if index > 0 {
                    self.paragraph(look, lines)
                        .runs
                        .push((look.clone(), Piece::Break));
                }
                if !line.is_empty() {
                    self.paragraph(look, lines)
                        .runs
                        .push((look.clone(), Piece::Text(line.to_owned())));
                }
            }
            return;
        }
        let mut shown = String::with_capacity(text.len());
        for character in text.chars() {
            let character = match character {
                '\t' | '\n' | '\r' | '\u{c}' => ' ',
                character => character,
            };
            if character != ' ' || !shown.ends_with(' ') {
                shown.push(character);
            }
        }
        // No line starts with a space, and none follows another.
        let stands_alone = self.open.as_ref().is_none_or(|open| {
            open.runs.last().is_none_or(|(_, piece)| match piece {
                Piece::Text(text) => text.ends_with(' '),
                Piece::Break | Piece::PageBreak => true,
                Piece::Xml(_) => false,
            })
        });
        let shown = if stands_alone {
            shown.trim_start_matches(' ')
        } else {
            &shown
        };
        if shown.is_empty() {
            return;
        }
        let runs = &mut self.paragraph(look, lines).runs;
        match runs.last_mut() {
            Some((own, Piece::Text(text))) if own == look => text.push_str(shown),
            _ => runs.push((look.clone(), Piece::Text(shown.to_owned()))),
        }
    }

    fn warn(&mut self, warning: String) {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    fn picture(&mut self, node: &Node, style: &Declarations, look: &Look, lines: &Lines) {
        let source = node.attribute("src").unwrap_or_default().trim();
        let bytes = data_address(source).or_else(|| (self.find_picture)(source));
        let Some((extension, pixels, bytes)) = bytes.and_then(|bytes| {
            let (extension, pixels) = picture_size(&bytes)?;
            Some((extension, pixels, bytes))
        }) else {
            self.warn(
                "DOCX HTML stored in the file (altChunk): a picture that the file does not hold, or in another format than PNG, JPEG, GIF and BMP, is left out"
                    .into(),
            );
            return;
        };
        let asked = |name: &str| {
            style
                .get(name)
                .filter(|value| !value.ends_with('%'))
                .and_then(|value| css::length(value, look.size, 0.0))
                .filter(|points| *points > 0.0)
        };
        let (wide, high) = (pixels.0 * PIXEL, pixels.1 * PIXEL);
        let (width, height) = match (asked("width"), asked("height")) {
            (Some(width), Some(height)) => (width, height),
            (Some(width), None) => (width, high * width / wide),
            (None, Some(height)) => (wide * height / high, height),
            (None, None) => (wide, high),
        };
        let id = format!("{}p{}", self.names.prefix, self.pictures.len() + 1);
        let size = format!(
            r#"cx="{:.0}" cy="{:.0}""#,
            width.min(1_584.0) * super::super::EMU_PER_POINT,
            height.min(1_584.0) * super::super::EMU_PER_POINT
        );
        let name = escape(node.attribute("alt").unwrap_or_default());
        let xml = format!(
            r#"<w:drawing><wp:inline><wp:extent {size}/><wp:docPr id="1" name="Picture" descr="{name}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="Picture"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext {size}/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#
        );
        self.pictures.push((id, extension, bytes));
        self.paragraph(look, lines)
            .runs
            .push((look.clone(), Piece::Xml(xml)));
    }

    /// `<hr>`: Word's own horizontal line, in a paragraph in the middle.
    fn rule(&mut self, node: &Node, style: &Declarations, look: &Look, lines: &Lines) {
        self.end_paragraph();
        let height = style
            .get("height")
            .and_then(|height| css::length(height, look.size, 0.0))
            .or_else(|| {
                node.attribute("size")
                    .and_then(|size| size.trim().parse::<f64>().ok())
                    .map(|pixels| pixels * PIXEL)
            })
            .unwrap_or(1.5)
            .clamp(0.25, 100.0);
        let width = style.get("width").unwrap_or("100%");
        let (width, share) = match width.strip_suffix('%') {
            Some(share) => (
                "0".to_owned(),
                share
                    .trim()
                    .parse::<f64>()
                    .unwrap_or(100.0)
                    .clamp(1.0, 100.0)
                    * 10.0,
            ),
            None => (
                css::length(width, look.size, 0.0)
                    .map_or("0".to_owned(), |points| format!("{points:.2}pt")),
                0.0,
            ),
        };
        let color = ["color", "background-color"]
            .iter()
            .find_map(|name| css::color(style.get(name)?));
        let flat = node.attribute("noshade").is_some() || color.is_some();
        let align = match node.attribute("align") {
            Some("left") => "left",
            Some("right") => "right",
            _ => "center",
        };
        let xml = format!(
            r##"<w:pict><v:rect style="width:{width};height:{height:.2}pt" o:hrpct="{share:.0}" o:hralign="{align}" o:hrstd="t"{} o:hr="t" fillcolor="#{}" stroked="f"/></w:pict>"##,
            if flat { r#" o:hrnoshade="t""# } else { "" },
            color.unwrap_or_else(|| "A0A0A0".into()),
        );
        let lines = Lines {
            align: Some(align),
            ..lines.clone()
        };
        let own = Look {
            size: 12.0,
            ..look.clone()
        };
        self.paragraph(&own, &lines)
            .runs
            .push((own.clone(), Piece::Xml(xml)));
        self.end_paragraph();
    }

    fn table(&mut self, node: &Node, style: &Declarations, look: &Look, lines: &Lines) {
        let mut rows = Vec::new();
        collect_rows(node, false, &mut rows);
        let attribute = |name: &str| {
            node.attribute(name)
                .and_then(|value| value.trim().trim_end_matches("px").parse::<f64>().ok())
                .filter(|value| (0.0..=1_000.0).contains(value))
        };
        let collapses = style.get("border-collapse") == Some("collapse");
        let apart = if collapses {
            0.0
        } else {
            style
                .get("border-spacing")
                .and_then(|value| css::length(value.split_whitespace().next()?, look.size, 0.0))
                .or_else(|| attribute("cellspacing").map(|pixels| pixels * PIXEL))
                .unwrap_or(1.5)
        };
        let padding = attribute("cellpadding").unwrap_or(1.0) * PIXEL;
        let ruled = attribute("border")
            .or_else(|| (node.attribute("border") == Some("")).then_some(1.0))
            .unwrap_or(0.0);
        let inner = Lines {
            left: 0.0,
            right: 0.0,
            first: 0.0,
            background: None,
            borders: Default::default(),
            ..lines.clone()
        };
        // For each column that a cell above reaches into: the rows that are
        // left, the columns it spans and its properties.
        let mut held: Vec<Option<(usize, usize, String)>> = Vec::new();
        let mut written = String::new();
        // The space in the first cell is that of the table, which stands out
        // by it.
        let mut inside: Option<[f64; 4]> = None;
        let mut columns = 0usize;
        let mut widths: Vec<f64> = Vec::new();
        let caption = node.nodes().find(|child| child.element == "caption");
        if let Some(caption) = caption {
            let lines = Lines {
                align: Some("center"),
                ..lines.clone()
            };
            self.node(caption, look, &lines);
            self.end_paragraph();
        }
        for (row, is_head) in rows {
            self.path.push(subject(row));
            let row_style = self.style(row);
            let row_look = looked(look, &row_style);
            let row_lines = lined(&inner, &row_style, &row_look);
            let mut cells = String::new();
            let mut column = 0usize;
            let own: Vec<&Node> = row
                .nodes()
                .filter(|cell| matches!(cell.element.as_str(), "td" | "th"))
                .collect();
            let mut own = own.into_iter();
            loop {
                if let Some(slot) = held.get_mut(column)
                    && let Some((left, span, properties)) = slot.take()
                {
                    let _ = write!(
                        cells,
                        "<w:tc><w:tcPr>{properties}<w:vMerge/></w:tcPr><w:p/></w:tc>"
                    );
                    if left > 1 {
                        *slot = Some((left - 1, span, properties));
                    }
                    column += span;
                    continue;
                }
                let Some(cell) = own.next() else {
                    if held.iter().skip(column).any(Option::is_some) {
                        cells.push_str("<w:tc><w:tcPr/><w:p/></w:tc>");
                        column += 1;
                        continue;
                    }
                    break;
                };
                if column >= 200 {
                    break;
                }
                self.path.push(subject(cell));
                let style = self.style(cell);
                if style.get("display") == Some("none") {
                    self.path.pop();
                    continue;
                }
                let spans = |name: &str| {
                    cell.attribute(name)
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, 200)
                };
                let (span, down) = (spans("colspan"), spans("rowspan"));
                let (properties, width) =
                    cell_properties(&style, &row_style, &row_look, (span, padding, ruled > 0.0));
                let cell_look = looked(&row_look, &style);
                inside.get_or_insert_with(|| {
                    SIDES.map(|side| {
                        style
                            .get(&format!("padding-{side}"))
                            .and_then(|value| css::length(value, cell_look.size, 0.0))
                            .map_or(padding, |points| points.max(0.0))
                    })
                });
                let cell_look = Look {
                    background: None,
                    ..cell_look
                };
                let lines = Lines {
                    background: None,
                    borders: Default::default(),
                    left: 0.0,
                    right: 0.0,
                    ..lined(&row_lines, &style, &cell_look)
                };
                let blocks = std::mem::take(&mut self.blocks);
                let before = std::mem::take(&mut self.before);
                let lists = std::mem::take(&mut self.open_lists);
                let item = self.item.take();
                self.children(cell, &cell_look, &lines);
                self.end_paragraph();
                if !matches!(self.blocks.last(), Some(Block::Paragraph(_))) {
                    self.paragraph(&cell_look, &lines);
                    self.end_paragraph();
                }
                let content = std::mem::replace(&mut self.blocks, blocks);
                self.before = before;
                self.open_lists = lists;
                self.item = item;
                self.path.pop();
                let merge = if down > 1 {
                    if held.len() <= column {
                        held.resize(column + 1, None);
                    }
                    held[column] = Some((down - 1, span, properties.clone()));
                    r#"<w:vMerge w:val="restart"/>"#
                } else {
                    ""
                };
                if let (1, Some(width)) = (span, width) {
                    if widths.len() <= column {
                        widths.resize(column + 1, 0.0);
                    }
                    widths[column] = widths[column].max(width);
                }
                let _ = write!(
                    cells,
                    "<w:tc><w:tcPr>{properties}{merge}</w:tcPr>{}</w:tc>",
                    write_blocks(&content, self.names.first_list)
                );
                column += span;
            }
            self.path.pop();
            if cells.is_empty() {
                continue;
            }
            columns = columns.max(column);
            let height = row_style
                .get("height")
                .and_then(|height| css::length(height, row_look.size, 0.0))
                .filter(|height| *height > 0.0)
                .map_or_else(String::new, |height| {
                    format!(r#"<w:trHeight w:val="{:.0}"/>"#, height * 20.0)
                });
            let head = if is_head { "<w:tblHeader/>" } else { "" };
            let _ = write!(
                written,
                "<w:tr><w:trPr>{height}{head}</w:trPr>{cells}</w:tr>"
            );
        }
        if written.is_empty() {
            return;
        }
        let mut properties = String::new();
        let width = style.get("width").map_or_else(
            || r#"<w:tblW w:w="0" w:type="auto"/>"#.into(),
            |width| table_width("tblW", width, look.size),
        );
        properties.push_str(&width);
        let align = match (style.get("align"), style.get("margin-left"), lines.align) {
            (Some("center"), ..) | (None, Some("auto"), _) | (None, None, Some("center")) => {
                Some("center")
            }
            (Some("right"), ..) | (None, None, Some("right")) => Some("right"),
            _ => None,
        };
        if let Some(align) = align {
            let _ = write!(properties, r#"<w:jc w:val="{align}"/>"#);
        } else if lines.left > 0.0 || collapses {
            // Cells without room between them reach out of the margin, as in a
            // table that names its indent.
            let _ = write!(
                properties,
                r#"<w:tblInd w:w="{:.0}" w:type="dxa"/>"#,
                lines.left * 20.0
            );
        }
        if apart > 0.0 {
            let _ = write!(
                properties,
                r#"<w:tblCellSpacing w:w="{:.0}" w:type="dxa"/>"#,
                apart * 10.0
            );
        }
        let mut sides = String::new();
        for side in SIDES {
            match css::border(style, side) {
                Some(line) => sides.push_str(&write_line(side, &line, 0.0)),
                None if ruled > 0.0 => {
                    let _ = write!(
                        sides,
                        r#"<w:{side} w:val="outset" w:sz="{:.0}" w:space="0" w:color="auto"/>"#,
                        (ruled * PIXEL * 8.0).clamp(2.0, 96.0)
                    );
                }
                None => {}
            }
        }
        let _ = write!(properties, "<w:tblBorders>{sides}</w:tblBorders>");
        if let Some(color) = background(style) {
            let _ = write!(
                properties,
                r#"<w:shd w:val="clear" w:color="auto" w:fill="{color}"/>"#
            );
        }
        properties.push_str("<w:tblCellMar>");
        for (side, points) in SIDES.iter().zip(inside.unwrap_or([padding; 4])) {
            let _ = write!(
                properties,
                r#"<w:{side} w:w="{:.0}" w:type="dxa"/>"#,
                points * 20.0
            );
        }
        properties.push_str("</w:tblCellMar>");
        // Word keeps two tables apart with a paragraph that does not show.
        if matches!(self.blocks.last(), Some(Block::Table(_))) {
            self.blocks.push(Block::Table(
                "<w:p><w:pPr><w:rPr><w:vanish/></w:rPr></w:pPr></w:p>".into(),
            ));
        }
        if self.before.points() > 0.0
            && let Some(Block::Paragraph(last)) = self.blocks.last_mut()
        {
            last.after = last.after.with(std::mem::take(&mut self.before));
        }
        widths.resize(columns, 0.0);
        let grid: String = widths
            .iter()
            .map(|width| format!(r#"<w:gridCol w:w="{:.0}"/>"#, width * 20.0))
            .collect();
        self.blocks.push(Block::Table(format!(
            "<w:tbl><w:tblPr>{properties}</w:tblPr><w:tblGrid>{grid}</w:tblGrid>{written}</w:tbl>"
        )));
    }
}

const SIDES: [&str; 4] = ["top", "left", "bottom", "right"];

fn subject(node: &Node) -> (String, Option<String>, Vec<String>) {
    (
        node.element.clone(),
        node.attribute("id").map(str::to_owned),
        node.attribute("class")
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
    )
}

/// The rows of a table, and whether they stand in its head.
fn collect_rows<'a>(node: &'a Node, in_head: bool, rows: &mut Vec<(&'a Node, bool)>) {
    for child in node.nodes() {
        match child.element.as_str() {
            "tr" => rows.push((child, in_head)),
            "thead" => collect_rows(child, true, rows),
            "tbody" | "tfoot" => collect_rows(child, false, rows),
            _ => {}
        }
    }
}

/// `w:tcPr` without its ends, and the width that the page gives the cell.
fn cell_properties(
    style: &Declarations,
    row: &Declarations,
    look: &Look,
    (span, padding, ruled): (usize, f64, bool),
) -> (String, Option<f64>) {
    let mut own = String::new();
    let length = |name: &str| css::length(style.get(name)?, look.size, 0.0);
    // Word takes the width that a page gives with the space in the cell.
    let width = style
        .get("width")
        .filter(|width| !width.ends_with('%'))
        .and_then(|width| css::length(width, look.size, 0.0))
        .filter(|width| *width > 0.0);
    match (style.get("width"), width) {
        (_, Some(width)) => {
            let _ = write!(own, r#"<w:tcW w:w="{:.0}" w:type="dxa"/>"#, width * 20.0);
        }
        (Some(width), None) => own.push_str(&table_width("tcW", width, look.size)),
        _ => own.push_str(r#"<w:tcW w:w="0" w:type="auto"/>"#),
    }
    if span > 1 {
        let _ = write!(own, r#"<w:gridSpan w:val="{span}"/>"#);
    }
    let mut sides = String::new();
    for side in SIDES {
        match css::border(style, side) {
            Some(line) => sides.push_str(&write_line(side, &line, 0.0)),
            None if ruled => {
                let _ = write!(
                    sides,
                    r#"<w:{side} w:val="inset" w:sz="6" w:space="0" w:color="auto"/>"#
                );
            }
            None => {}
        }
    }
    if !sides.is_empty() {
        let _ = write!(own, "<w:tcBorders>{sides}</w:tcBorders>");
    }
    if let Some(color) = background(style).or_else(|| background(row)) {
        let _ = write!(
            own,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{color}"/>"#
        );
    }
    let margins: String = SIDES
        .iter()
        .map(|side| {
            let points = length(&format!("padding-{side}")).unwrap_or(padding);
            format!(
                r#"<w:{side} w:w="{:.0}" w:type="dxa"/>"#,
                points.max(0.0) * 20.0
            )
        })
        .collect();
    let _ = write!(own, "<w:tcMar>{margins}</w:tcMar>");
    if style.get("white-space") == Some("nowrap") {
        own.push_str("<w:noWrap/>");
    }
    let place = match style.get("vertical-align").or(row.get("vertical-align")) {
        Some("top" | "baseline") => "top",
        Some("bottom") => "bottom",
        _ => "center",
    };
    let _ = write!(own, r#"<w:vAlign w:val="{place}"/>"#);
    (own, width)
}

fn table_width(element: &str, width: &str, em: f64) -> String {
    let share = width
        .strip_suffix('%')
        .and_then(|share| share.trim().parse::<f64>().ok())
        .filter(|share| (0.0..=1_000.0).contains(share));
    if let Some(share) = share {
        return format!(r#"<w:{element} w:w="{:.0}" w:type="pct"/>"#, share * 50.0);
    }
    match css::length(width, em, 0.0).filter(|width| *width > 0.0) {
        Some(width) => format!(r#"<w:{element} w:w="{:.0}" w:type="dxa"/>"#, width * 20.0),
        None => format!(r#"<w:{element} w:w="0" w:type="auto"/>"#),
    }
}

fn write_line(side: &str, line: &css::Line, space: f64) -> String {
    if line.width <= 0.0 {
        return format!(r#"<w:{side} w:val="nil"/>"#);
    }
    let kind = match line.kind.as_str() {
        "dotted" => "dotted",
        "dashed" => "dashed",
        "double" => "double",
        "groove" => "threeDEngrave",
        "ridge" => "threeDEmboss",
        "inset" => "inset",
        "outset" => "outset",
        _ => "single",
    };
    // The two lines of a double one and the gap between them share the width.
    let width = if kind == "double" {
        line.width / 3.0
    } else {
        line.width
    };
    format!(
        r#"<w:{side} w:val="{kind}" w:sz="{:.0}" w:space="{space:.0}" w:color="{}"/>"#,
        (width * 8.0).clamp(2.0, 96.0),
        line.color.as_deref().unwrap_or("auto")
    )
}

fn background(style: &Declarations) -> Option<String> {
    style
        .get("background-color")
        .and_then(css::color)
        .or_else(|| {
            style
                .get("background")?
                .split_whitespace()
                .find_map(css::color)
        })
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "html"
            | "body"
            | "p"
            | "div"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "li"
            | "dl"
            | "dt"
            | "dd"
            | "blockquote"
            | "pre"
            | "center"
            | "address"
            | "form"
            | "fieldset"
            | "section"
            | "article"
            | "aside"
            | "header"
            | "footer"
            | "main"
            | "nav"
            | "figure"
            | "figcaption"
            | "caption"
            | "legend"
    )
}

/// What an element looks like before the page says anything, with what its
/// attributes ask for.
fn given(node: &Node) -> Declarations {
    let mut own = Declarations::default();
    let name = node.element.as_str();
    let both = |own: &mut Declarations| {
        own.set("margin-top", "auto");
        own.set("margin-bottom", "auto");
    };
    match name {
        "p" | "dl" | "ul" | "ol" | "li" => both(&mut own),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            both(&mut own);
            own.set("font-weight", "bold");
            let size = match name {
                "h1" => "24pt",
                "h2" => "18pt",
                "h3" => "13.5pt",
                "h4" => "12pt",
                "h5" => "10pt",
                _ => "7.5pt",
            };
            own.set("font-size", size);
        }
        "blockquote" | "figure" => {
            both(&mut own);
            own.set("margin-left", "36pt");
            own.set("margin-right", "36pt");
        }
        "dd" => own.set("margin-left", "36pt"),
        "pre" => {
            own.set("white-space", "pre");
            own.set("font-family", "Courier New");
            own.set("font-size", "10pt");
        }
        "code" | "tt" | "kbd" | "samp" => {
            own.set("font-family", "Courier New");
            own.set("font-size", "10pt");
        }
        "b" | "strong" => own.set("font-weight", "bold"),
        "th" => {
            own.set("font-weight", "bold");
            own.set("text-align", "center");
        }
        "i" | "em" | "cite" | "var" | "dfn" | "address" => own.set("font-style", "italic"),
        "u" | "ins" => own.set("text-decoration", "underline"),
        "s" | "strike" | "del" => own.set("text-decoration", "line-through"),
        "sup" => own.set("vertical-align", "super"),
        "sub" => own.set("vertical-align", "sub"),
        "big" => own.set("font-size", "larger"),
        "small" => own.set("font-size", "smaller"),
        "mark" => own.set("background-color", "#FFFF00"),
        "center" => own.set("text-align", "center"),
        "a" if node.attribute("href").is_some() => {
            own.set("color", "#0000FF");
            own.set("text-decoration", "underline");
        }
        _ => {}
    }
    if name == "font" {
        for (from, to) in [("face", "font-family"), ("color", "color")] {
            if let Some(value) = node.attribute(from) {
                own.set(to, value);
            }
        }
        let size = node.attribute("size").and_then(|size| {
            let size = size.trim();
            let number: i32 = size.trim_start_matches('+').parse().ok()?;
            let step = if size.starts_with(['+', '-']) {
                3 + number
            } else {
                number
            };
            Some(
                ["7.5pt", "10pt", "12pt", "13.5pt", "18pt", "24pt", "36pt"]
                    [(step.clamp(1, 7) - 1) as usize],
            )
        });
        if let Some(size) = size {
            own.set("font-size", size);
        }
    }
    if let Some(color) = node.attribute("bgcolor") {
        own.set("background-color", color);
    }
    if node
        .attribute("dir")
        .is_some_and(|dir| dir.eq_ignore_ascii_case("rtl"))
    {
        own.set("direction", "rtl");
    }
    if node.attribute("nowrap").is_some() {
        own.set("white-space", "nowrap");
    }
    if let Some(align) = node.attribute("valign") {
        own.set("vertical-align", &align.to_ascii_lowercase());
    }
    if let Some(align) = node.attribute("align") {
        let align = align.to_ascii_lowercase();
        // On a table it says where the table stands, not its text.
        let property = if name == "table" {
            "align"
        } else {
            "text-align"
        };
        if name != "img" && name != "hr" {
            own.set(property, &align);
        }
    }
    for side in ["width", "height"] {
        if let Some(value) = node.attribute(side) {
            let value = value.trim();
            if value.ends_with('%') || value.parse::<f64>().is_err() {
                own.set(side, value);
            } else {
                own.set(side, &format!("{value}px"));
            }
        }
    }
    own
}

/// The look of an element in one that looks like `outer`.
fn looked(outer: &Look, style: &Declarations) -> Look {
    let mut look = outer.clone();
    if let Some(font) = style.get("font") {
        let sized = font.split_whitespace().position(|part| {
            part.starts_with(|first: char| first.is_ascii_digit() || first == '.')
                || css::font_size(part, outer.size).is_some()
        });
        let parts: Vec<&str> = font.split_whitespace().collect();
        if let Some(sized) = sized {
            look.bold = parts[..sized].iter().any(|part| is_bold(part, false));
            look.italic = parts[..sized]
                .iter()
                .any(|part| matches!(*part, "italic" | "oblique"));
            let size = parts[sized].split('/').next().unwrap_or_default();
            look.size = css::font_size(size, outer.size).unwrap_or(look.size);
            if let Some(font) = family(&parts[sized + 1..].join(" ")) {
                look.font = font;
            }
        }
    }
    if let Some(font) = style.get("font-family").and_then(family) {
        look.font = font;
    }
    if let Some(size) = style
        .get("font-size")
        .and_then(|size| css::font_size(size, outer.size))
    {
        look.size = size;
    }
    if let Some(weight) = style.get("font-weight") {
        look.bold = is_bold(weight, outer.bold);
    }
    if let Some(slant) = style.get("font-style") {
        look.italic = matches!(slant, "italic" | "oblique");
    }
    if let Some(variant) = style.get("font-variant") {
        look.small_capitals = variant.contains("small-caps");
    }
    if let Some(case) = style.get("text-transform") {
        look.capitals = case == "uppercase";
    }
    for name in ["text-decoration", "text-decoration-line"] {
        if let Some(lines) = style.get(name) {
            if lines.contains("none") {
                look.underline = false;
                look.strike = false;
            }
            look.underline |= lines.contains("underline");
            look.strike |= lines.contains("line-through");
        }
    }
    match style.get("vertical-align") {
        Some("super") => look.raised = Some(true),
        Some("sub") => look.raised = Some(false),
        Some("baseline") => look.raised = None,
        _ => {}
    }
    if let Some(spacing) = style.get("letter-spacing") {
        look.spacing = css::length(spacing, look.size, 0.0).unwrap_or(0.0);
    }
    if let Some(color) = style.get("color") {
        look.color = css::color(color).or(look.color);
    }
    look.background = background(style).or(look.background);
    if let Some(shown) = style.get("visibility") {
        look.hidden = shown == "hidden";
    }
    look
}

fn is_bold(weight: &str, outer: bool) -> bool {
    match weight {
        "bold" | "bolder" => true,
        "normal" | "lighter" => false,
        "inherit" => outer,
        weight => weight.parse::<u32>().map_or(outer, |weight| weight >= 600),
    }
}

/// The first font of a list, which Word takes whether or not it has it.
fn family(list: &str) -> Option<String> {
    let first = list
        .split(',')
        .map(|font| font.trim().trim_matches(['"', '\'']).trim())
        .find(|font| !font.is_empty())?;
    Some(
        match first.to_ascii_lowercase().as_str() {
            "inherit" | "initial" => return None,
            "serif" => "Times New Roman",
            "sans-serif" | "system-ui" | "-apple-system" | "ui-sans-serif" => "Arial",
            "monospace" => "Courier New",
            _ => first,
        }
        .to_owned(),
    )
}

/// How the lines stand in an element, in one where they stand like `outer`.
fn lined(outer: &Lines, style: &Declarations, look: &Look) -> Lines {
    let mut lines = outer.clone();
    let length = |name: &str| css::length(style.get(name)?, look.size, 0.0);
    lines.left += length("margin-left").unwrap_or(0.0);
    lines.right += length("margin-right").unwrap_or(0.0);
    if let Some(first) = length("text-indent") {
        lines.first = first;
    }
    match style.get("text-align") {
        Some("left" | "start") => lines.align = Some("left"),
        Some("right" | "end") => lines.align = Some("right"),
        Some("center" | "-webkit-center") => lines.align = Some("center"),
        Some("justify") => lines.align = Some("both"),
        _ => {}
    }
    if let Some(height) = style.get("line-height") {
        let multiple = height
            .parse::<f64>()
            .ok()
            .or_else(|| Some(height.strip_suffix('%')?.trim().parse::<f64>().ok()? / 100.0))
            .or_else(|| {
                let height = height.strip_suffix("em")?;
                height.parse::<f64>().ok()
            });
        lines.height = match multiple {
            Some(multiple) if (0.05..=20.0).contains(&multiple) => Some((multiple * 240.0, "auto")),
            Some(_) => lines.height,
            None if height == "normal" => None,
            None => css::length(height, look.size, 0.0)
                .filter(|points| *points > 0.0)
                .map(|points| (points * 20.0, "atLeast"))
                .or(lines.height),
        };
    }
    if let Some(spaces) = style.get("white-space") {
        lines.keeps_spaces = matches!(spaces, "pre" | "pre-wrap" | "break-spaces");
    }
    if let Some(direction) = style.get("direction") {
        lines.right_to_left = direction == "rtl";
    }
    lines.background = background(style).or(lines.background);
    for (own, side) in lines.borders.iter_mut().zip(SIDES) {
        if let Some(line) = css::border(style, side) {
            let space = length(&format!("padding-{side}")).unwrap_or(0.0);
            *own = Some((line, space.clamp(0.0, 31.0))).filter(|(line, _)| line.width > 0.0);
        }
    }
    lines
}

fn write_blocks(blocks: &[Block], first_list: usize) -> String {
    let mut xml = String::new();
    for block in blocks {
        match block {
            Block::Table(table) => xml.push_str(table),
            Block::Paragraph(paragraph) => write_paragraph(&mut xml, paragraph, first_list),
        }
    }
    xml
}

fn write_paragraph(xml: &mut String, paragraph: &Paragraph, first_list: usize) {
    let lines = &paragraph.lines;
    xml.push_str("<w:p><w:pPr>");
    if paragraph.page_break_before {
        xml.push_str("<w:pageBreakBefore/>");
    }
    if let Some((list, level)) = paragraph.item {
        let _ = write!(
            xml,
            r#"<w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{}"/></w:numPr>"#,
            first_list + list
        );
    }
    if lines.borders.iter().any(Option::is_some) {
        xml.push_str("<w:pBdr>");
        for (line, side) in lines.borders.iter().zip(SIDES) {
            if let Some((line, space)) = line {
                xml.push_str(&write_line(side, line, *space));
            }
        }
        xml.push_str("</w:pBdr>");
    }
    if let Some(color) = &lines.background {
        let _ = write!(
            xml,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{color}"/>"#
        );
    }
    if lines.right_to_left {
        xml.push_str("<w:bidi/>");
    }
    xml.push_str("<w:spacing");
    for (side, space) in [("before", paragraph.before), ("after", paragraph.after)] {
        let _ = match space {
            Space::Automatic => write!(xml, r#" w:{side}="100" w:{side}Autospacing="1""#),
            _ => write!(
                xml,
                r#" w:{side}="{:.0}" w:{side}Autospacing="0""#,
                space.points() * 20.0
            ),
        };
    }
    let (height, rule) = lines.height.unwrap_or((240.0, "auto"));
    let _ = write!(
        xml,
        r#" w:line="{height:.0}" w:lineRule="{rule}"/><w:contextualSpacing w:val="0"/>"#
    );
    let hanging = if paragraph.item.is_some() {
        18.0
    } else {
        -lines.first
    };
    let first = if hanging > 0.0 {
        format!(r#"w:hanging="{:.0}""#, hanging * 20.0)
    } else {
        format!(r#"w:firstLine="{:.0}""#, -hanging * 20.0)
    };
    let _ = write!(
        xml,
        r#"<w:ind w:left="{:.0}" w:right="{:.0}" {first}/><w:jc w:val="{}"/>"#,
        lines.left * 20.0,
        lines.right * 20.0,
        // What Word calls left is where the text starts.
        match (
            lines.align.unwrap_or("left"),
            lines.align,
            lines.right_to_left
        ) {
            ("right", _, true) => "left",
            ("left", Some(_), true) => "right",
            (align, ..) => align,
        },
    );
    write_look(xml, &paragraph.mark);
    xml.push_str("</w:pPr>");
    for (look, piece) in &paragraph.runs {
        xml.push_str("<w:r>");
        write_look(xml, look);
        match piece {
            Piece::Break => xml.push_str("<w:br/>"),
            Piece::PageBreak => xml.push_str(r#"<w:br w:type="page"/>"#),
            Piece::Xml(own) => xml.push_str(own),
            Piece::Text(text) => {
                for (index, part) in text.split('\t').enumerate() {
                    if index > 0 {
                        xml.push_str("<w:tab/>");
                    }
                    let part: String = part
                        .chars()
                        .filter(|character| !character.is_control())
                        .collect();
                    let _ = write!(xml, r#"<w:t xml:space="preserve">{}</w:t>"#, escape(&part));
                }
            }
        }
        xml.push_str("</w:r>");
    }
    xml.push_str("</w:p>");
}

fn write_look(xml: &mut String, look: &Look) {
    let font = escape(&look.font);
    let _ = write!(
        xml,
        r#"<w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/>"#
    );
    for (name, on) in [
        ("b", look.bold),
        ("i", look.italic),
        ("caps", look.capitals),
        ("smallCaps", look.small_capitals),
        ("strike", look.strike),
    ] {
        let _ = write!(xml, r#"<w:{name} w:val="{}"/>"#, u8::from(on));
    }
    let _ = write!(
        xml,
        r#"<w:color w:val="{}"/><w:spacing w:val="{:.0}"/><w:sz w:val="{size:.0}"/><w:szCs w:val="{size:.0}"/>"#,
        look.color.as_deref().unwrap_or("auto"),
        look.spacing * 20.0,
        size = look.size * 2.0,
    );
    xml.push_str(if look.underline {
        r#"<w:u w:val="single"/>"#
    } else {
        r#"<w:u w:val="none"/>"#
    });
    if let Some(color) = &look.background {
        let _ = write!(
            xml,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{color}"/>"#
        );
    }
    if let Some(raised) = look.raised {
        let _ = write!(
            xml,
            r#"<w:vertAlign w:val="{}script"/>"#,
            if raised { "super" } else { "sub" }
        );
    }
    xml.push_str("</w:rPr>");
}

/// The bytes that a `data:` address holds.
fn data_address(address: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let (head, data) = address.strip_prefix("data:")?.split_once(',')?;
    if !head.ends_with(";base64") {
        return None;
    }
    let data: String = data.split_whitespace().collect();
    base64::engine::general_purpose::STANDARD.decode(data).ok()
}

/// The kind of a picture, by the end of its name, and its size in pixels.
fn picture_size(bytes: &[u8]) -> Option<(&'static str, (f64, f64))> {
    let extension = match image::guess_format(bytes).ok()? {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpeg",
        image::ImageFormat::Bmp => "bmp",
        image::ImageFormat::Gif => {
            let side = |at: usize| {
                Some(f64::from(u16::from_le_bytes([
                    *bytes.get(at)?,
                    *bytes.get(at + 1)?,
                ])))
            };
            let size = (side(6)?, side(8)?);
            return (size.0 > 0.0 && size.1 > 0.0).then_some(("gif", size));
        }
        _ => return None,
    };
    let (width, height) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    (width > 0 && height > 0).then(|| (extension, (f64::from(width), f64::from(height))))
}
