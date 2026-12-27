//! The HTML subset draw.io writes into labels, read into blocks of styled
//! text with the margins, indents and markers a browser gives them.

use super::*;

/// The deepest nesting of elements a label is read with; tags past it keep
/// their text and lose their effect.
const MAX_LABEL_DEPTH: usize = 64;
/// How many tables deep a table is still laid out as one; a deeper one is
/// drawn as lines of text.
const MAX_TABLE_DEPTH: usize = 3;

/// How much height a line gives its text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Leading {
    /// So many times the font size.
    Times(f64),
    Pixels(f64),
}

impl Leading {
    pub(super) fn pixels(self, font_size: f64) -> f64 {
        match self {
            Self::Times(factor) => font_size * factor,
            Self::Pixels(height) => height,
        }
    }
}

/// A stretch of label text in one style, with what a [`TextRun`] cannot say.
#[derive(Clone, Debug)]
pub(super) struct Span {
    pub(super) run: TextRun,
    /// The colour behind the text, from `background-color`.
    pub(super) highlight: Option<String>,
    pub(super) leading: Leading,
    pub(super) underline: bool,
    pub(super) line_through: bool,
    /// Whether `white-space` keeps the text on one line.
    pub(super) nowrap: bool,
    /// The picture that stands here, in place of [`PICTURE`].
    pub(super) picture: Option<LinePicture>,
    /// How much wider a justified line makes the space the text ends in.
    pub(super) stretch: f64,
}

/// The one character a picture in a line counts as.
pub(super) const PICTURE: char = '\u{fffc}';

impl Span {
    pub(super) fn new(run: TextRun) -> Self {
        Self {
            run,
            highlight: None,
            leading: Leading::Times(LINE_HEIGHT),
            underline: false,
            line_through: false,
            nowrap: false,
            stretch: 0.0,
            picture: None,
        }
    }

    /// This style with other text in it.
    pub(super) fn with_text(&self, text: String) -> Self {
        Self {
            run: TextRun {
                text,
                ..self.run.clone()
            },
            ..self.clone()
        }
    }
}

pub(super) enum Content {
    Text(Vec<Span>),
    Table(Box<Table>),
    /// An `<hr>` this thick.
    Rule(f64),
    /// Room without text: padding, or an empty element with a height.
    Space(f64),
}

/// One paragraph of a label: the text between two line breaks, or a rule.
pub(super) struct Block {
    pub(super) content: Content,
    /// The `text-align` of the element it is in, when that sets one.
    pub(super) align: Option<String>,
    /// How far the element is indented from each side.
    pub(super) left: f64,
    pub(super) right: f64,
    /// The margin above it, already collapsed with the one before.
    pub(super) before: f64,
    /// A list item's bullet or number, in front of its first line.
    pub(super) marker: Option<String>,
    /// The element's own style: an empty line is as high as its text would
    /// be, and no line is lower.
    pub(super) strut: Span,
}

/// A line round an element, from its CSS `border`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Border {
    pub(super) width: f64,
    pub(super) color: String,
}

/// The box of an element with a background or a border of its own.
pub(super) struct ElementBox {
    /// The blocks it holds.
    pub(super) blocks: std::ops::Range<usize>,
    /// How far its outer edge is indented from each side.
    pub(super) left: f64,
    pub(super) right: f64,
    pub(super) background: Option<String>,
    pub(super) border: Option<Border>,
}

/// A label read into blocks, and the margin below the last one.
pub(super) struct Markup {
    pub(super) blocks: Vec<Block>,
    /// The boxes behind the blocks, outer ones first.
    pub(super) boxes: Vec<ElementBox>,
    pub(super) after: f64,
}

impl Markup {
    /// The pictures in its lines, but not those in its tables, which keep
    /// their own size.
    pub(super) fn pictures(&self) -> impl Iterator<Item = &LinePicture> {
        self.blocks
            .iter()
            .filter_map(|block| match &block.content {
                Content::Text(spans) => Some(spans),
                _ => None,
            })
            .flatten()
            .filter_map(|span| span.picture.as_ref())
    }

    /// Sizes the pictures that ask for a share of the label's width.
    pub(super) fn fit_pictures(&mut self, width: f64) {
        for block in &mut self.blocks {
            let room = (width - block.left - block.right).max(0.0);
            if let Content::Text(spans) = &mut block.content {
                for picture in spans.iter_mut().filter_map(|span| span.picture.as_mut()) {
                    if picture.is_relative() {
                        picture.fit(Some(room));
                    }
                }
            }
        }
    }

    pub(super) fn is_blank(&self) -> bool {
        self.blocks.iter().all(|block| match &block.content {
            Content::Text(spans) => {
                block.marker.is_none() && spans.iter().all(|span| span.run.text.trim().is_empty())
            }
            Content::Table(_) | Content::Rule(_) => false,
            Content::Space(_) => true,
        })
    }
}

/// What an element's tag changes for what is inside it.
#[derive(Clone)]
struct Context {
    span: Span,
    strut: Span,
    align: Option<String>,
    left: f64,
    right: f64,
    preformatted: bool,
    transform: Option<String>,
}

/// What stands before the items of a list.
#[derive(Clone, Copy, PartialEq)]
enum Marker {
    None,
    Bullet(char),
    /// A number written as the list's `type` says.
    Number(char),
}

/// The marker a tag's `list-style` or `type` asks for.
fn list_marker(attributes: &[(String, String)]) -> Option<Marker> {
    let style = css_property(attributes, "list-style-type")
        .or_else(|| css_property(attributes, "list-style"));
    let named = style.as_deref().and_then(|style| {
        style.split_whitespace().find_map(|word| {
            Some(match word {
                "none" => Marker::None,
                "disc" => Marker::Bullet(DISC),
                "circle" => Marker::Bullet(CIRCLE),
                "square" => Marker::Bullet(SQUARE),
                "decimal" => Marker::Number('1'),
                "lower-alpha" | "lower-latin" => Marker::Number('a'),
                "upper-alpha" | "upper-latin" => Marker::Number('A'),
                "lower-roman" => Marker::Number('i'),
                "upper-roman" => Marker::Number('I'),
                _ => return None,
            })
        })
    });
    named.or_else(|| match attribute_value(attributes, "type")? {
        "disc" => Some(Marker::Bullet(DISC)),
        "circle" => Some(Marker::Bullet(CIRCLE)),
        "square" => Some(Marker::Bullet(SQUARE)),
        kind => match kind.chars().next()? {
            kind @ ('1' | 'a' | 'A' | 'i' | 'I') => Some(Marker::Number(kind)),
            _ => None,
        },
    })
}

