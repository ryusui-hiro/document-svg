//! Fonts, control codes and line breaking of DXF text.
//!
//! AutoCAD measures text by the height of its capital letters, not by the
//! em, and sets it in shape fonts (`txt.shx`) no other program has. The
//! letters are drawn in a font that viewers do have, at the size that gives
//! capitals the same height, and each run is told how wide AutoCAD sets it.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use encoding_rs::SHIFT_JIS;

use crate::cad::dxf::curve::Subpath;
use crate::cad::dxf::geometry::{BBox, parse_cad_float};
use crate::cad::dxf::plot_style::{full_color, numbered_color};
use crate::cad::dxf::shape_file::{Glyph, ShapeFile};
use crate::cad::dxf::types::{DxfDocument, TextStyle};
use crate::ooxml::font_metrics::{FontMetrics, is_east_asian, with_fallback};
use crate::ooxml::text_advance_factor;

/// From one baseline to the next, against the height of the capitals.
const LINE_DISTANCE: f64 = 5.0 / 3.0;
/// The height of a capital letter against the font size, where the font is
/// not known: that of Arial.
const CAPITAL_HEIGHT: f64 = 0.716;
/// The size of the Japanese, Chinese and Korean characters of a shape font
/// against the height of its capitals: they fill about the same height.
const BIG_FONT_SIZE: f64 = 1.05;
const MAX_CHARACTERS: usize = 200_000;

/// The advances of the shape fonts drawn with a single stroke, against the
/// height of a capital, from a space to `~`: those of the Hershey simplex
/// letters that `simplex.shx` and `romans.shx` copy, in 21sts.
const SIMPLEX: [u8; 95] = [
    16, 10, 16, 21, 20, 24, 26, 10, 14, 14, 16, 26, 10, 26, 10, 22, 20, 20, 20, 20, 20, 20, 20, 20,
    20, 20, 10, 10, 24, 26, 24, 18, 27, 18, 21, 21, 21, 19, 18, 21, 22, 8, 16, 21, 17, 24, 22, 22,
    21, 22, 21, 20, 16, 22, 18, 24, 20, 18, 20, 14, 14, 14, 16, 16, 10, 19, 19, 18, 19, 18, 12, 19,
    19, 8, 10, 17, 8, 30, 19, 19, 19, 19, 13, 17, 12, 19, 16, 22, 17, 16, 17, 14, 8, 14, 24,
];

/// The advance of a character of `txt.shx`, as AutoCAD plots it.
fn plain_shape_advance(character: char) -> f64 {
    match character {
        'I' | '1' | 'j' => 2.0 / 3.0,
        '0' => 5.0 / 6.0,
        'l' | '.' | ',' | ':' | ';' | '\'' | '|' | '!' | '`' => 0.5,
        'i' => 1.0 / 3.0,
        _ => 1.0,
    }
}

#[derive(Clone, Copy)]
enum Widths {
    /// `txt.shx` and the fonts made like it.
    PlainShape,
    /// `simplex.shx`, `romans.shx` and the other shape fonts.
    Shape,
    /// A TrueType font whose widths are known.
    Known(FontMetrics),
    /// Any other font: the widths are estimates.
    Estimated,
}

/// The font a text is drawn in.
#[derive(Clone)]
pub(super) struct Font {
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    /// The height of a capital against the font size.
    capital_height: f64,
    widths: Widths,
    /// How much wider than usual the text style sets its letters.
    pub width_factor: f64,
    /// The shape files that draw the letters, where they were found.
    letters: Option<Arc<ShapeFile>>,
    big_letters: Option<Arc<ShapeFile>>,
    code_page: Option<&'static encoding_rs::Encoding>,
}

impl Font {
    fn shape(file: &str) -> Self {
        let stem = file_stem(file);
        Self {
            family: "sans-serif, Arial, 'Hiragino Sans'".into(),
            bold: false,
            italic: stem.starts_with("italic"),
            capital_height: CAPITAL_HEIGHT,
            widths: if matches!(stem.as_str(), "" | "txt" | "monotxt") {
                Widths::PlainShape
            } else {
                Widths::Shape
            },
            width_factor: 1.0,
            letters: None,
            big_letters: None,
            code_page: None,
        }
    }

    fn true_type(family: &str, bold: bool, italic: bool) -> Self {
        let stack = with_fallback(family);
        let stack = if stack.contains(',') {
            stack
        } else {
            format!("{stack}, sans-serif")
        };
        let known = matches!(
            plain_family(family).as_str(),
            "arial"
                | "timesnewroman"
                | "calibri"
                | "cambria"
                | "couriernew"
                | "msgothic"
                | "msmincho"
                | "mspgothic"
                | "mspmincho"
                | "msuigothic"
                | "meiryo"
                | "msゴシック"
                | "ms明朝"
                | "mspゴシック"
                | "msp明朝"
                | "メイリオ"
        );
        Self {
            widths: if known {
                Widths::Known(FontMetrics::of(family).bold(bold))
            } else {
                Widths::Estimated
            },
            capital_height: capital_height(family),
            family: stack,
            bold,
            italic,
            width_factor: 1.0,
            letters: None,
            big_letters: None,
            code_page: None,
        }
    }

    /// A character as its shape file draws it, and the size of its units at
    /// text height 1.
    fn glyph(&self, character: char) -> Option<(Glyph, f64)> {
        let (file, glyph) = if self.is_of_big_font(character) {
            let file = self.big_letters.as_deref()?;
            let mut buffer = [0; 4];
            let text = character.encode_utf8(&mut buffer);
            let glyph = [self.code_page.unwrap_or(SHIFT_JIS), SHIFT_JIS]
                .into_iter()
                .find_map(|code_page| {
                    let (bytes, _, failed) = code_page.encode(text);
                    match (&*bytes, failed) {
                        ([lead, trail], false) => file.glyph(u16::from_be_bytes([*lead, *trail])),
                        _ => None,
                    }
                })?;
            (file, glyph)
        } else {
            let file = self.letters.as_deref()?;
            (file, file.letter(character)?)
        };
        Some((glyph, 1.0 / file.capitals()))
    }

    fn is_shape(&self) -> bool {
        matches!(self.widths, Widths::PlainShape | Widths::Shape)
    }

    /// Whether this character comes from the big font of a shape font. The
    /// degree and plus-minus signs are the shape font's own.
    fn is_of_big_font(&self, character: char) -> bool {
        self.is_shape() && character >= '\u{1100}' && is_east_asian(character)
    }

    pub(super) fn capital_height(&self) -> f64 {
        self.capital_height
    }

    /// The font size at which this character has the text height 1.
    fn size_of(&self, character: char) -> f64 {
        if self.is_of_big_font(character) {
            BIG_FONT_SIZE
        } else {
            1.0 / self.capital_height
        }
    }