/// The bullets of a list, of a list in a list, and of one deeper still.
const DISC: char = '\u{2022}';
const CIRCLE: char = '\u{25e6}';
const SQUARE: char = '\u{25aa}';

/// Counts the items of one open list.
struct List {
    marker: Marker,
    next: u32,
}

struct Element {
    name: String,
    /// The surroundings to go back to.
    outside: Context,
    is_block: bool,
    margin_after: f64,
    padding_after: f64,
    /// The CSS `height`, which an element with nothing in it takes up.
    height: f64,
    blocks_before: usize,
    list: Option<List>,
    /// Where its box is among the boxes read, if it has one.
    element_box: Option<usize>,
}

struct Reader {
    context: Context,
    elements: Vec<Element>,
    blocks: Vec<Block>,
    boxes: Vec<ElementBox>,
    line: Vec<Span>,
    marker: Option<String>,
    margin: f64,
    /// Whether the text so far ends in a line feed that ended a line.
    ends_in_feed: bool,
}

impl Reader {
    fn new(base: &Span) -> Self {
        let span = base.clone();
        Self {
            context: Context {
                strut: span.clone(),
                span,
                align: None,
                left: 0.0,
                right: 0.0,
                preformatted: false,
                transform: None,
            },
            elements: Vec::new(),
            blocks: Vec::new(),
            boxes: Vec::new(),
            line: Vec::new(),
            marker: None,
            margin: 0.0,
            ends_in_feed: false,
        }
    }

    fn push(&mut self, content: Content) {
        let marker = match content {
            Content::Text(_) => self.marker.take(),
            _ => None,
        };
        self.blocks.push(Block {
            content,
            align: self.context.align.clone(),
            left: self.context.left,
            right: self.context.right,
            before: std::mem::take(&mut self.margin),
            marker,
            strut: self.context.strut.clone(),
        });
    }

    /// Ends the line being read. A line with nothing on it only counts when a
    /// `<br>` ends it, or when it is all a list item has.
    fn end_line(&mut self, broken: bool) {
        let mut line = std::mem::take(&mut self.line);
        if !self.context.preformatted {
            while let Some(last) = line.last_mut() {
                let kept = last.run.text.trim_end_matches(' ').len();
                last.run.text.truncate(kept);
                if kept > 0 {
                    break;
                }
                line.pop();
            }
        }
        if broken || !line.is_empty() {
            self.push(Content::Text(line));
        }
    }

    /// Adds text, running white space together as a browser does.
    fn text(&mut self, text: &str) {
        for character in text.chars() {
            match character {
                // draw.io turns line feeds into `<br>` before it shows a label.
                '\n' => {
                    self.ends_in_feed |= !self.line.is_empty();
                    self.end_line(true);
                }
                '\r' => {}
                ' ' | '\t' if !self.context.preformatted => {
                    let ends_open = self
                        .line
                        .last()
                        .is_some_and(|span| !span.run.text.ends_with(' '));
                    if ends_open {
                        self.character(' ');
                    }
                }
                _ => self.character(character),
            }
        }
    }

    fn character(&mut self, character: char) {
        self.ends_in_feed = false;
        let style = &self.context.span;
        let same = self.line.last().is_some_and(|last| {
            last.picture.is_none()
                && last.highlight == style.highlight
                && last.leading == style.leading
                && last.underline == style.underline
                && last.line_through == style.line_through
                && last.nowrap == style.nowrap
                && same_style(&last.run, &style.run)
        });
        if !same {
            self.line.push(style.with_text(String::new()));
        }
        let starts_word = self
            .line
            .iter()
            .rev()
            .find_map(|span| span.run.text.chars().last())
            .is_none_or(char::is_whitespace);
        let text = &mut self.line.last_mut().expect("span").run.text;
        match self.context.transform.as_deref() {
            Some("uppercase") => text.extend(character.to_uppercase()),
            Some("lowercase") => text.extend(character.to_lowercase()),
            Some("capitalize") if starts_word => text.extend(character.to_uppercase()),
            _ => text.push(character),
        }
    }

    fn open(&mut self, tag: &str) {
        self.ends_in_feed = false;
        let name = tag_name(tag);
        let attributes = html_attributes(tag);
        match name.as_str() {
            "br" => return self.end_line(true),
            "img" => {
                let style = &self.context.span;
                let picture = LinePicture::read(&attributes, style.run.font_size);
                if picture.is_some() {
                    let mut span = style.with_text(PICTURE.to_string());
                    span.picture = picture;
                    span.highlight = None;
                    span.underline = false;
                    span.line_through = false;
                    self.line.push(span);
                }
                return;
            }
            "wbr" => return self.character('\u{200b}'),
            // A cell of a table that is not laid out as one stands a space
            // apart from the cell before it.
            "td" | "th" => self.text(" "),
            "hr" => {
                self.end_line(false);
                self.close_paragraph();
                let margin = self.context.strut.run.font_size / 2.0;
                self.margin = self.margin.max(margin);
                // A browser's rule is a one-pixel border round nothing;
                // `size` gives its whole height.
                let thickness = attribute_value(&attributes, "size")
                    .and_then(|value| value.parse::<f64>().ok())
                    .map_or(2.0, |size| size.clamp(1.0, 100.0));
                self.push(Content::Rule(thickness));
                self.margin = margin;
                return;
            }
            _ => {}
        }
        if self.elements.len() >= MAX_LABEL_DEPTH || name == "input" {
            return;
        }
        let is_block = is_block(&name);
        if is_block {
            self.end_line(false);
            self.close_paragraph();
            if name == "li" {
                self.close_item();
            }
        }
        let outside = self.context.clone();
        let parent_size = outside.span.run.font_size;
        set_element_style(&name, &mut self.context.span);
        if is_block {
            // A background on a block colours its box, not its text.
            self.context.span.highlight = None;
        }
        apply_inline_style(tag, &mut self.context.span);
        if let Some(transform) = css_property(&attributes, "text-transform") {
            self.context.transform = Some(transform);
        }
        if name == "pre" {
            self.context.preformatted = true;
        }
        if let Some(value) = css_property(&attributes, "white-space") {
            self.context.preformatted = value == "pre" || value == "pre-wrap";
        }
        let mut element = Element {
            name,
            outside,
            is_block,
            margin_after: 0.0,
            padding_after: 0.0,
            height: 0.0,
            blocks_before: 0,
            list: None,
            element_box: None,
        };
        if is_block {
            self.open_block(&mut element, tag, &attributes, parent_size);
        }
        self.elements.push(element);
    }

    /// Sets the box of a block element: its margins, indent, alignment and
    /// background, and the marker of a list item.
    fn open_block(
        &mut self,
        element: &mut Element,
        tag: &str,
        attributes: &[(String, String)],
        parent_size: f64,
    ) {
        let context = &mut self.context;
        let background = context.span.highlight.take();
        context.span.highlight = element.outside.span.highlight.clone();
        context.strut = context.span.with_text(String::new());
        context.align = match element.name.as_str() {
            "center" => Some("center".to_owned()),
            _ => text_align(tag).or(context.align.take()),
        };
        let size = context.span.run.font_size;
        // The browser's own margins, as [top, right, bottom, left].
        let nested = self
            .elements
            .iter()
            .any(|element| matches!(element.name.as_str(), "ul" | "ol"));
        let mut margin = match element.name.as_str() {
            "p" | "dl" | "pre" => [size, 0.0, size, 0.0],
            "ul" | "ol" if !nested => [size, 0.0, size, 0.0],
            "blockquote" | "figure" => [size, 40.0, size, 40.0],
            "dd" => [0.0, 0.0, 0.0, 40.0],
            "h1" => [size * 0.67, 0.0, size * 0.67, 0.0],
            "h2" => [size * 0.83, 0.0, size * 0.83, 0.0],
            "h3" => [size, 0.0, size, 0.0],
            "h4" => [size * 1.33, 0.0, size * 1.33, 0.0],
            "h5" => [size * 1.67, 0.0, size * 1.67, 0.0],
            "h6" => [size * 2.33, 0.0, size * 2.33, 0.0],
            _ => [0.0; 4],
        };
        let mut padding = match element.name.as_str() {
            "ul" | "ol" => [0.0, 0.0, 0.0, 40.0],
            _ => [0.0; 4],
        };
        css_sides(attributes, "margin", size, &mut margin);
        css_sides(attributes, "padding", size, &mut padding);
        let border = css_border(attributes, &self.context.span);
        if background.is_some() || border.is_some() {
            element.element_box = Some(self.boxes.len());
            self.boxes.push(ElementBox {
                blocks: self.blocks.len()..self.blocks.len(),
                left: self.context.left + margin[3],
                right: self.context.right + margin[1],
                background,
                border: border.clone(),
            });
        }
        if let Some(border) = border {
            for side in &mut padding {
                *side = side.max(0.0) + border.width;
            }
        }
        self.context.left += margin[3] + padding[3].max(0.0);
        self.context.right += margin[1] + padding[1].max(0.0);
        self.margin = self.margin.max(margin[0]);
        if padding[0] > 0.0 {
            self.push(Content::Space(padding[0]));
        }
        element.margin_after = margin[2];
        element.padding_after = padding[2].max(0.0);
        element.height = css_property(attributes, "height")
            .and_then(|value| css_length(&value, parent_size))
            .unwrap_or(0.0)
            .clamp(0.0, 10_000.0);
        element.blocks_before = self.blocks.len();
        match element.name.as_str() {
            "ul" | "ol" => {
                let depth = self
                    .elements
                    .iter()
                    .filter(|element| element.list.is_some())
                    .count();
                let usual = match (element.name.as_str(), depth) {
                    ("ol", _) => Marker::Number('1'),
                    (_, 0) => Marker::Bullet(DISC),
                    (_, 1) => Marker::Bullet(CIRCLE),
                    _ => Marker::Bullet(SQUARE),
                };
                element.list = Some(List {
                    marker: list_marker(attributes).unwrap_or(usual),
                    next: attribute_value(attributes, "start")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(1),
                });
            }
            "li" => {
                let list = self
                    .elements
                    .iter_mut()
                    .rev()
                    .find_map(|element| element.list.as_mut());
                let (marker, number) = match list {
                    Some(list) => {
                        let number = list.next;
                        list.next = number.saturating_add(1);
                        (list.marker, number)
                    }
                    None => (Marker::Bullet(DISC), 1),
                };
                self.marker = match list_marker(attributes).unwrap_or(marker) {
                    Marker::None => None,
                    Marker::Bullet(bullet) => Some(bullet.to_string()),
                    Marker::Number(kind) => Some(format!("{}. ", item_number(number, kind))),
                };
            }
            _ => {}
        }
    }

    /// Closes the innermost open element of this name, and everything a
    /// missing end tag left open inside it.
    fn close(&mut self, name: &str) {
        let Some(position) = self
            .elements
            .iter()
            .rposition(|element| element.name == name)
        else {
            return;
        };
        while self.elements.len() > position {
            self.close_last();
        }
    }

    fn close_last(&mut self) {
        let Some(element) = self.elements.pop() else {
            return;
        };
        if element.is_block {
            let empty_item = element.name == "li" && self.marker.is_some();
            self.end_line(empty_item);
            if element.height > 0.0 && self.blocks.len() == element.blocks_before {
                self.push(Content::Space(element.height));
            }
            if element.padding_after > 0.0 {
                self.push(Content::Space(element.padding_after));
            }
            if let Some(index) = element.element_box {
                self.boxes[index].blocks.end = self.blocks.len();
            }
            self.margin = self.margin.max(element.margin_after);
        }
        self.context = element.outside;
    }