    /// The advance of a character at text height 1.
    fn advance(&self, character: char) -> f64 {
        let general = text_advance_factor(character);
        if general <= 0.0 {
            return 0.0;
        }
        if let Some((glyph, unit)) = self.glyph(character) {
            return glyph.advance * unit;
        }
        match self.widths {
            Widths::PlainShape | Widths::Shape if self.is_of_big_font(character) => {
                BIG_FONT_SIZE * general
            }
            Widths::PlainShape => plain_shape_advance(character),
            Widths::Shape => (character as usize)
                .checked_sub(0x20)
                .and_then(|index| SIMPLEX.get(index))
                .map_or(20.0 / 21.0, |width| f64::from(*width) / 21.0),
            Widths::Known(metrics) => metrics.advance(character) / self.capital_height,
            Widths::Estimated => general / self.capital_height,
        }
    }

    /// The blank a character of a shape font ends with. AutoCAD does not
    /// count that of the last letter when it centers a line.
    fn trailing_blank(&self, character: char) -> f64 {
        if let Some((glyph, unit)) = self.glyph(character) {
            let mut bbox = BBox::new();
            for path in &glyph.paths {
                path.add_to(&mut bbox);
            }
            return if bbox.is_valid() {
                ((glyph.advance - bbox.max_x) * unit).max(0.0)
            } else {
                0.0
            };
        }
        match self.widths {
            Widths::PlainShape => 1.0 / 3.0,
            Widths::Shape => 0.2,
            _ => 0.0,
        }
    }

    /// Whether the widths are AutoCAD's rather than estimates.
    fn is_measured(&self) -> bool {
        !matches!(self.widths, Widths::Estimated)
    }
}

fn plain_family(name: &str) -> String {
    name.chars()
        .filter(|character| !character.is_whitespace())
        .map(|character| match character {
            '\u{ff01}'..='\u{ff5e}' => {
                char::from_u32(u32::from(character) - 0xfee0).unwrap_or(character)
            }
            _ => character,
        })
        .collect::<String>()
        .to_lowercase()
}

/// The height of the capitals of a TrueType font against its size.
fn capital_height(family: &str) -> f64 {
    let name = plain_family(family);
    match name.as_str() {
        "timesnewroman" => 0.662,
        "calibri" => 0.632,
        "cambria" => 0.667,
        "couriernew" => 0.571,
        "verdana" | "tahoma" => 0.727,
        "segoeui" | "consolas" => 0.7,
        "simsun" | "nsimsun" | "simhei" => 0.68,
        _ if name.starts_with("ms") => 0.68,
        _ => CAPITAL_HEIGHT,
    }
}

pub(super) fn file_stem(file: &str) -> String {
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file).trim();
    let name = name.to_ascii_lowercase();
    name.rsplit_once('.')
        .map_or(name.clone(), |(stem, _)| stem.to_owned())
}

/// The family, bold and italic of the TrueType files Windows installs.
fn installed_family(stem: &str) -> Option<(&'static str, bool, bool)> {
    Some(match stem {
        "arial" => ("Arial", false, false),
        "arialbd" => ("Arial", true, false),
        "ariali" => ("Arial", false, true),
        "arialbi" => ("Arial", true, true),
        "arialn" | "arialnb" => ("Arial Narrow", stem == "arialnb", false),
        "times" => ("Times New Roman", false, false),
        "timesbd" => ("Times New Roman", true, false),
        "timesi" => ("Times New Roman", false, true),
        "timesbi" => ("Times New Roman", true, true),
        "cour" => ("Courier New", false, false),
        "courbd" => ("Courier New", true, false),
        "calibri" => ("Calibri", false, false),
        "calibrib" => ("Calibri", true, false),
        "calibrii" => ("Calibri", false, true),
        "verdana" => ("Verdana", false, false),
        "verdanab" => ("Verdana", true, false),
        "tahoma" => ("Tahoma", false, false),
        "tahomabd" => ("Tahoma", true, false),
        "segoeui" => ("Segoe UI", false, false),
        "msgothic" => ("MS Gothic", false, false),
        "msmincho" => ("MS Mincho", false, false),
        "meiryo" => ("Meiryo", false, false),
        "meiryob" => ("Meiryo", true, false),
        "yugothm" | "yugothr" | "yugothic" => ("Yu Gothic", false, false),
        "yugothb" => ("Yu Gothic", true, false),
        "yumin" => ("Yu Mincho", false, false),
        "simsun" => ("SimSun", false, false),
        "simhei" => ("SimHei", false, false),
        "msyh" => ("Microsoft YaHei", false, false),
        "msjh" => ("Microsoft JhengHei", false, false),
        "malgun" => ("Malgun Gothic", false, false),
        "gulim" => ("Gulim", false, false),
        _ => return None,
    })
}

/// The fonts of a drawing, and the shape fonts another font stands in for.
pub(super) struct Fonts<'a> {
    document: &'a DxfDocument,
    by_handle: HashMap<&'a str, &'a TextStyle>,
    known: HashMap<String, Font>,
    pub replaced: BTreeSet<String>,
}

impl<'a> Fonts<'a> {
    pub(super) fn new(document: &'a DxfDocument) -> Self {
        Self {
            document,
            by_handle: document
                .text_styles
                .values()
                .filter(|style| !style.handle.is_empty())
                .map(|style| (style.handle.as_str(), style))
                .collect(),
            known: HashMap::new(),
            replaced: BTreeSet::new(),
        }
    }

    /// The font of a text style, given by its name or its handle.
    pub(super) fn of_style(&mut self, name: &str) -> Font {
        let key = name.trim().to_ascii_uppercase();
        if let Some(font) = self.known.get(&key) {
            return font.clone();
        }
        let font = match self.style(name) {
            Some(style) => {
                let mut font = self.of_file(&style.font, &style.family, style.bold, style.italic);
                if font.is_shape() && !style.big_font.is_empty() && !self.is_found(&style.big_font)
                {
                    self.replaced.insert(shape_file_name(&style.big_font));
                }
                if font.is_shape() {
                    font.big_letters = self
                        .document
                        .shape_files
                        .get(&file_stem(&style.big_font))
                        .filter(|file| file.is_big_font())
                        .cloned();
                }
                font.width_factor = style.width_factor;
                font
            }
            None => self.shape(""),
        };
        self.known.insert(key, font.clone());
        font
    }

    fn of_file(&mut self, file: &str, family: &str, bold: bool, italic: bool) -> Font {
        if !family.is_empty() {
            return Font::true_type(family, bold, italic);
        }
        let lower = file.trim().to_ascii_lowercase();
        let stem = file_stem(file);
        if [".ttf", ".ttc", ".otf"]
            .iter()
            .any(|extension| lower.ends_with(extension))
        {
            return match installed_family(&stem) {
                Some((family, bold, italic)) => Font::true_type(family, bold, italic),
                None => Font::true_type(&stem, bold, italic),
            };
        }
        if !stem.is_empty() && !self.is_found(file) {
            self.replaced.insert(shape_file_name(file));
        }
        self.shape(file)
    }