    /// A block element ends the paragraph it opens in, as HTML has it.
    fn close_paragraph(&mut self) {
        if let Some(position) = self
            .elements
            .iter()
            .rposition(|element| element.name == "p")
            && !self.elements[position + 1..]
                .iter()
                .any(|element| element.is_block)
        {
            self.close("p");
        }
    }

    /// An item ends the one before it in the same list.
    fn close_item(&mut self) {
        let last = self
            .elements
            .iter()
            .rposition(|element| matches!(element.name.as_str(), "li" | "ul" | "ol"));
        if last.is_some_and(|position| self.elements[position].name == "li") {
            self.close("li");
        }
    }

    fn finish(mut self) -> Markup {
        while !self.elements.is_empty() {
            self.close_last();
        }
        // draw.io counts the empty line after a last line feed, which a
        // `<br>` in its place would not have.
        self.end_line(self.ends_in_feed);
        Markup {
            blocks: self.blocks,
            boxes: self.boxes,
            after: self.margin,
        }
    }
}

/// Whether two runs differ in nothing but their text.
pub(super) fn same_style(one: &TextRun, other: &TextRun) -> bool {
    one.font_family == other.font_family
        && one.font_size == other.font_size
        && one.bold == other.bold
        && one.italic == other.italic
        && one.fill == other.fill
        && one.baseline_shift == other.baseline_shift
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "div"
            | "p"
            | "ul"
            | "ol"
            | "li"
            | "dl"
            | "dt"
            | "dd"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "pre"
            | "blockquote"
            | "figure"
            | "center"
            | "table"
            | "tr"
            | "section"
            | "article"
            | "header"
            | "footer"
    )
}

/// How a numbered list with this `type` writes a number.
fn item_number(number: u32, kind: char) -> String {
    match kind {
        'a' | 'A' if number > 0 => {
            let first = if kind == 'a' { b'a' } else { b'A' };
            let mut rest = number;
            let mut letters = Vec::new();
            while rest > 0 {
                rest -= 1;
                letters.push(char::from(first + (rest % 26) as u8));
                rest /= 26;
            }
            letters.iter().rev().collect()
        }
        'i' | 'I' if (1..4000).contains(&number) => {
            const NUMERALS: [(u32, &str); 13] = [
                (1000, "m"),
                (900, "cm"),
                (500, "d"),
                (400, "cd"),
                (100, "c"),
                (90, "xc"),
                (50, "l"),
                (40, "xl"),
                (10, "x"),
                (9, "ix"),
                (5, "v"),
                (4, "iv"),
                (1, "i"),
            ];
            let mut rest = number;
            let mut numeral = String::new();
            for (value, letters) in NUMERALS {
                while rest >= value {
                    numeral.push_str(letters);
                    rest -= value;
                }
            }
            if kind == 'I' {
                numeral.to_ascii_uppercase()
            } else {
                numeral
            }
        }
        _ => number.to_string(),
    }
}

/// The style a browser gives an element before any of its own.
fn set_element_style(name: &str, span: &mut Span) {
    let run = &mut span.run;
    match name {
        "b" | "strong" | "th" => run.bold = true,
        "i" | "em" | "cite" | "var" | "dfn" => run.italic = true,
        "u" | "ins" => span.underline = true,
        "s" | "strike" | "del" => span.line_through = true,
        // A link is in the browser's link blue unless its own style colours it.
        "a" => {
            run.fill = Paint::solid("#0000EE");
            span.underline = true;
        }
        "mark" => {
            span.highlight = Some("#FFFF00".to_owned());
            run.fill = Paint::solid("#000000");
        }
        // Smaller text, raised or lowered.
        "sup" | "sub" => {
            let size = run.font_size;
            run.font_size = size / 1.2;
            run.baseline_shift += if name == "sup" {
                size / 3.0 + 1.0
            } else {
                -(size / 5.0 + 1.0)
            };
        }
        // Headings are bold, at a browser's size for their level.
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            run.font_size *= match name {
                "h1" => 2.0,
                "h2" => 1.5,
                "h3" => 1.17,
                "h4" => 1.0,
                "h5" => 0.83,
                _ => 0.67,
            };
            run.bold = true;
        }
        // `<small>` and `<big>` are a browser's `smaller` and `larger`, a
        // step of 1.2 each way; `<code>` and `<tt>` are in its monospace font.
        "small" => run.font_size /= 1.2,
        "big" => run.font_size *= 1.2,
        "code" | "tt" | "kbd" | "samp" => run.font_family = "monospace".to_owned(),
        "pre" => {
            run.font_family = "monospace".to_owned();
            span.nowrap = true;
        }
        _ => {}
    }
    // Nested headings and `<big>`s multiply.
    span.run.font_size = label_font_size(span.run.font_size);
}

/// Reads an html label into blocks of styled text.
///
/// A tag it does not know keeps its text and loses its markup: the words are
/// all there and no tag ever reaches the SVG as literal text.
pub(super) fn html_label(text: &str, base: &Span) -> Markup {
    html_label_in(text, base, 0)
}

/// Reads the html of a label, or of a cell with `tables` tables round it.
pub(super) fn html_label_in(text: &str, base: &Span, tables: usize) -> Markup {
    let mut reader = Reader::new(base);
    let table_ends = table_ends(text);
    // A table that does not parse is read as lines, and so is all it holds.
    let mut lines_until = 0usize;
    let mut rest = text;
    while let Some(index) = rest.find(['<', '&']) {
        reader.text(&rest[..index]);
        rest = &rest[index..];
        if let Some(body) = rest.strip_prefix('&') {
            let length = body
                .char_indices()
                .find(|&(index, character)| {
                    index >= 32 || matches!(character, ';' | '<' | '&') || character.is_whitespace()
                })
                .map_or(body.len(), |(index, _)| index);
            let entity = &body[..length];
            rest = &body[length..];
            // A label that already went through XML unescaping can hold a
            // bare ampersand, which is text and not the start of a reference.
            let decoded = if let Some(after) = rest.strip_prefix(';') {
                rest = after;
                if entity.is_empty() {
                    "&;".to_owned()
                } else {
                    decode_entity(entity)
                }
            } else {
                decode_unterminated_entity(entity)
            };
            reader.text(&decoded);
        } else if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
        } else if rest[1..]
            .starts_with(|next: char| next.is_ascii_alphabetic() || "/!?".contains(next))
        {
            let end = rest.find('>').unwrap_or(rest.len());
            let tag = &rest[1..end];
            rest = rest.get(end + 1..).unwrap_or("");
            if let Some(name) = tag.strip_prefix('/') {
                match tag_name(name).as_str() {
                    // A browser reads a stray `</br>` as a line break.
                    "br" => reader.end_line(true),
                    name => reader.close(name),
                }
                continue;
            }
            let name = tag_name(tag);
            if matches!(name.as_str(), "style" | "script" | "title") {
                let end = rest
                    .match_indices("</")
                    .map(|(index, _)| index)
                    .find(|index| {
                        rest.get(index + 2..index + 2 + name.len())
                            .is_some_and(|found| found.eq_ignore_ascii_case(&name))
                    });
                rest = end.map_or("", |end| &rest[end..]);
            } else if name == "table"
                && tables < MAX_TABLE_DEPTH
                && text.len() - rest.len() > lines_until
                && let Some(end) = table_ends.get(&(text.len() - rest.len()))
            {
                let held = end - (text.len() - rest.len());
                match parse_table(tag, &rest[..held], &reader.context.span, tables) {
                    Some(table) => {
                        reader.end_line(false);
                        reader.close_paragraph();
                        reader.push(Content::Table(Box::new(table)));
                        reader.ends_in_feed = false;
                        let closing = rest[held..]
                            .find('>')
                            .map_or(rest.len(), |close| held + close + 1);
                        rest = &rest[closing..];
                    }
                    None => {
                        lines_until = *end;
                        reader.open(tag);
                    }
                }
            } else if !tag.starts_with(['!', '?']) {
                reader.open(tag);
            }
        } else {
            // A `<` before anything else is a less-than sign.
            reader.character('<');
            rest = &rest[1..];
        }
    }
    reader.text(rest);
    reader.ends_in_feed &= tables == 0;
    reader.finish()
}

/// Reads a label that is not html. Its white space runs together like that of
/// html, in SVG text as in the browser's.
pub(super) fn plain_label(text: &str, base: &Span) -> Markup {
    let mut reader = Reader::new(base);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    reader.text(&text);
    reader.finish()
}

pub(super) fn tag_name(tag: &str) -> String {
    tag.trim_start_matches('/')
        .split(|character: char| character.is_whitespace() || character == '/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// The declarations of a tag's `style` attribute, names in lower case.
fn css_declarations(attributes: &[(String, String)]) -> Vec<(String, String)> {
    attributes
        .iter()
        .filter(|(name, _)| name == "style")
        .flat_map(|(_, value)| value.split(';'))
        .filter_map(|declaration| declaration.split_once(':'))
        .map(|(name, value)| {
            let value = value.trim();
            let value = value.strip_suffix("!important").unwrap_or(value).trim_end();
            (name.trim().to_ascii_lowercase(), value.to_owned())
        })
        .collect()
}

/// The value of a CSS property in a tag's `style` attribute, in lower case.
pub(super) fn css_property(attributes: &[(String, String)], property: &str) -> Option<String> {
    css_declarations(attributes)
        .into_iter()
        .rfind(|(name, _)| name == property)
        .map(|(_, value)| value.to_ascii_lowercase())
}

pub(super) fn attribute_value<'a>(
    attributes: &'a [(String, String)],
    name: &str,
) -> Option<&'a str> {
    attributes
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.trim())
}

/// A CSS length in pixels; `em` and `%` are of `size`.
pub(super) fn css_length(value: &str, size: f64) -> Option<f64> {
    let value = value.trim();
    let split = value
        .find(|character: char| character.is_ascii_alphabetic() || character == '%')
        .unwrap_or(value.len());
    let number = value[..split].trim().parse::<f64>().ok()?;
    let length = match value[split..].trim().to_ascii_lowercase().as_str() {
        "px" => number,
        "pt" => number * 4.0 / 3.0,
        "pc" => number * 16.0,
        "in" => number * 96.0,
        "cm" => number * 96.0 / 2.54,
        "mm" => number * 96.0 / 25.4,
        "em" => number * size,
        "ex" => number * size / 2.0,
        "%" => number * size / 100.0,
        "rem" => number * 16.0,
        "" if number == 0.0 => 0.0,
        _ => return None,
    };
    (length.is_finite() && length.abs() < 1.0e6).then_some(length)
}

/// Reads `margin` or `padding` and its four longhands over `sides`, which run
/// clockwise from the top.
fn css_sides(attributes: &[(String, String)], property: &str, size: f64, sides: &mut [f64; 4]) {
    for (name, value) in css_declarations(attributes) {
        if name == property {
            let values: Vec<f64> = value
                .split_whitespace()
                .map(|value| css_length(value, size).unwrap_or(0.0))
                .collect();
            *sides = match values[..] {
                [all] => [all; 4],
                [ends, across] => [ends, across, ends, across],
                [top, across, bottom] => [top, across, bottom, across],
                [top, right, bottom, left] => [top, right, bottom, left],
                _ => continue,
            };
            continue;
        }
        let side = name.strip_prefix(property).and_then(|side| {
            ["-top", "-right", "-bottom", "-left"]
                .iter()
                .position(|name| *name == side)
        });
        if let Some(side) = side {
            sides[side] = css_length(&value, size).unwrap_or(0.0);
        }
    }
}