    /// The outline of a numbered shape of the file of a style.
    pub(super) fn symbol(&self, style: &str, number: i32) -> Option<Vec<Subpath>> {
        let file = &self.style(style)?.font;
        let shapes = self.document.shape_files.get(&file_stem(file))?;
        let glyph = shapes.glyph(u16::try_from(number).ok()?)?;
        Some(glyph.paths)
    }

    fn style(&self, name: &str) -> Option<&'a TextStyle> {
        let key = name.trim().to_ascii_uppercase();
        self.document
            .text_styles
            .get(if key.is_empty() { "STANDARD" } else { &key })
            .or_else(|| self.by_handle.get(name.trim()).copied())
    }

    fn is_found(&self, file: &str) -> bool {
        self.document.shape_files.contains_key(&file_stem(file))
    }

    /// A shape font, with the file that draws it if it was found.
    fn shape(&self, file: &str) -> Font {
        let stem = file_stem(file);
        let stem = if stem.is_empty() { "txt" } else { &stem };
        Font {
            letters: self
                .document
                .shape_files
                .get(stem)
                .filter(|file| file.is_font() && !file.is_big_font())
                .cloned(),
            code_page: self.document.code_page,
            ..Font::shape(file)
        }
    }

    /// The font an inline `\f` or `\F` names: a TrueType family with its
    /// flags, or a shape file.
    fn of_code(&mut self, code: &str, is_shape: bool) -> Font {
        let mut parts = code.split('|');
        let name = parts.next().unwrap_or_default().trim();
        let (mut bold, mut italic) = (false, false);
        for part in parts {
            match part {
                "b1" => bold = true,
                "i1" => italic = true,
                _ => {}
            }
        }
        if is_shape || name.to_ascii_lowercase().ends_with(".shx") {
            let file = name.split(',').next().unwrap_or(name);
            self.of_file(file, "", false, false)
        } else {
            Font::true_type(name, bold, italic)
        }
    }
}

fn shape_file_name(file: &str) -> String {
    let stem = file_stem(file);
    format!("{stem}.shx")
}

/// Text of one look, as long as it can be drawn in one piece.
#[derive(Clone)]
pub(super) struct Run {
    pub text: String,
    pub font: Font,
    /// The font size, in drawing units.
    pub size: f64,
    /// The width AutoCAD gives it, where that is known.
    pub advance: Option<f64>,
    pub color: Option<String>,
    pub underline: bool,
    pub line_through: bool,
    /// How far its baseline is raised.
    pub shift: f64,
    /// The letters as the shape font draws them, from the start of the run
    /// on its baseline, in drawing units with y up.
    pub strokes: Option<Vec<Subpath>>,
}

/// A piece of a line, set at a place of its own.
pub(super) struct Piece {
    /// From the insertion point, to the right and up, in drawing units.
    pub x: f64,
    pub y: f64,
    /// Which part of the piece is at `x`: 0 its start, 1 its middle, 2 its end.
    pub anchor: u8,
    pub runs: Vec<Run>,
}

/// A text, broken into lines and placed.
#[derive(Default)]
pub(super) struct Layout {
    pub pieces: Vec<Piece>,
    /// What it covers: left, bottom, right, top.
    pub bounds: [f64; 4],
    pub malformed_stack: bool,
}

#[derive(Clone)]
struct Look {
    font: Font,
    /// Against the text height of the whole text.
    height: f64,
    width: f64,
    color: Option<String>,
    underline: bool,
    line_through: bool,
    shift: f64,
}

#[derive(Clone)]
enum Item {
    Letter(char, usize),
    /// Two short texts, one above the other, with the look they share.
    Stack(String, String, usize),
    Tab,
}

#[derive(Clone, Copy, Default)]
struct Indents {
    first: f64,
    left: f64,
    right: f64,
    /// 0 as the text, 1 left, 2 center, 3 right.
    align: u8,
}

struct Paragraph {
    items: Vec<Item>,
    indents: Indents,
    tabs: Vec<f64>,
}

/// Reads the four digits of a `\U+XXXX`, with the backslash consumed.
/// Malformed escapes are kept as they are, without eating what follows.
fn read_unicode_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<char> {
    let mut probe = chars.clone();
    if !matches!(probe.next(), Some('U' | 'u')) || probe.next()? != '+' {
        return None;
    }
    let value = read_hex(&mut probe)?;
    let ch = char::from_u32(value)?;
    // Disallow control characters and non-XML BMP code points in labels.
    if ch.is_control() || matches!(ch, '\u{fffe}' | '\u{ffff}') {
        return None;
    }
    *chars = probe;
    Some(ch)
}

/// Reads a `\M+nXXXX`, a character of the code page `n`, with the backslash
/// consumed: 1 is Japanese, 2 and 5 Chinese, 3 Korean.
fn read_code_page_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<char> {
    let mut probe = chars.clone();
    if !matches!(probe.next(), Some('M' | 'm')) || probe.next()? != '+' {
        return None;
    }
    let encoding = match probe.next()? {
        '1' => encoding_rs::SHIFT_JIS,
        '2' => encoding_rs::BIG5,
        '3' => encoding_rs::EUC_KR,
        '5' => encoding_rs::GBK,
        _ => return None,
    };
    let value = u16::try_from(read_hex(&mut probe)?).ok()?;
    let bytes = value.to_be_bytes();
    let bytes = if bytes[0] == 0 {
        &bytes[1..]
    } else {
        &bytes[..]
    };
    let (text, failed) = encoding.decode_without_bom_handling(bytes);
    let mut decoded = text.chars();
    let (Some(ch), None, false) = (decoded.next(), decoded.next(), failed) else {
        return None;
    };
    *chars = probe;
    (!ch.is_control()).then_some(ch)
}