/// The line a tag's `style` draws round its element, on every side alike.
pub(super) fn css_border(attributes: &[(String, String)], span: &Span) -> Option<Border> {
    border_line(&css_property(attributes, "border")?, span)
}

/// The lines a tag's `style` draws at the top, right, bottom and left of its
/// element: those of `border`, and in their place `border-top` and the like. A
/// side the style leaves out is `None`, and one it switches off has no width.
pub(super) fn css_borders(attributes: &[(String, String)], span: &Span) -> [Option<Border>; 4] {
    let line = |value: &str| {
        border_line(value, span).unwrap_or(Border {
            width: 0.0,
            color: "#000000".to_owned(),
        })
    };
    let all = css_property(attributes, "border").map(|value| line(&value));
    ["border-top", "border-right", "border-bottom", "border-left"].map(|side| {
        match css_property(attributes, side) {
            Some(value) => Some(line(&value)),
            None => all.clone(),
        }
    })
}

/// The line one value of `border` or `border-top` and the like describes.
fn border_line(value: &str, span: &Span) -> Option<Border> {
    let mut border = Border {
        width: 3.0,
        color: match &span.run.fill {
            Paint::Solid { color, .. } => color.clone(),
            _ => "#000000".to_owned(),
        },
    };
    let mut drawn = false;
    // A colour function may hold spaces; a style and a width do not.
    let mut color = Vec::new();
    for part in value.split_whitespace() {
        match part {
            "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset" => {
                drawn = true;
            }
            "none" | "hidden" => return None,
            "thin" => border.width = 1.0,
            "medium" => border.width = 3.0,
            "thick" => border.width = 5.0,
            _ => match css_length(part, span.run.font_size) {
                Some(width) => border.width = width.clamp(0.0, 100.0),
                None => color.push(part),
            },
        }
    }
    if !color.is_empty() {
        border.color = parse_color(&color.join(" "))?;
    }
    (drawn && border.width > 0.0).then_some(border)
}

/// The `text-align` a tag's `style` (or old `align` attribute) sets.
fn text_align(tag: &str) -> Option<String> {
    let attributes = html_attributes(tag);
    css_property(&attributes, "text-align")
        .or_else(|| attribute_value(&attributes, "align").map(str::to_ascii_lowercase))
        .filter(|value| {
            matches!(
                value.as_str(),
                "left" | "right" | "center" | "justify" | "start" | "end"
            )
        })
}

/// A CSS `font-size`: a length, or one of the named sizes.
fn css_font_size(value: &str, parent: f64) -> Option<f64> {
    let named = match value.to_ascii_lowercase().as_str() {
        "xx-small" => 9.0,
        "x-small" => 10.0,
        "small" => 13.0,
        "medium" => 16.0,
        "large" => 18.0,
        "x-large" => 24.0,
        "xx-large" => 32.0,
        "xxx-large" => 48.0,
        "smaller" => parent / 1.2,
        "larger" => parent * 1.2,
        _ => return css_length(value, parent).filter(|size| *size > 0.0),
    };
    Some(named)
}

/// The font family a label asks for, with draw.io's own fallbacks.
fn css_font_family(value: &str) -> Option<String> {
    let first = value.split(',').next()?.trim().trim_matches(['\'', '"']);
    (!first.is_empty()).then(|| font_family(&Style::parse(&format!("fontFamily={first}"))))
}

/// Applies what a tag's own attributes say about its text.
pub(super) fn apply_inline_style(tag: &str, span: &mut Span) {
    let attributes = html_attributes(tag);
    if tag_name(tag) == "font" {
        if let Some(color) = attribute_value(&attributes, "color").and_then(parse_color) {
            span.run.fill = Paint::solid(color);
        }
        if let Some(family) = attribute_value(&attributes, "face").and_then(css_font_family) {
            span.run.font_family = family;
        }
        // HTML font sizes are seven steps, not points.
        if let Some(size) = attribute_value(&attributes, "size") {
            const STEPS: [f64; 7] = [10.0, 13.0, 16.0, 18.0, 24.0, 32.0, 48.0];
            if let Ok(step) = size.parse::<i32>() {
                let step = if size.starts_with(['+', '-']) {
                    step.saturating_add(3)
                } else {
                    step
                };
                span.run.font_size = STEPS[(step.clamp(1, 7) - 1) as usize];
            }
        }
    }
    let parent_size = span.run.font_size;
    let declarations = css_declarations(&attributes);
    // Every length in `em` is of the element's own size, so that comes first.
    for (_, value) in declarations.iter().filter(|(name, _)| name == "font-size") {
        if let Some(size) = css_font_size(value, parent_size) {
            span.run.font_size = label_font_size(size);
        }
    }
    for (property, value) in declarations {
        let run = &mut span.run;
        match property.as_str() {
            "color" => {
                if let Some(color) = parse_color(&value) {
                    run.fill = Paint::solid(color);
                }
            }
            "background-color" | "background" => span.highlight = parse_color(&value),
            "font-family" => {
                if let Some(family) = css_font_family(&value) {
                    run.font_family = family;
                }
            }
            "font-weight" => {
                run.bold = match value.as_str() {
                    "bold" | "bolder" => true,
                    "inherit" => run.bold,
                    // A browser sets a weight Helvetica lacks in the nearest
                    // it has: bold from 600.
                    weight => weight.parse::<f64>().is_ok_and(|weight| weight >= 600.0),
                };
            }
            "font-style" => match value.as_str() {
                "italic" | "oblique" => run.italic = true,
                "normal" | "initial" => run.italic = false,
                _ => {}
            },
            // An inner element cannot take away a line drawn by an outer one.
            "text-decoration" | "text-decoration-line" => {
                if value == "none" && tag_name(tag) == "a" {
                    span.underline = false;
                }
                span.underline |= value.contains("underline");
                span.line_through |= value.contains("line-through");
            }
            "white-space" => span.nowrap = matches!(value.as_str(), "nowrap" | "pre"),
            "line-height" => {
                span.leading = match value.parse::<f64>() {
                    Ok(factor) if factor >= 0.0 => Leading::Times(factor.min(100.0)),
                    _ => match css_length(&value, run.font_size) {
                        Some(height) if height >= 0.0 => Leading::Pixels(height),
                        _ if value == "normal" => Leading::Times(1.15),
                        _ => continue,
                    },
                };
            }
            _ => {}
        }
    }
}

/// Undoes the references a browser writes for the quotes round a font name in
/// an attribute.
fn unquote(value: &str) -> String {
    if !value.contains('&') {
        return value.to_owned();
    }
    value
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub(super) fn html_attributes(tag: &str) -> Vec<(String, String)> {
    let mut attributes = Vec::new();
    let mut characters = tag.chars().peekable();
    // Skip the element name.
    while characters
        .peek()
        .is_some_and(|character| !character.is_whitespace())
    {
        characters.next();
    }
    loop {
        while characters
            .peek()
            .is_some_and(|character| character.is_whitespace())
        {
            characters.next();
        }
        let mut name = String::new();
        while let Some(&character) = characters.peek() {
            if character == '=' || character.is_whitespace() {
                break;
            }
            name.push(character);
            characters.next();
        }
        if name.is_empty() {
            break;
        }
        if characters.peek() != Some(&'=') {
            let name = name.trim_matches('/').to_ascii_lowercase();
            if !name.is_empty() {
                attributes.push((name, String::new()));
            }
            continue;
        }
        characters.next();
        let mut value = String::new();
        match characters.peek().copied() {
            Some(quote @ ('"' | '\'')) => {
                characters.next();
                for character in characters.by_ref() {
                    if character == quote {
                        break;
                    }
                    value.push(character);
                }
            }
            _ => {
                while let Some(&character) = characters.peek() {
                    if character.is_whitespace() {
                        break;
                    }
                    value.push(character);
                    characters.next();
                }
            }
        }
        attributes.push((name.trim_matches('/').to_ascii_lowercase(), unquote(&value)));
    }
    attributes
}

fn decode_entity(entity: &str) -> String {
    if let Some(character) = named_entity(entity) {
        return character.to_string();
    }
    match entity.to_ascii_lowercase().as_str() {
        "amp" => return "&".into(),
        "lt" => return "<".into(),
        "gt" => return ">".into(),
        "quot" => return "\"".into(),
        "apos" | "#39" => return "'".into(),
        "nbsp" | "#160" => return "\u{a0}".into(),
        _ => {}
    }
    if let Some((character, "")) = numeric_entity(entity) {
        return character.to_string();
    }
    // A browser reads the longest legacy name at the start of an unknown one,
    // so `&copyright;` is `©right;`.
    match legacy_prefix(entity) {
        Some((character, rest)) => format!("{character}{rest};"),
        None => format!("&{entity};"),
    }
}

/// A reference with no semicolon, read as a browser reads one: a numeric
/// reference still counts, and so does one of the HTML 4 Latin-1 names and the
/// four markup escapes, but no other name. `&copy 2026` is `© 2026`, while
/// `&rarr next` stays as it is.
fn decode_unterminated_entity(entity: &str) -> String {
    if let Some((character, rest)) = numeric_entity(entity) {
        return format!("{character}{rest}");
    }
    match legacy_prefix(entity) {
        Some((character, rest)) => format!("{character}{rest}"),
        None => format!("&{entity}"),
    }
}

/// `#169` or `#x2192`, with whatever follows the digits.
fn numeric_entity(entity: &str) -> Option<(char, &str)> {
    let digits = entity.strip_prefix('#')?;
    let (radix, digits) = match digits.strip_prefix(['x', 'X']) {
        Some(hex) => (16, hex),
        None => (10, digits),
    };
    let end = digits
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(digits.len());
    let value = u32::from_str_radix(&digits[..end], radix).ok()?;
    Some((char::from_u32(value).unwrap_or('\u{fffd}'), &digits[end..]))
}

/// The HTML 4 Latin-1 names, U+00A0 to U+00FF in order. A browser accepts
/// these, and only these and the markup escapes, without a semicolon.
const LATIN1_ENTITIES: [&str; 96] = [
    "nbsp", "iexcl", "cent", "pound", "curren", "yen", "brvbar", "sect", "uml", "copy", "ordf",
    "laquo", "not", "shy", "reg", "macr", "deg", "plusmn", "sup2", "sup3", "acute", "micro",
    "para", "middot", "cedil", "sup1", "ordm", "raquo", "frac14", "frac12", "frac34", "iquest",
    "Agrave", "Aacute", "Acirc", "Atilde", "Auml", "Aring", "AElig", "Ccedil", "Egrave", "Eacute",
    "Ecirc", "Euml", "Igrave", "Iacute", "Icirc", "Iuml", "ETH", "Ntilde", "Ograve", "Oacute",
    "Ocirc", "Otilde", "Ouml", "times", "Oslash", "Ugrave", "Uacute", "Ucirc", "Uuml", "Yacute",
    "THORN", "szlig", "agrave", "aacute", "acirc", "atilde", "auml", "aring", "aelig", "ccedil",
    "egrave", "eacute", "ecirc", "euml", "igrave", "iacute", "icirc", "iuml", "eth", "ntilde",
    "ograve", "oacute", "ocirc", "otilde", "ouml", "divide", "oslash", "ugrave", "uacute", "ucirc",
    "uuml", "yacute", "thorn", "yuml",
];

/// The longest legacy name at the start of `entity`, and what follows it.
fn legacy_prefix(entity: &str) -> Option<(char, &str)> {
    let escapes = [
        ("amp", '&'),
        ("AMP", '&'),
        ("lt", '<'),
        ("LT", '<'),
        ("gt", '>'),
        ("GT", '>'),
        ("quot", '"'),
        ("QUOT", '"'),
        ("COPY", '\u{a9}'),
        ("REG", '\u{ae}'),
    ];
    LATIN1_ENTITIES
        .iter()
        .enumerate()
        .filter_map(|(index, name)| {
            char::from_u32(0xa0 + index as u32).map(|character| (*name, character))
        })
        .chain(escapes)
        .filter(|(name, _)| entity.starts_with(name))
        .max_by_key(|(name, _)| name.len())
        .map(|(name, character)| (character, &entity[name.len()..]))
}

/// The HTML named character references a label is likely to hold, by their
/// case-sensitive names.
pub(crate) fn named_entity(name: &str) -> Option<char> {
    const GREEK_UPPER: [&str; 25] = [
        "Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta", "Eta", "Theta", "Iota", "Kappa",
        "Lambda", "Mu", "Nu", "Xi", "Omicron", "Pi", "Rho", "", "Sigma", "Tau", "Upsilon", "Phi",
        "Chi", "Psi", "Omega",
    ];
    const GREEK_LOWER: [&str; 25] = [
        "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa",
        "lambda", "mu", "nu", "xi", "omicron", "pi", "rho", "sigmaf", "sigma", "tau", "upsilon",
        "phi", "chi", "psi", "omega",
    ];
    if let Some(index) = LATIN1_ENTITIES.iter().position(|entity| *entity == name) {
        return char::from_u32(0xa0 + index as u32);
    }
    for (table, start) in [(GREEK_UPPER, 0x391), (GREEK_LOWER, 0x3b1)] {
        if let Some(index) = table
            .iter()
            .position(|entity| !entity.is_empty() && *entity == name)
        {
            return char::from_u32(start + index as u32);
        }
    }
    let code = match name {
        "OElig" => 0x152,
        "oelig" => 0x153,
        "Scaron" => 0x160,
        "scaron" => 0x161,
        "Yuml" => 0x178,
        "fnof" => 0x192,
        "circ" => 0x2c6,
        "tilde" => 0x2dc,
        "thetasym" => 0x3d1,
        "upsih" => 0x3d2,
        "piv" => 0x3d6,
        "ensp" => 0x2002,
        "emsp" => 0x2003,
        "thinsp" => 0x2009,
        "zwnj" => 0x200c,
        "zwj" => 0x200d,
        "lrm" => 0x200e,
        "rlm" => 0x200f,
        "ndash" => 0x2013,
        "mdash" => 0x2014,
        "lsquo" => 0x2018,
        "rsquo" => 0x2019,
        "sbquo" => 0x201a,
        "ldquo" => 0x201c,
        "rdquo" => 0x201d,
        "bdquo" => 0x201e,
        "dagger" => 0x2020,
        "Dagger" => 0x2021,
        "bull" => 0x2022,
        "hellip" => 0x2026,
        "permil" => 0x2030,
        "prime" => 0x2032,
        "Prime" => 0x2033,
        "lsaquo" => 0x2039,
        "rsaquo" => 0x203a,
        "oline" => 0x203e,
        "frasl" => 0x2044,
        "euro" => 0x20ac,
        "image" => 0x2111,
        "weierp" => 0x2118,
        "real" => 0x211c,
        "trade" | "TRADE" => 0x2122,
        "alefsym" => 0x2135,
        "larr" => 0x2190,
        "uarr" => 0x2191,
        "rarr" => 0x2192,
        "darr" => 0x2193,
        "harr" => 0x2194,
        "crarr" => 0x21b5,
        "lArr" => 0x21d0,
        "uArr" => 0x21d1,
        "rArr" => 0x21d2,
        "dArr" => 0x21d3,
        "hArr" => 0x21d4,
        "forall" => 0x2200,
        "part" => 0x2202,
        "exist" => 0x2203,
        "empty" => 0x2205,
        "nabla" => 0x2207,
        "isin" => 0x2208,
        "notin" => 0x2209,
        "ni" => 0x220b,
        "prod" => 0x220f,
        "sum" => 0x2211,
        "minus" => 0x2212,
        "lowast" => 0x2217,
        "radic" => 0x221a,
        "prop" => 0x221d,
        "infin" => 0x221e,
        "ang" => 0x2220,
        "and" => 0x2227,
        "or" => 0x2228,
        "cap" => 0x2229,
        "cup" => 0x222a,
        "int" => 0x222b,
        "there4" => 0x2234,
        "sim" => 0x223c,
        "cong" => 0x2245,
        "asymp" => 0x2248,
        "ne" => 0x2260,
        "equiv" => 0x2261,
        "le" => 0x2264,
        "ge" => 0x2265,
        "sub" => 0x2282,
        "sup" => 0x2283,
        "nsub" => 0x2284,
        "sube" => 0x2286,
        "supe" => 0x2287,
        "oplus" => 0x2295,
        "otimes" => 0x2297,
        "perp" => 0x22a5,
        "sdot" => 0x22c5,
        "lceil" => 0x2308,
        "rceil" => 0x2309,
        "lfloor" => 0x230a,
        "rfloor" => 0x230b,
        "lang" => 0x27e8,
        "rang" => 0x27e9,
        "loz" => 0x25ca,
        "spades" => 0x2660,
        "clubs" => 0x2663,
        "hearts" => 0x2665,
        "diams" => 0x2666,
        "check" | "checkmark" => 0x2713,
        "cross" => 0x2717,
        "starf" => 0x2605,
        "star" => 0x2606,
        "percnt" => 0x25,
        "excl" => 0x21,
        "num" => 0x23,
        "dollar" => 0x24,
        "lpar" => 0x28,
        "rpar" => 0x29,
        "ast" => 0x2a,
        "plus" => 0x2b,
        "comma" => 0x2c,
        "period" => 0x2e,
        "sol" => 0x2f,
        "colon" => 0x3a,
        "semi" => 0x3b,
        "equals" => 0x3d,
        "quest" => 0x3f,
        "commat" => 0x40,
        "lsqb" | "lbrack" => 0x5b,
        "bsol" => 0x5c,
        "rsqb" | "rbrack" => 0x5d,
        "Hat" => 0x5e,
        "lowbar" => 0x5f,
        "grave" => 0x60,
        "lcub" | "lbrace" => 0x7b,
        "verbar" | "vert" => 0x7c,
        "rcub" | "rbrace" => 0x7d,
        _ => return None,
    };
    char::from_u32(code)
}