fn read_hex(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<u32> {
    let mut value = 0u32;
    for _ in 0..4 {
        value = value * 16 + chars.next()?.to_digit(16)?;
    }
    Some(value)
}

/// What a `%%` code stands for, with both signs consumed.
enum Percent {
    Letter(char),
    Underline,
    LineThrough,
    Nothing,
    /// Not a code: the signs and the letter are text.
    Literal(Option<char>),
}

fn read_percent(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Percent {
    let Some(code) = chars.next() else {
        return Percent::Literal(None);
    };
    match code {
        'd' | 'D' => Percent::Letter('°'),
        'p' | 'P' => Percent::Letter('±'),
        'c' | 'C' => Percent::Letter('Ø'),
        'u' | 'U' => Percent::Underline,
        'k' | 'K' => Percent::LineThrough,
        'o' | 'O' => Percent::Nothing,
        '%' => Percent::Letter('%'),
        digit if digit.is_ascii_digit() => {
            let mut probe = chars.clone();
            let mut value = digit.to_digit(10).unwrap_or(0);
            for _ in 0..2 {
                let Some(next) = probe.next().and_then(|c| c.to_digit(10)) else {
                    return Percent::Literal(Some(digit));
                };
                value = value * 10 + next;
            }
            match char::from_u32(value).filter(|c| value < 256 && !c.is_control()) {
                Some(letter) => {
                    *chars = probe;
                    Percent::Letter(letter)
                }
                None => Percent::Literal(Some(digit)),
            }
        }
        other => Percent::Literal(Some(other)),
    }
}

/// The caret codes of control characters: a tab and the end of a line.
fn read_caret(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<char> {
    let letter = match chars.peek()? {
        'I' => '\t',
        'J' => '\n',
        'M' => '\r',
        ' ' => '^',
        _ => return None,
    };
    chars.next();
    Some(letter)
}

/// The symbols of the GDT shape font, which draws them in place of letters.
fn tolerance_symbol(character: char) -> char {
    match character {
        'a' => '∠',
        'b' => '⟂',
        'c' => '⏥',
        'd' => '⌓',
        'e' => '○',
        'f' => '∥',
        'g' => '⌭',
        'h' => '↗',
        'i' => '⌯',
        'j' => '⌖',
        'k' => '⌒',
        'l' => 'Ⓛ',
        'm' => 'Ⓜ',
        'n' => '⌀',
        'p' => 'Ⓟ',
        'r' => '◎',
        's' => 'Ⓢ',
        't' => '⌰',
        'u' => '⏤',
        'v' => '⌴',
        'w' => '⌵',
        'x' => '↧',
        other => other,
    }
}

/// Reads the operands of a `\S` stack, up to its semicolon.
fn read_stack(chars: &mut impl Iterator<Item = char>) -> Option<(String, char, String)> {
    let mut top = String::new();
    let mut bottom = String::new();
    let mut delimiter = None;
    while let Some(character) = chars.next() {
        let literal = match character {
            ';' => {
                let delimiter = delimiter?;
                return (!(top.trim().is_empty() && bottom.trim().is_empty()))
                    .then_some((top, delimiter, bottom));
            }
            // No ordinary formatting directives are valid inside a stack.
            // Stop on a new command or group boundary so malformed inputs
            // do not cause repeated scans of the remaining document.
            '{' | '}' | '\r' | '\n' => return None,
            '\\' => match chars.next()? {
                escaped @ (';' | '/' | '#' | '^' | '{' | '}' | '\\') => escaped,
                _ => return None,
            },
            separator @ ('/' | '#' | '^') if delimiter.is_none() => {
                delimiter = Some(separator);
                continue;
            }
            literal => literal,
        };
        if delimiter.is_some() {
            bottom.push(literal);
        } else {
            top.push(literal);
        }
    }
    None
}

fn read_until_semicolon(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut code = String::new();
    for character in chars.by_ref() {
        if character == ';' {
            break;
        }
        code.push(character);
    }
    code
}

/// The text without its codes, for places that only need its letters.
pub(super) fn plain_text(source: &str) -> String {
    let document = DxfDocument::default();
    let mut fonts = Fonts::new(&document);
    let (paragraphs, _, _) = parse_mtext(source, Font::shape(""), 1.0, &mut fonts);
    let mut text = String::new();
    for (index, paragraph) in paragraphs.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        for item in &paragraph.items {
            match item {
                Item::Letter(character, _) => text.push(*character),
                Item::Stack(top, bottom, _) => {
                    text.push_str(top);
                    text.push(' ');
                    text.push_str(bottom);
                }
                Item::Tab => text.push('\t'),
            }
        }
    }
    text
}

struct MtextReader<'f, 'd> {
    fonts: &'f mut Fonts<'d>,
    looks: Vec<Look>,
    /// The look of the letters read now, and those the open groups go back to.
    current: usize,
    groups: Vec<usize>,
    is_tolerance_font: Vec<bool>,
    paragraphs: Vec<Paragraph>,
    malformed_stack: bool,
    /// The height of the whole text, which inline heights are set against.
    height: f64,
}

impl MtextReader<'_, '_> {
    fn change(&mut self, change: impl FnOnce(&mut Look)) {
        let mut look = self.looks[self.current].clone();
        change(&mut look);
        self.looks.push(look);
        self.is_tolerance_font
            .push(self.is_tolerance_font[self.current]);
        self.current = self.looks.len() - 1;
    }

    fn push(&mut self, character: char) {
        let character = if self.is_tolerance_font[self.current] {
            tolerance_symbol(character)
        } else {
            character
        };
        let item = match character {
            '\n' => return self.new_paragraph(),
            '\t' => Item::Tab,
            character if character.is_control() => return,
            character => Item::Letter(character, self.current),
        };
        self.push_item(item);
    }

    fn push_text(&mut self, text: &str) {
        for character in text.chars() {
            self.push(character);
        }
    }

    fn push_item(&mut self, item: Item) {
        if let Some(paragraph) = self.paragraphs.last_mut() {
            paragraph.items.push(item);
        }
    }

    fn new_paragraph(&mut self) {
        let (indents, tabs) = self
            .paragraphs
            .last()
            .map(|paragraph| (paragraph.indents, paragraph.tabs.clone()))
            .unwrap_or_default();
        self.paragraphs.push(Paragraph {
            items: Vec::new(),
            indents,
            tabs,
        });
    }

    fn set_paragraph(&mut self, code: &str) {
        let Some(paragraph) = self.paragraphs.last_mut() else {
            return;
        };
        let mut in_tabs = false;
        for part in code.split(',') {
            let part = part.trim().trim_start_matches('x');
            let Some(kind) = part.chars().next() else {
                continue;
            };
            let value = parse_cad_float(&part[kind.len_utf8()..]);
            match kind {
                'i' => paragraph.indents.first = value.unwrap_or(0.0),
                'l' => paragraph.indents.left = value.unwrap_or(0.0),
                'r' => paragraph.indents.right = value.unwrap_or(0.0),
                'q' => {
                    paragraph.indents.align = match part.as_bytes().get(1) {
                        Some(b'l' | b'j' | b'd') => 1,
                        Some(b'c') => 2,
                        Some(b'r') => 3,
                        _ => 0,
                    };
                }
                't' => {
                    paragraph.tabs = value.into_iter().collect();
                    in_tabs = true;
                    continue;
                }
                _ if in_tabs => {
                    if let Some(stop) =
                        parse_cad_float(part.trim_start_matches(|c: char| c.is_ascii_alphabetic()))
                    {
                        paragraph.tabs.push(stop);
                    }
                    continue;
                }
                _ => {}
            }
            in_tabs = false;
        }
    }

    fn stack(&mut self, top: &str, delimiter: char, bottom: &str) {
        let (top, bottom) = (top.trim(), bottom.trim());
        if delimiter == '^' {
            if bottom.is_empty() || top.is_empty() {
                // Only one operand: a raised or a lowered text.
                let raise = if bottom.is_empty() { 0.5 } else { -0.2 };
                let before = self.current;
                self.change(|look| look.shift += raise * look.height);
                self.push_text(top);
                self.push_text(bottom);
                self.current = before;
            } else {
                let item = Item::Stack(top.into(), bottom.into(), self.current);
                self.push_item(item);
            }
            return;
        }
        // A fraction is set on one line, its numerator raised, so that it
        // still reads as a fraction where the text is copied or searched.
        // A slash that belongs to an operand must not blur where it ends.
        let operand = |text: &str| {
            if text.contains('/') {
                format!("({text})")
            } else {
                text.to_owned()
            }
        };
        let before = self.current;
        let adjacent = self
            .paragraphs
            .last()
            .and_then(|paragraph| paragraph.items.last())
            .is_some_and(|item| matches!(item, Item::Letter(c, _) if c.is_ascii_digit()));
        if adjacent {
            // "11" and "1/2" must not read as "111/2".
            self.push(' ');
        }
        self.change(|look| look.shift += look.height * 0.35);
        self.push_text(&operand(top));
        self.current = before;
        self.push('/');
        self.push_text(&operand(bottom));
    }
}

/// Splits an MTEXT into paragraphs of letters with their looks.
fn parse_mtext(
    source: &str,
    font: Font,
    height: f64,
    fonts: &mut Fonts<'_>,
) -> (Vec<Paragraph>, Vec<Look>, bool) {
    let mut reader = MtextReader {
        fonts,
        looks: vec![Look {
            width: font.width_factor,
            font,
            height: 1.0,
            color: None,
            underline: false,
            line_through: false,
            shift: 0.0,
        }],
        current: 0,
        groups: Vec::new(),
        is_tolerance_font: vec![false],
        paragraphs: vec![Paragraph {
            items: Vec::new(),
            indents: Indents::default(),
            tabs: Vec::new(),
        }],
        malformed_stack: false,
        height,
    };
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => reader.groups.push(reader.current),
            '}' => {
                if let Some(before) = reader.groups.pop() {
                    reader.current = before;
                }
            }
            '^' => match read_caret(&mut chars) {
                Some(letter) => reader.push(letter),
                None => reader.push('^'),
            },
            '%' if chars.peek() == Some(&'%') => {
                chars.next();
                match read_percent(&mut chars) {
                    Percent::Letter(letter) => reader.push(letter),
                    Percent::Underline => reader.change(|look| look.underline = !look.underline),
                    Percent::LineThrough => {
                        reader.change(|look| look.line_through = !look.line_through);
                    }
                    Percent::Nothing => {}
                    Percent::Literal(letter) => {
                        reader.push_text("%%");
                        if let Some(letter) = letter {
                            reader.push(letter);
                        }
                    }
                }
            }
            '\\' => read_code(&mut chars, &mut reader),
            c => reader.push(c),
        }
    }
    (reader.paragraphs, reader.looks, reader.malformed_stack)
}

fn read_code(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, reader: &mut MtextReader) {
    let Some(&code) = chars.peek() else {
        return reader.push('\\');
    };
    match code {
        '{' | '}' | '\\' => {
            chars.next();
            reader.push(code);
        }
        '~' => {
            chars.next();
            reader.push('\u{a0}');
        }
        'P' | 'N' | 'X' => {
            chars.next();
            reader.new_paragraph();
        }
        'p' => {
            chars.next();
            let code = read_until_semicolon(chars);
            reader.set_paragraph(&code);
        }
        'U' | 'u' => match read_unicode_escape(chars) {
            Some(letter) => reader.push(letter),
            None => reader.push('\\'),
        },
        'M' | 'm' => match read_code_page_escape(chars) {
            Some(letter) => reader.push(letter),
            None => reader.push('\\'),
        },
        'L' | 'l' => {
            chars.next();
            reader.change(|look| look.underline = code == 'L');
        }
        'K' | 'k' => {
            chars.next();
            reader.change(|look| look.line_through = code == 'K');
        }
        'O' | 'o' => {
            chars.next();
        }
        'S' => {
            chars.next();
            // Probe without committing the input; malformed stacks must not
            // consume the following label or commands.
            let mut probe = chars.clone();
            if let Some((top, delimiter, bottom)) = read_stack(&mut probe) {
                *chars = probe;
                reader.stack(&top, delimiter, &bottom);
            } else {
                reader.malformed_stack = true;
                reader.push('\\');
                reader.push(code);
            }
        }
        'A' | 'a' | 'T' | 't' | 'Q' | 'q' => {
            chars.next();
            read_until_semicolon(chars);
        }
        'C' => {
            chars.next();
            let index = read_until_semicolon(chars).trim().parse::<i16>().ok();
            reader.change(|look| {
                look.color = index
                    .filter(|index| (1..=255).contains(index))
                    .map(numbered_color);
            });
        }
        'c' => {
            chars.next();
            let value = read_until_semicolon(chars).trim().parse::<u32>().ok();
            // Inline colors are stored with blue first.
            reader.change(|look| {
                look.color = value
                    .map(|bgr| full_color((bgr & 0xff) << 16 | bgr & 0xff00 | bgr >> 16 & 0xff));
            });
        }
        'H' | 'h' => {
            chars.next();
            let code = read_until_semicolon(chars);
            let code = code.trim();
            let relative = code.ends_with(['x', 'X']);
            if let Some(value) =
                parse_cad_float(code.trim_end_matches(['x', 'X'])).filter(|value| *value > 0.0)
            {
                let whole = reader.height;
                reader.change(|look| {
                    look.height = if relative {
                        look.height * value
                    } else {
                        value / whole
                    };
                });
            }
        }
        'W' | 'w' => {
            chars.next();
            let code = read_until_semicolon(chars);
            let value = parse_cad_float(code.trim().trim_end_matches(['x', 'X']));
            if let Some(value) = value.filter(|value| (0.05..=20.0).contains(value)) {
                reader.change(|look| look.width = value);
            }
        }
        'F' | 'f' => {
            chars.next();
            let name = read_until_semicolon(chars);
            let is_tolerance = file_stem(name.split(['|', ',']).next().unwrap_or("")) == "gdt";
            if is_tolerance {
                reader.change(|_| {});
            } else {
                let font = reader.fonts.of_code(&name, code == 'F');
                reader.change(|look| look.font = font);
            }
            let current = reader.current;
            reader.is_tolerance_font[current] = is_tolerance;
        }
        _ => reader.push('\\'),
    }
}

/// Characters that do not begin a line of Japanese or Chinese text.
fn cannot_begin(character: char) -> bool {
    "、。，．・：；？！ー）］｝」』】〕〉》’”々ぁぃぅぇぉっゃゅょァィゥェォッャュョ,.)]}:;!?%"
        .contains(character)
}

fn cannot_end(character: char) -> bool {
    "（［｛「『【〔〈《‘“([{".contains(character)
}

/// The width of an item, and how much of it is the blank a last letter does
/// not count.
fn item_width(item: &Item, looks: &[Look], height: f64) -> (f64, f64) {
    let measure = |text: &str, look: &Look| {
        text.chars().map(|c| look.font.advance(c)).sum::<f64>() * look.height * look.width * height
    };
    match item {
        Item::Letter(character, look) => {
            let look = &looks[*look];
            let scale = look.height * look.width * height;
            (
                look.font.advance(*character) * scale,
                look.font.trailing_blank(*character) * scale,
            )
        }
        Item::Stack(top, bottom, look) => {
            let look = &looks[*look];
            (
                measure(top, look).max(measure(bottom, look)) + 0.1 * height,
                0.0,
            )
        }
        Item::Tab => (0.0, 0.0),
    }
}

struct Line {
    items: Vec<Item>,
    indent: f64,
    align: u8,
    tabs: Vec<f64>,
}

/// Breaks a paragraph into lines no wider than `width`.
fn break_lines(paragraph: Paragraph, looks: &[Look], height: f64, width: f64) -> Vec<Line> {
    let Paragraph {
        items,
        indents,
        tabs,
    } = paragraph;
    let first = (indents.first + indents.left) * height;
    let rest = indents.left * height;
    let line = |items: Vec<Item>, is_first: bool| Line {
        items,
        indent: if is_first { first } else { rest },
        align: indents.align,
        tabs: tabs.iter().map(|stop| stop * height).collect(),
    };
    if width <= 0.0 {
        return vec![line(items, true)];
    }
    let limit = width - indents.right * height;
    let mut lines = Vec::new();
    let mut start = 0;
    while start < items.len() {
        let is_first = lines.is_empty();
        let mut at = if is_first { first } else { rest };
        let mut end = start;
        // The last place this line may be broken at, and where the next one
        // then begins.
        let mut chance = None;
        while end < items.len() {
            if let Item::Tab = items[end] {
                at = next_tab(at, &tabs, height);
            }
            let (advance, blank) = item_width(&items[end], looks, height);
            let is_space = matches!(items[end], Item::Letter(' ', _));
            // Rounding in the widths must not push out a word that fits.
            if !is_space && at + advance - blank > limit * 1.002 && end > start {
                break;
            }
            at += advance;
            end += 1;
            let letter = |index: usize| match items.get(index) {
                Some(Item::Letter(character, _)) => Some(*character),
                _ => None,
            };
            if is_space {
                chance = Some(end);
            } else if let (Some(before), Some(after)) = (letter(end - 1), letter(end))
                && (is_east_asian(before) || is_east_asian(after))
                && !cannot_end(before)
                && !cannot_begin(after)
            {
                chance = Some(end);
            }
        }
        let stop = if end >= items.len() {
            end
        } else {
            // A word wider than the text is broken where it reaches the edge.
            chance.unwrap_or(end)
        };
        lines.push(line(items[start..stop].to_vec(), is_first));
        start = stop;
    }
    if lines.is_empty() {
        lines.push(line(Vec::new(), true));
    }
    lines
}

fn next_tab(at: f64, tabs: &[f64], height: f64) -> f64 {
    let past = at + 0.01 * height;
    tabs.iter()
        .map(|stop| stop * height)
        .find(|stop| *stop > past)
        .unwrap_or_else(|| {
            let step = 4.0 * height;
            ((past / step).floor() + 1.0) * step
        })
}

/// How a text is set, beside its letters.
pub(super) struct Setting {
    pub height: f64,
    /// Where the lines are broken; 0 when they are not.
    pub width: f64,
    pub line_spacing: f64,
    /// 1 to 9, from the top left to the bottom right.
    pub attachment: u8,
}

/// Lays out an MTEXT.
pub(super) fn layout_mtext(
    source: &str,
    font: Font,
    setting: &Setting,
    fonts: &mut Fonts<'_>,
) -> Layout {
    let source: String = source.chars().take(MAX_CHARACTERS).collect();
    let height = setting.height;
    let (paragraphs, looks, malformed_stack) = parse_mtext(&source, font, height, fonts);
    let mut lines = Vec::new();
    for paragraph in paragraphs {
        lines.extend(break_lines(paragraph, &looks, height, setting.width));
    }

    // Each line is as tall as its tallest letter.
    let tall = |line: &Line| {
        line.items
            .iter()
            .filter_map(|item| match item {
                Item::Letter(_, look) | Item::Stack(_, _, look) => Some(looks[*look].height),
                Item::Tab => None,
            })
            .fold(0.0, f64::max)
    };
    let mut baselines = Vec::with_capacity(lines.len());
    let mut at = 0.0;
    let mut last_height = 1.0;
    for (index, line) in lines.iter().enumerate() {
        let line_height = Some(tall(line)).filter(|h| *h > 0.0).unwrap_or(last_height);
        last_height = line_height;
        at += if index == 0 {
            line_height
        } else {
            line_height * LINE_DISTANCE * setting.line_spacing
        };
        baselines.push(at * height);
    }
    let total = at * height;
    let top = match (setting.attachment - 1) / 3 {
        0 => 0.0,
        1 => total / 2.0,
        _ => total,
    };
    let side = (setting.attachment - 1) % 3;
    let widths: Vec<f64> = lines
        .iter()
        .map(|line| line_width(line, &looks, height))
        .collect();
    let box_width = if setting.width > 0.0 {
        setting.width
    } else {
        widths.iter().copied().fold(0.0, f64::max)
    };
    let left = match side {
        0 => 0.0,
        1 => -box_width / 2.0,
        _ => -box_width,
    };

    let mut layout = Layout {
        malformed_stack,
        bounds: [left, top - total - 0.3 * height, left + box_width, top],
        ..Layout::default()
    };
    for ((line, baseline), width) in lines.iter().zip(baselines).zip(widths) {
        let align = match line.align {
            0 => side,
            align => align - 1,
        };
        place_line(
            line,
            &looks,
            height,
            (left, box_width, width),
            top - baseline,
            align,
            &mut layout,
        );
    }
    layout
}

fn line_width(line: &Line, looks: &[Look], height: f64) -> f64 {
    let mut at = line.indent;
    let mut blank = 0.0;
    let mut visible = at;
    for item in &line.items {
        if let Item::Tab = item {
            at = next_tab(
                at,
                &line.tabs.iter().map(|t| t / height).collect::<Vec<_>>(),
                height,
            );
        }
        let (advance, end) = item_width(item, looks, height);
        at += advance;
        if !matches!(item, Item::Letter(' ', _)) {
            visible = at;
            blank = end;
        }
    }
    visible - blank
}

/// Gathers the letters of a line into runs, and the runs into pieces that
/// begin after a tab or a stack.
fn place_line(
    line: &Line,
    looks: &[Look],
    height: f64,
    (left, box_width, width): (f64, f64, f64),
    y: f64,
    align: u8,
    layout: &mut Layout,
) {
    let in_one_piece = line
        .items
        .iter()
        .all(|item| matches!(item, Item::Letter(..)));
    let start = match align {
        0 => left,
        1 => left + (box_width - width) / 2.0,
        _ => left + box_width - width,
    };
    let tabs: Vec<f64> = line.tabs.iter().map(|stop| stop / height).collect();
    let mut at = line.indent;
    let mut runs = RunBuilder::new(looks, height);
    let mut piece_at = at;
    let flush = |runs: &mut RunBuilder<'_>, piece_at: f64, layout: &mut Layout| {
        let runs = runs.take();
        if runs.is_empty() {
            return;
        }
        let (x, anchor) = if in_one_piece {
            // The viewer's own font decides the width, so let it center.
            match align {
                0 => (start + piece_at, 0),
                1 => (left + (box_width + line.indent) / 2.0, 1),
                _ => (left + box_width, 2),
            }
        } else {
            (start + piece_at, 0)
        };
        layout.pieces.push(Piece { x, y, anchor, runs });
    };
    let mut items = line.items.as_slice();
    while let [rest @ .., Item::Letter(' ', _)] = items {
        items = rest;
    }
    for item in items {
        match item {
            Item::Letter(character, look) => {
                if runs.is_empty() {
                    piece_at = at;
                }
                runs.push(*character, *look);
            }
            Item::Tab => {
                flush(&mut runs, piece_at, layout);
                at = next_tab(at, &tabs, height);
            }
            Item::Stack(top, bottom, look) => {
                flush(&mut runs, piece_at, layout);
                let size = looks[*look].height * height;
                // The pair is centered on the capitals beside it.
                let lower = height / 2.0 - size * 1.15;
                for (text, raise) in [(top, lower + size * 1.3), (bottom, lower)] {
                    let mut stacked = RunBuilder::new(looks, height);
                    for character in text.chars() {
                        stacked.push(character, *look);
                    }
                    layout.pieces.push(Piece {
                        x: start + at,
                        y: y + raise,
                        anchor: 0,
                        runs: stacked.take(),
                    });
                }
            }
        }
        at += item_width(item, looks, height).0;
    }
    flush(&mut runs, piece_at, layout);
}

struct RunBuilder<'a> {
    looks: &'a [Look],
    height: f64,
    /// Each with its look, and whether it is of the big font and drawn by
    /// its shape file.
    runs: Vec<(usize, (bool, bool), Run)>,
}

impl<'a> RunBuilder<'a> {
    fn new(looks: &'a [Look], height: f64) -> Self {
        Self {
            looks,
            height,
            runs: Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    fn push(&mut self, character: char, look_index: usize) {
        let look = &self.looks[look_index];
        // The big characters of a shape font have a size of their own.
        let glyph = look.font.glyph(character);
        let kind = (look.font.is_of_big_font(character), glyph.is_some());
        let scale = look.height * self.height;
        let advance = look.font.advance(character) * scale * look.width;
        let measured = look.font.is_measured() || (look.width - 1.0).abs() > 1e-6;
        let strokes = glyph.map(|(glyph, unit)| (glyph.paths, unit * scale));
        let place = |(paths, unit): (Vec<Subpath>, f64), at: f64| {
            paths
                .into_iter()
                .map(move |path| path.transformed([unit * look.width, 0.0, 0.0, unit, at, 0.0]))
        };
        if let Some((last, before, run)) = self.runs.last_mut()
            && *last == look_index
            && *before == kind
        {
            run.text.push(character);
            if let (Some(all), Some(strokes)) = (&mut run.strokes, strokes) {
                all.extend(place(strokes, run.advance.unwrap_or(0.0)));
            }
            run.advance = run.advance.map(|sum| sum + advance);
            return;
        }
        self.runs.push((
            look_index,
            kind,
            Run {
                text: character.into(),
                size: look.font.size_of(character) * scale,
                font: look.font.clone(),
                advance: measured.then_some(advance),
                color: look.color.clone(),
                underline: look.underline,
                line_through: look.line_through,
                shift: look.shift * self.height,
                strokes: strokes.map(|strokes| place(strokes, 0.0).collect()),
            },
        ));
    }

    fn take(&mut self) -> Vec<Run> {
        let mut runs: Vec<Run> = self.runs.drain(..).map(|(_, _, run)| run).collect();
        if let Some(last) = runs.last_mut() {
            // Not the blank after the last letter.
            let letter = last.text.chars().next_back().unwrap_or(' ');
            let blank = last.font.trailing_blank(letter) * last.size * last.font.capital_height;
            last.advance = last.advance.map(|sum| (sum - blank).max(sum * 0.3));
        }
        runs
    }
}

/// Lays out a TEXT, which has one line, on its baseline at the origin.
/// `span` stretches it over a given width.
pub(super) fn layout_text(
    source: &str,
    font: Font,
    height: f64,
    h_align: u8,
    v_align: u8,
    span: Option<f64>,
) -> Layout {
    let mut look = Look {
        font,
        height: 1.0,
        width: 1.0,
        color: None,
        underline: false,
        line_through: false,
        shift: 0.0,
    };
    let mut looks = vec![look.clone()];
    let mut items = Vec::new();
    let mut chars = source.chars().take(MAX_CHARACTERS).collect::<String>();
    // A line end has no meaning in a single line.
    chars.retain(|c| c != '\n' && c != '\r');
    let mut chars = chars.chars().peekable();
    while let Some(c) = chars.next() {
        let letter = match c {
            '%' if chars.peek() == Some(&'%') => {
                chars.next();
                match read_percent(&mut chars) {
                    Percent::Letter(letter) => Some(letter),
                    Percent::Literal(letter) => {
                        for c in "%%".chars().chain(letter) {
                            items.push(Item::Letter(c, looks.len() - 1));
                        }
                        None
                    }
                    Percent::Nothing => None,
                    change => {
                        if let Percent::Underline = change {
                            look.underline = !look.underline;
                        } else {
                            look.line_through = !look.line_through;
                        }
                        looks.push(look.clone());
                        None
                    }
                }
            }
            '\\' => Some(
                read_unicode_escape(&mut chars)
                    .or_else(|| read_code_page_escape(&mut chars))
                    .unwrap_or('\\'),
            ),
            '^' => match read_caret(&mut chars) {
                Some('\t') => Some(' '),
                Some('^') | None => Some('^'),
                _ => None,
            },
            c if c.is_control() => None,
            c => Some(c),
        };
        items.extend(letter.map(|letter| Item::Letter(letter, looks.len() - 1)));
    }
    let line = Line {
        items,
        indent: 0.0,
        align: 1,
        tabs: Vec::new(),
    };
    let width = line_width(&line, &looks, height);
    let y = match v_align {
        1 => 0.3 * height,
        2 => -height / 2.0,
        3 => -height,
        _ if h_align == 4 => -height / 2.0,
        _ => 0.0,
    };
    let anchor = match h_align {
        1 | 3 | 4 | 5 => 1,
        2 => 2,
        _ => 0,
    };
    let mut layout = Layout::default();
    place_line(&line, &looks, height, (0.0, 0.0, width), y, 0, &mut layout);
    let shown = span.unwrap_or(width);
    let left = match anchor {
        0 => 0.0,
        1 => -shown / 2.0,
        _ => -shown,
    };
    layout.bounds = [left, y - 0.3 * height, left + shown, y + height];
    for piece in &mut layout.pieces {
        piece.x = 0.0;
        piece.anchor = anchor;
        if let Some(span) = span {
            // Letters are stretched, or squeezed, between the two points.
            let stretch = if width > 0.0 { span / width } else { 1.0 };
            for run in &mut piece.runs {
                let measured = run.advance.unwrap_or_else(|| {
                    let scale = run.size * run.font.capital_height;
                    run.text.chars().map(|c| run.font.advance(c)).sum::<f64>() * scale
                });
                run.advance = Some(measured * stretch);
                for path in run.strokes.iter_mut().flatten() {
                    *path = path.transformed([stretch, 0.0, 0.0, 1.0, 0.0, 0.0]);
                }
            }
        }
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(source: &str, width: f64) -> Vec<(String, f64, f64)> {
        let document = DxfDocument::default();
        let mut fonts = Fonts::new(&document);
        let layout = layout_mtext(
            source,
            Font::true_type("Arial", false, false),
            &Setting {
                height: 10.0,
                width,
                line_spacing: 1.0,
                attachment: 1,
            },
            &mut fonts,
        );
        layout
            .pieces
            .iter()
            .map(|piece| {
                (
                    piece.runs.iter().map(|run| run.text.as_str()).collect(),
                    piece.x,
                    piece.y,
                )
            })
            .collect()
    }

    fn text(source: &str) -> String {
        lines(source, 0.0)
            .into_iter()
            .map(|(text, ..)| text)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn decodes_character_escapes_in_visible_text() {
        assert_eq!(
            text(r"配\U+7ba1 / \U+0158ez / \U+0394 / \U+2220"),
            "配管 / Řez / Δ / ∠",
        );
        assert_eq!(
            text(r"\U+0000 \U+D800 \U+FFFF \U+12Z tail"),
            r"\U+0000 \U+D800 \U+FFFF \U+12Z tail",
        );
        assert_eq!(text(r"\\U+2220 %%p"), r"\U+2220 ±");
        // A Shift_JIS character of an older file, and one that is none.
        assert_eq!(text(r"\M+18a43\M+197 \M+9"), r"海\M+197 \M+9");
        assert_eq!(text("%%c50 45%%d %%065%%037 %%z"), "Ø50 45° A% %%z");
    }

    #[test]
    fn drops_formatting_codes_and_keeps_the_letters() {
        assert_eq!(text(r"\A1;Hello\PWorld"), "Hello\nWorld");
        assert_eq!(text(r"{\fArial|b1|i0;Sample Text}"), "Sample Text");
        assert_eq!(text(r"\LUnder\l and \OOver\o"), "Under and Over");
        assert_eq!(text(r"Item\~1"), "Item\u{a0}1");
        assert_eq!(text(r"{\Fgdt;n}25 {\Fgdt|c0;j}"), "⌀25 ⌖");
    }

    #[test]
    fn lines_hang_from_the_top_by_the_height_of_the_capitals() {
        let set = lines(r"First\PSecond", 0.0);
        assert_eq!(set[0], ("First".into(), 0.0, -10.0));
        assert_eq!(set[1].0, "Second");
        assert!((set[1].2 + 10.0 + 50.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn breaks_lines_at_spaces_and_between_japanese_characters() {
        let texts = |source, width| -> Vec<String> {
            lines(source, width)
                .into_iter()
                .map(|line| line.0)
                .collect()
        };
        assert_eq!(
            texts("VERIFY BORE ALIGNMENT", 90.0),
            ["VERIFY", "BORE", "ALIGNMENT"]
        );
        // As AutoCAD 2020 breaks it in a table cell of 10 by 3.
        assert_eq!(texts("SPRING", 50.0), ["SPRIN", "G"]);
        // "。" does not begin a line; the character before it goes with it.
        assert_eq!(texts("寸法は現場で。", 84.0), ["寸法は現場", "で。"]);
    }

    #[test]
    fn a_tolerance_stands_above_the_other_and_a_fraction_stays_readable() {
        let set = lines(r"10 {\H0.7x;\S+0.05^-0.01;} mm", 0.0);
        let texts: Vec<&str> = set.iter().map(|line| line.0.as_str()).collect();
        assert_eq!(texts, ["10 ", "+0.05", "-0.01", " mm"]);
        assert!(set[1].2 > set[0].2 && set[2].2 < set[0].2);
        assert_eq!(set[1].1, set[2].1);
        assert_eq!(text(r"11\S1/2; in"), "11 1/2 in");
        assert_eq!(text(r"\S3#8;"), "3/8");
    }

    #[test]
    fn capitals_have_the_text_height_whatever_the_font() {
        for (family, share) in [("Arial", 0.716), ("Times New Roman", 0.662)] {
            let font = Font::true_type(family, false, false);
            let layout = layout_text("ABC", font, 5.0, 0, 0, None);
            assert!((layout.pieces[0].runs[0].size * share - 5.0).abs() < 1e-9);
        }
    }

    #[test]
    fn a_shape_font_is_as_wide_as_autocad_plots_it() {
        let layout = layout_text("ITEM", Font::shape("txt.shx"), 1.0, 0, 0, None);
        // 3.34 text heights in a sheet plotted by AutoCAD 2020.
        let advance = layout.pieces[0].runs[0].advance.unwrap();
        assert!((advance - 10.0 / 3.0).abs() < 0.01, "{advance}");
    }
}
