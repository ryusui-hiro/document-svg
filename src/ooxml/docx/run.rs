//! A run of Word text: what the page IR has a field for, and what it does
//! not (`w:highlight`, `w:shd`, `w:bdr`, `w:em`, `w:spacing`, `w:w`).

use std::ops::{Deref, DerefMut};
use std::rc::Rc;

use quick_xml::events::BytesStart;

use super::layout::NoteReference;
use super::styles::{ParagraphStyle, Shading, Styles, shading_fill};
use super::text::{closes, opens};
use super::text_effects::TextEffects;
use super::underline::Underline;
use super::{BorderLine, TWIPS_PER_POINT, border_line, toggle_value, underline_value};
use crate::ir::{Paint, TextRun};
use crate::ooxml::arabic;
use crate::ooxml::font_metrics::{
    FontMetrics, face_name, is_cjk, is_east_asian, is_for_east_asian, is_gone, is_known,
    is_latin_only, is_shared_mark, line_of, plain_name, stack_of, with_fallback,
};
use crate::ooxml::pptx::Theme;
use crate::ooxml::symbol_font::{drawn_as, symbol_font_text};
use crate::ooxml::{attribute, color_from_hex, parse_f64};

/// The fonts of a document that names none.
const DEFAULT_FONTS: &str = "Calibri, Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif";

/// `<w:rFonts>`: the font of Latin letters and the one of Japanese, by name
/// or, as DrawingML writes it, by its place in the theme (`+mn-lt`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Fonts {
    /// The font of Latin letters is not known, and Word shows Calibri.
    pub(super) missing: bool,
    /// `w:ascii`: the font of the letters, digits and signs of ASCII.
    pub(super) latin: Option<String>,
    /// `w:hAnsi`: that of the other Latin, Greek and Cyrillic ones, where it
    /// is not the same.
    pub(super) beyond_ascii: Option<String>,
    pub(super) east_asian: Option<String>,
    /// The font of Arabic, Hebrew and other scripts.
    pub(super) complex: Option<String>,
    /// `w:hint="eastAsia"`: the East Asian font draws the marks that both
    /// fonts have, such as “ and ….
    pub(super) prefers_east_asian: Option<bool>,
}

/// How large a font asks for its superscripts and subscripts, as a share of the
/// size of the text.
fn small_share(plain_name: &str) -> f64 {
    const SMALLER: [&str; 16] = [
        "aptos",
        "inter",
        "kreon",
        "merriweather",
        "montserrat",
        "noto",
        "nunito",
        "oswald",
        "palatinolinotype",
        "playfairdisplay",
        "poppins",
        "raleway",
        "sourcecodepro",
        "sourcesans",
        "sourceserif",
        "worksans",
    ];
    if (SMALLER.iter()).any(|start| plain_name.starts_with(start)) {
        0.6
    } else {
        0.65
    }
}

/// A length rounded as Word rounds the sizes that it works out itself.
fn half_points(length: f64) -> f64 {
    (length * 2.0).round() / 2.0
}

/// Which of the fonts of a run draws a character.
#[derive(Clone, Copy, PartialEq)]
enum Script {
    Ascii,
    BeyondAscii,
    EastAsian,
}

/// Boxes to tick, stars and the like, which few Latin fonts have.
fn is_picture(character: char) -> bool {
    matches!(character, '\u{25a0}'..='\u{27bf}' | '\u{2b00}'..='\u{2bff}')
        && !is_shared_symbol(character)
}

/// Whether a font has such signs of its own.
fn has_pictures(font: &str) -> bool {
    let name = font.to_lowercase();
    is_symbol_font(&name.replace(' ', ""))
        || ["symbol", "emoji", "unicode", "math", "dingbats"]
            .iter()
            .any(|part| name.contains(part))
}

/// The markers of this program, and the characters of symbol fonts.
pub(super) fn is_private(character: char) -> bool {
    ('\u{e000}'..='\u{f8ff}').contains(&character)
}

/// Symbol, Wingdings and their like, which draw pictures for characters.
pub(super) fn is_symbol_font(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    name == "symbol" || name == "webdings" || name.starts_with("wingdings")
}

impl Fonts {
    pub(super) fn read(start: &BytesStart<'_>) -> Self {
        let named = |theme: &[u8], name: &[u8]| {
            attribute(start, theme)
                .map(|place| {
                    let part = if place.starts_with("major") {
                        "+mj"
                    } else {
                        "+mn"
                    };
                    let script = if place.ends_with("EastAsia") {
                        "ea"
                    } else if place.ends_with("Bidi") {
                        "cs"
                    } else {
                        "lt"
                    };
                    format!("{part}-{script}")
                })
                .or_else(|| attribute(start, name))
                .map(|name| match name.split_once(';') {
                    // LibreOffice writes a list, the best font first.
                    Some((first, _)) => name
                        .split(';')
                        .find(|name| is_known(name))
                        .unwrap_or(first)
                        .to_owned(),
                    None => name,
                })
                .filter(|name| !name.trim().is_empty())
        };
        Self {
            missing: false,
            latin: named(b"asciiTheme", b"ascii"),
            beyond_ascii: named(b"hAnsiTheme", b"hAnsi"),
            east_asian: named(b"eastAsiaTheme", b"eastAsia"),
            complex: named(b"cstheme", b"cs"),
            prefers_east_asian: attribute(start, b"hint").map(|hint| hint == "eastAsia"),
        }
    }

    pub(super) fn merge(&mut self, other: &Self) {
        if other.latin.is_some() {
            self.latin.clone_from(&other.latin);
        }
        if other.beyond_ascii.is_some() {
            self.beyond_ascii.clone_from(&other.beyond_ascii);
        }
        if other.east_asian.is_some() {
            self.east_asian.clone_from(&other.east_asian);
        }
        if other.complex.is_some() {
            self.complex.clone_from(&other.complex);
        }
        if other.prefers_east_asian.is_some() {
            self.prefers_east_asian = other.prefers_east_asian;
        }
    }

    /// The names with those of the theme put in.
    pub(super) fn settled(&self, theme: &Theme) -> Self {
        let name = |font: &Option<String>| {
            let font = font.as_deref()?;
            let named = match font {
                "+mj-lt" => theme.major_font.as_str(),
                "+mn-lt" => &theme.minor_font,
                "+mj-ea" => &theme.major_east_asian_font,
                "+mn-ea" => &theme.minor_east_asian_font,
                "+mj-cs" => &theme.major_complex_font,
                "+mn-cs" => &theme.minor_complex_font,
                _ => font,
            };
            // The font of another name that the document tells stands for one
            // that is not at hand.
            let gone = is_gone(&plain_name(named));
            let other = theme
                .other_names
                .get(named)
                .filter(|_| !is_known(named) || gone);
            let named = match other {
                Some(other) => other.as_str(),
                // The document tells nothing of its look.
                None if gone => "SimSun",
                None => named,
            };
            (!named.is_empty()).then(|| named.to_owned())
        };
        let latin = name(&self.latin).or_else(|| name(&self.beyond_ascii));
        let missing = latin.as_ref().is_some_and(|font| {
            let font = font.split(',').next().unwrap_or_default();
            !is_known(font) && face_name(font).is_none() && !theme.device_fonts.contains(font)
        });
        Self {
            missing,
            latin,
            beyond_ascii: name(&self.beyond_ascii),
            east_asian: name(&self.east_asian),
            complex: name(&self.complex),
            prefers_east_asian: self.prefers_east_asian,
        }
    }

    /// Whether the East Asian font draws `character`.
    pub(super) fn draws_east_asian(&self, character: char) -> bool {
        if self.latin.as_deref().is_some_and(is_symbol_font) {
            // The character stands for one of that font's own.
            false
        } else if is_picture(character)
            && self.prefers_east_asian != Some(true)
            && self.latin.as_deref().is_some_and(has_pictures)
        {
            false
        } else if is_shared_mark(character) || is_shared_symbol(character) {
            self.prefers_east_asian == Some(true)
        } else {
            is_east_asian(character)
        }
    }

    /// The font stack for a browser: the Latin font, then the Japanese one
    /// and others of its kind.
    pub(super) fn stack(&self) -> String {
        match (&self.latin, &self.east_asian) {
            // A font for other scripts alone is better than none.
            (None, None) => self
                .complex
                .as_deref()
                .map_or_else(|| DEFAULT_FONTS.into(), with_fallback),
            (Some(latin), None) => with_fallback(latin),
            (None, Some(east_asian)) => with_fallback(east_asian),
            // “Times New Roman” for East Asian text is no font for it, and
            // would come before the fonts that look like the Latin one.
            (Some(latin), Some(east_asian))
                if latin.eq_ignore_ascii_case(east_asian) || is_latin_only(east_asian) =>
            {
                with_fallback(latin)
            }
            (Some(latin), Some(east_asian)) => stack_of(latin, east_asian),
        }
    }
}

/// `<w:em>`: the mark over or under each character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Emphasis {
    pub(super) mark: char,
    pub(super) below: bool,
}

/// What the page IR has no field for. Every property is `None` where the
/// file says nothing, and `Some(None)` where it takes an inherited one off.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Look {
    pub(super) highlight: Option<Option<String>>,
    pub(super) shading: Option<Option<Shading>>,
    pub(super) border: Option<Option<BorderLine>>,
    pub(super) emphasis: Option<Option<Emphasis>>,
    /// `<w:u>`, where the line is not a plain one.
    pub(super) underline: Option<Option<Underline>>,
    /// `<w:spacing>`: points added after each character.
    pub(super) spacing: Option<f64>,
    /// `<w:w>`: the width of the characters, 1 for as they are.
    pub(super) scale: Option<f64>,
    /// `<w:kern>`: the font size from which on kerning is on; none at 0.
    pub(super) kerning: Option<f64>,
    /// `<w:lang w:eastAsia="">`: which marks of the language share an em
    /// where the text is kerned.
    pub(super) pairs: Option<MarkPairs>,
    /// `<w:position>`: how far the text is raised, in points.
    pub(super) raised: Option<f64>,
    /// `<w:smallCaps>`: lower-case letters print as smaller capitals.
    pub(super) small_capitals: Option<bool>,
    /// `<w:fitText>`: how wide the text is to be, with that of the runs
    /// beside it of the same number.
    pub(super) fit: Option<(f64, String)>,
    /// `<w:rtl>` or `<w:cs>`: the text is of a script such as Arabic, and has
    /// the font for complex scripts and the size and style that follow.
    pub(super) complex: Option<bool>,
    /// `<w:szCs>`, `<w:bCs>` and `<w:iCs>`.
    pub(super) complex_size: Option<f64>,
    pub(super) complex_bold: Option<bool>,
    pub(super) complex_italic: Option<bool>,
    /// `<w14:numSpacing>`: whether digits are as wide as they look.
    pub(super) proportional_digits: Option<bool>,
    pub(super) effects: TextEffects,
    /// What a full-width character has after it besides `spacing`.
    pub(super) wide_spacing: f64,
    /// The spaces are half an em wide, whatever the font has.
    pub(super) half_spaces: bool,
}

/// Which full-width marks share an em with the one before them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum MarkPairs {
    /// Japanese, and Chinese in simplified characters.
    #[default]
    All,
    /// Chinese in traditional characters, whose 、 and 。 stand in the middle
    /// of their em.
    AfterBrackets,
    /// Other languages: 」「 alone.
    Brackets,
    /// Korean.
    None,
}

impl MarkPairs {
    fn of(language: &str) -> Self {
        let language = language.to_ascii_lowercase();
        let is = |names: &[&str]| names.iter().any(|name| language.starts_with(name));
        if is(&["zh-tw", "zh-hk", "zh-mo", "zh-hant"]) {
            Self::AfterBrackets
        } else if is(&["ja", "zh"]) {
            Self::All
        } else if is(&["ko"]) {
            Self::None
        } else {
            Self::Brackets
        }
    }

    /// Whether the empty halves of `before` and `after` meet.
    pub(super) fn share_em(self, before: char, after: char) -> bool {
        let stops = |character| matches!(character, '、' | '。' | '，' | '．');
        let is_middle = |character| matches!(character, '・' | '：' | '；');
        let joins = (closes(before) && (closes(after) || opens(after) || is_middle(after)))
            || ((opens(before) || is_middle(before)) && opens(after));
        joins
            && match self {
                Self::All => true,
                Self::AfterBrackets => !stops(before),
                Self::Brackets => closes(before) && !stops(before) && opens(after),
                Self::None => false,
            }
    }
}

impl Look {
    pub(super) fn merge(&mut self, other: &Self) {
        macro_rules! inherit {
            ($($field:ident),*) => {
                $(if other.$field.is_some() {
                    self.$field.clone_from(&other.$field);
                })*
            };
        }
        inherit!(
            highlight, shading, border, emphasis, spacing, scale, raised, fit
        );
        self.effects.merge(&other.effects);
        inherit!(underline);
        inherit!(small_capitals, kerning, pairs, proportional_digits);
        inherit!(complex, complex_size, complex_bold, complex_italic);
    }

    /// Reads a child of `<w:rPr>`. Returns whether it is one of these.
    pub(super) fn apply(&mut self, start: &BytesStart<'_>, name: &str) -> bool {
        if self.effects.apply(start, name) {
            return true;
        }
        let value = || attribute(start, b"val").unwrap_or_default();
        match name {
            // Whether there is a line at all is kept with the run.
            "u" => {
                if attribute(start, b"val").is_some() {
                    self.underline = Some(Underline::read(start));
                }
            }
            "smallCaps" => self.small_capitals = Some(toggle_value(start)),
            "rtl" | "cs" => self.complex = Some(toggle_value(start)),
            "szCs" => {
                let size = parse_f64(attribute(start, b"val"), 20.0) / 2.0;
                self.complex_size = Some(size.clamp(0.5, 1_638.0));
            }
            "bCs" => self.complex_bold = Some(toggle_value(start)),
            "iCs" => self.complex_italic = Some(toggle_value(start)),
            "highlight" => self.highlight = Some(highlight_color(&value())),
            "shd" => self.shading = Some(shading_fill(start)),
            "bdr" => self.border = Some(border_line(start)),
            "em" => {
                self.emphasis = Some(match value().as_str() {
                    "dot" => Some(Emphasis {
                        mark: '・',
                        below: false,
                    }),
                    "comma" => Some(Emphasis {
                        mark: '﹅',
                        below: false,
                    }),
                    "circle" => Some(Emphasis {
                        mark: '◦',
                        below: false,
                    }),
                    "underDot" => Some(Emphasis {
                        mark: '・',
                        below: true,
                    }),
                    _ => None,
                });
            }
            "spacing" => {
                self.spacing = Some(
                    (parse_f64(attribute(start, b"val"), 0.0) / TWIPS_PER_POINT)
                        .clamp(-79.0, 1_584.0),
                );
            }
            "w" => {
                let percent = value()
                    .trim_end_matches('%')
                    .parse::<f64>()
                    .unwrap_or(100.0);
                self.scale = Some((percent / 100.0).clamp(0.01, 6.0));
            }
            "fitText" => {
                let width = parse_f64(attribute(start, b"val"), 0.0) / TWIPS_PER_POINT;
                self.fit =
                    (width > 0.0).then(|| (width, attribute(start, b"id").unwrap_or_default()));
            }
            "kern" => self.kerning = Some(parse_f64(attribute(start, b"val"), 0.0) / 2.0),
            "lang" => {
                if let Some(language) = attribute(start, b"eastAsia") {
                    self.pairs = Some(MarkPairs::of(&language));
                }
            }
            "numSpacing" => self.proportional_digits = Some(value() == "proportional"),
            "position" => {
                self.raised =
                    Some((parse_f64(attribute(start, b"val"), 0.0) / 2.0).clamp(-1_584.0, 1_584.0));
            }
            _ => return false,
        }
        true
    }

    /// The colour behind the text: a highlight covers the shading.
    pub(super) fn background(&self) -> Option<&str> {
        self.highlight
            .as_ref()
            .and_then(Option::as_deref)
            .or_else(|| Some(self.shading.as_ref()?.as_ref()?.color.as_str()))
    }
}

/// `ST_HighlightColor`, the sixteen colours of the pen in Word.
fn highlight_color(name: &str) -> Option<String> {
    Some(
        match name {
            "black" => "#000000",
            "blue" => "#0000FF",
            "cyan" => "#00FFFF",
            "darkBlue" => "#000080",
            "darkCyan" => "#008080",
            "darkGray" => "#808080",
            "darkGreen" => "#008000",
            "darkMagenta" => "#800080",
            "darkRed" => "#800000",
            "darkYellow" => "#808000",
            "green" => "#00FF00",
            "lightGray" => "#C0C0C0",
            "magenta" => "#FF00FF",
            "red" => "#FF0000",
            "white" => "#FFFFFF",
            "yellow" => "#FFFF00",
            _ => return None,
        }
        .into(),
    )
}

#[derive(Clone, Debug, Default)]
pub(super) struct Run {
    run: TextRun,
    pub(super) fonts: Fonts,
    pub(super) look: Look,
    /// The text names no colour: it is black, or white on a dark ground.
    pub(super) automatic_color: bool,
    pub(super) hidden: bool,
    /// `<w:rStyle>`.
    pub(super) style_id: Option<String>,
    pub(super) capitals: bool,
    /// `<w:eastAsianLayout w:vert="1">`: 縦中横, the run set horizontally in
    /// one em of vertical text.
    pub(super) horizontal_in_vertical: bool,
    /// The run stands for an object: its place in the paragraph's list, and
    /// its width.
    pub(super) object: Option<(usize, f64)>,
    /// What the section's character grid adds to full-width characters.
    pub(super) grid_space: (f64, f64),
    /// Two marks next to each other in the run share an em.
    pub(super) closes_up: bool,
    /// Some do.
    pub(super) compressed: bool,
    /// Whether kana and kanji stand apart from Latin letters, and from
    /// digits.
    pub(super) apart: (bool, bool),
    /// The room between the run and the next one where the two are such
    /// neighbours.
    pub(super) seam: f64,
    /// `w:position`: how far the text stands above the baseline.
    raised: f64,
    /// How many points larger superscript and subscript text would be on the
    /// line; its line is as tall as if it were.
    shrunk: f64,
    /// The run is the number of a list item.
    pub(super) is_number: bool,
    /// What a justified line adds to each of its spaces and, in Japanese, to
    /// each character.
    pub(super) gap: f64,
    /// What a line with one more character than it has room for takes from
    /// each of its full-width punctuation marks.
    pub(super) squeeze: f64,
    /// What such a line takes from the room between Japanese and Latin letters.
    pub(super) closer: f64,
    /// The run is the number of this note.
    pub(super) note: Option<NoteReference>,
    /// The run's text has a reading over it, and stands on the line as one.
    pub(super) ruby: Option<Rc<Ruby>>,
    vertical_alignment: VerticalAlignment,
}

/// `<w:ruby>`: ルビ（振り仮名）, the reading of the text below it.
#[derive(Debug, Default)]
pub(super) struct Ruby {
    pub(super) base: Vec<Run>,
    pub(super) reading: Vec<Run>,
    /// How far the reading's baseline stands above the text's.
    pub(super) raise: f64,
    pub(super) align: RubyAlign,
}

/// `<w:rubyAlign>`: how the shorter of the two stands over the other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum RubyAlign {
    #[default]
    Center,
    /// The characters share the room, with half of it at the two ends.
    Spaces,
    /// The first and the last character stand at the ends.
    Letters,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum VerticalAlignment {
    #[default]
    Baseline,
    Superscript,
    Subscript,
}

impl Deref for Run {
    type Target = TextRun;

    fn deref(&self) -> &TextRun {
        &self.run
    }
}

impl DerefMut for Run {
    fn deref_mut(&mut self) -> &mut TextRun {
        &mut self.run
    }
}

impl Run {
    /// A run of `style`, a paragraph's or a character's, over the document's
    /// defaults.
    pub(super) fn of(styles: &Styles, style: &ParagraphStyle) -> Self {
        let mut run = Self {
            automatic_color: true,
            ..Self::default()
        };
        run.fill = Paint::solid("#000000");
        run.font_size = 11.0;
        run.apply_style(&styles.default);
        run.apply_style(style);
        run
    }

    /// The text of a paragraph that names no style.
    pub(super) fn normal(styles: &Styles) -> Self {
        match styles.normal() {
            Some(normal) => Self::of(styles, &styles.resolve_in(normal, None)),
            None => Self::of(styles, &ParagraphStyle::default()),
        }
    }

    /// The number of a line in the margin.
    pub(super) fn line_number(styles: &Styles) -> Self {
        let mut run = Self::normal(styles);
        if let Some(id) = styles.id_of("line number") {
            run.apply_character_style(&styles.character(&id));
        }
        run
    }

    /// Applies a character style, which switches off what the paragraph's
    /// style has switched on too.
    pub(super) fn apply_character_style(&mut self, style: &ParagraphStyle) {
        let mut style = style.clone();
        for (own, toggle) in [
            (self.bold, &mut style.bold),
            (self.italic, &mut style.italic),
            (self.line_through, &mut style.strike),
            (self.hidden, &mut style.hidden),
            (self.capitals, &mut style.caps),
        ] {
            if own && *toggle == Some(true) {
                *toggle = Some(false);
            }
        }
        self.apply_style(&style);
    }

    pub(super) fn apply_style(&mut self, style: &ParagraphStyle) {
        self.fonts.merge(&style.fonts);
        self.look.merge(&style.look);
        if let Some(font_size) = style.font_size {
            self.font_size = font_size;
        }
        if let Some(bold) = style.bold {
            self.bold = bold;
        }
        if let Some(italic) = style.italic {
            self.italic = italic;
        }
        if let Some(strike) = style.strike {
            self.line_through = strike;
        }
        if let Some(hidden) = style.hidden {
            self.hidden = hidden;
        }
        if let Some(capitals) = style.caps {
            self.capitals = capitals;
        }
        if let Some(underline) = style.underline {
            self.underline = underline;
        }
        if let Some(color) = &style.color {
            self.automatic_color = color.is_none();
            self.fill = Paint::solid(color.as_deref().unwrap_or("#000000"));
        }
        if let Some(alignment) = &style.vertical_alignment {
            self.set_vertical_alignment(alignment);
        }
    }

    pub(super) fn set_vertical_alignment(&mut self, alignment: &str) {
        self.vertical_alignment = match alignment {
            "superscript" => VerticalAlignment::Superscript,
            "subscript" => VerticalAlignment::Subscript,
            _ => VerticalAlignment::Baseline,
        };
    }

    /// Applies a child of the run's `<w:rPr>`.
    pub(super) fn apply(&mut self, start: &BytesStart<'_>, name: &str) {
        match name {
            "rFonts" => self.fonts.merge(&Fonts::read(start)),
            "sz" => {
                self.font_size =
                    (parse_f64(attribute(start, b"val"), 22.0) / 2.0).clamp(0.5, 1_638.0);
            }
            "b" => self.bold = toggle_value(start),
            "i" => self.italic = toggle_value(start),
            "u" => {
                self.underline = underline_value(start).unwrap_or(self.underline);
                self.look.apply(start, name);
            }
            "strike" | "dstrike" => self.line_through = toggle_value(start),
            "vertAlign" => {
                self.set_vertical_alignment(&attribute(start, b"val").unwrap_or_default());
            }
            "color" => {
                if let Some(value) = attribute(start, b"val") {
                    self.automatic_color = value == "auto";
                    self.fill = Paint::solid(if self.automatic_color {
                        "#000000".into()
                    } else {
                        color_from_hex(&value, "#000000")
                    });
                }
            }
            "vanish" => self.hidden = toggle_value(start),
            "caps" => self.capitals = toggle_value(start),
            "eastAsianLayout" => {
                // Word turns the run 90° to the left, and ignores `vert` on a
                // run that `combine` sets in two lines ([MS-OI29500] on
                // §17.3.2.10).
                let on = |key: &[u8]| {
                    attribute(start, key)
                        .is_some_and(|value| !matches!(value.as_str(), "0" | "false" | "off"))
                };
                self.horizontal_in_vertical = on(b"vert") && !on(b"combine");
            }
            _ => {
                self.look.apply(start, name);
            }
        }
    }

    /// Puts runs together that Word split only for its own bookkeeping, so
    /// that the characters on both sides of a split are kerned or joined.
    pub(super) fn joined(runs: Vec<Self>) -> Vec<Self> {
        let mut joined = Vec::<Self>::with_capacity(runs.len());
        for run in runs {
            match joined.last_mut() {
                Some(last) if last.goes_on_in(&run) => last.text.push_str(&run.text),
                _ => joined.push(run),
            }
        }
        joined
    }

    /// Whether pairs of its characters are kerned.
    pub(super) fn is_kerned(&self) -> bool {
        let size = self.font_size + self.shrunk;
        (self.look.kerning).is_some_and(|least| least > 0.0 && least <= size)
    }

    /// Which marks share an em in the language of the run.
    pub(super) fn pairs(&self) -> MarkPairs {
        self.look.pairs.unwrap_or_default()
    }

    /// Whether a run is the same as this one but for its text, and kerned.
    fn goes_on_in(&self, next: &Self) -> bool {
        let stands_for_text = |run: &Self| {
            run.object.is_none()
                && run.note.is_none()
                && run.ruby.is_none()
                && !run.is_number
                && !run.horizontal_in_vertical
                && !run.text.contains(is_private)
        };
        // Arabic letters join across such a split.
        (self.is_kerned() || (arabic::joins(&self.text) && arabic::joins(&next.text)))
            && stands_for_text(self)
            && stands_for_text(next)
            && self.style_id == next.style_id
            && self.fonts == next.fonts
            && self.look == next.look
            && (self.automatic_color, self.hidden) == (next.automatic_color, next.hidden)
            && (self.raised, self.shrunk) == (next.raised, next.shrunk)
            && self.with_text("").run == next.with_text("").run
    }

    /// Letters in a symbol font are that font's pictures; spaces that do not
    /// break and soft hyphens stay what they are.
    pub(super) fn show_pictures(&mut self) {
        let Some(font) = self
            .fonts
            .latin
            .as_deref()
            .filter(|font| is_symbol_font(font))
        else {
            return;
        };
        self.text = (self.text)
            .split_inclusive(['\u{a0}', '\u{ad}'])
            .map(|part| {
                let letters = part.trim_end_matches(['\u{a0}', '\u{ad}']);
                let shown = symbol_font_text(font, letters).unwrap_or_else(|| letters.to_owned());
                shown + &part[letters.len()..]
            })
            .collect();
    }

    /// Puts what the properties ask for into the IR's fields, once all of
    /// them are known.
    pub(super) fn settle(&mut self, theme: &Theme) {
        self.fonts = self.fonts.settled(theme);
        if self.look.complex == Some(true) || is_complex(&self.text) {
            if self.fonts.complex.is_some() {
                self.fonts.latin.clone_from(&self.fonts.complex);
                self.fonts.beyond_ascii.clone_from(&self.fonts.complex);
            }
            // Word goes by no other size where none is given for such text.
            self.font_size = self.look.complex_size.unwrap_or(10.0);
            self.bold = self.look.complex_bold.unwrap_or(false);
            self.italic = self.look.complex_italic.unwrap_or(false);
        }
        if let Some(Some(underline)) = &mut self.look.underline {
            underline.settle(theme);
        }
        let face = self.fonts.latin.as_deref().and_then(face_name);
        if let Some((family, bold, italic)) = face {
            let family = family.to_owned();
            self.bold |= bold;
            self.italic |= italic;
            self.fonts.latin = Some(family);
        }
        self.font_family = self.fonts.stack();
        let size = self.font_size;
        self.look.effects.settle(theme, size);
        match std::mem::take(&mut self.vertical_alignment) {
            VerticalAlignment::Baseline => {}
            VerticalAlignment::Superscript => self.raise(),
            VerticalAlignment::Subscript => {
                self.shrink();
                self.baseline_shift -= half_points(size * 0.1);
            }
        }
        if let Some(raised) = self.look.raised.take() {
            self.baseline_shift += raised;
            self.raised = raised;
        }
    }

    /// The runs of a paragraph as `balanceSingleByteDoubleByteWidth` has them:
    /// the spaces at its start and beside Japanese, Chinese or Korean text are
    /// half an em wide, and `<w:spacing>` counts twice for full-width
    /// characters.
    pub(super) fn balanced(mut runs: Vec<Self>) -> Vec<Self> {
        for run in &mut runs {
            run.look.wide_spacing = run.look.spacing.unwrap_or(0.0);
        }
        let characters = runs
            .iter()
            .flat_map(|run| run.text.chars())
            .collect::<Vec<_>>();
        let mut wide = vec![false; characters.len()];
        let mut start = 0;
        for spaces in characters.chunk_by(|a, b| (*a == ' ') == (*b == ' ')) {
            let end = start + spaces.len();
            let beside = |index: Option<usize>| {
                index
                    .and_then(|index| characters.get(index))
                    .is_some_and(|character| is_cjk(*character) && !is_private(*character))
            };
            let before = start.checked_sub(1);
            if spaces[0] == ' ' && (before.is_none() || beside(before) || beside(Some(end))) {
                wide[start..end].fill(true);
            }
            start = end;
        }
        let mut wide = wide.into_iter();
        let mut result = Vec::with_capacity(runs.len());
        for run in runs {
            let flags = wide.by_ref().take(run.text.chars().count());
            let flags = flags.collect::<Vec<_>>();
            if !flags.contains(&true) || run.ruby.is_some() {
                result.push(run);
                continue;
            }
            let mut characters = run.text.chars();
            for flags in flags.chunk_by(|a, b| a == b) {
                let text = characters.by_ref().take(flags.len()).collect::<String>();
                let mut piece = run.with_text(text);
                piece.look.half_spaces = flags[0];
                result.push(piece);
            }
        }
        result
    }

    /// The run in pieces, those of digits in the font of Latin letters, as Word
    /// shows them where it lacks the font for complex scripts.
    fn with_digits_apart(self) -> Vec<Self> {
        let characters = self.text.chars().collect::<Vec<_>>();
        let is_digit = |index: usize| (characters.get(index)).is_some_and(char::is_ascii_digit);
        let mut pieces = Vec::<(bool, String)>::new();
        for (index, &character) in characters.iter().enumerate() {
            let number = is_digit(index)
                || matches!(character, '.' | ',')
                    && index > 0
                    && is_digit(index - 1)
                    && is_digit(index + 1);
            match pieces.last_mut() {
                Some((last, text)) if *last == number => text.push(character),
                _ => pieces.push((number, character.into())),
            }
        }
        if !pieces.iter().any(|(number, _)| *number) {
            return vec![self];
        }
        let piece = |(number, text): (bool, String)| {
            let mut run = self.with_text(text);
            if number {
                run.fonts.complex.clone_from(&self.fonts.latin);
            }
            run
        };
        pieces.into_iter().map(piece).collect()
    }

    /// The run in the pieces that one font each draws, or the run alone: those
    /// of ASCII, of other scripts, and of East Asian ones where the Latin
    /// font would draw these too.
    pub(super) fn by_font(self, theme: &Theme) -> Vec<Self> {
        let lacks_font =
            (self.fonts.complex.as_ref()).is_some_and(|font| theme.missing_complex.contains(font));
        if self.look.complex == Some(true)
            && self.note.is_none()
            && lacks_font
            && !self.fonts.settled(theme).missing
        {
            return self.with_digits_apart();
        }
        let fonts = self.fonts.settled(theme);
        let beyond = fonts.beyond_ascii.is_some() && fonts.beyond_ascii != fonts.latin;
        let doubles = fonts.east_asian.is_some()
            && fonts.east_asian != fonts.latin
            && fonts.latin.as_deref().is_some_and(is_for_east_asian);
        if !(beyond || doubles)
            || self.text.is_ascii()
            || self.note.is_some()
            || self.look.complex == Some(true)
            || is_complex(&self.text)
        {
            return vec![self];
        }
        let mut pieces = Vec::<(Script, String)>::new();
        for character in self.text.chars() {
            let script = if fonts.draws_east_asian(character) {
                Script::EastAsian
            } else if character > '\u{a0}' && character != '\u{2011}' && !is_private(character) {
                Script::BeyondAscii
            } else {
                Script::Ascii
            };
            match pieces.last_mut() {
                Some((last, text)) if *last == script => text.push(character),
                _ => pieces.push((script, character.into())),
            }
        }
        let piece = |(script, text): (Script, String)| {
            let mut run = self.with_text(text);
            match script {
                Script::BeyondAscii if beyond => {
                    run.fonts.latin.clone_from(&self.fonts.beyond_ascii);
                }
                Script::EastAsian if doubles => {
                    run.fonts.latin.clone_from(&self.fonts.east_asian);
                }
                _ => {}
            }
            run
        };
        pieces.into_iter().map(piece).collect()
    }

    /// The run in the pieces that small capitals set in two sizes, or the run
    /// alone.
    pub(super) fn small_capitals(self) -> Vec<Self> {
        if self.look.small_capitals != Some(true) || self.capitals {
            return vec![self];
        }
        let mut pieces = Vec::<(bool, String)>::new();
        for character in self.text.chars() {
            let small = match character {
                // A space goes with the letter before it.
                ' ' => pieces.last().is_some_and(|(small, _)| *small),
                _ => character.is_lowercase(),
            };
            match pieces.last_mut() {
                Some((last, text)) if *last == small => text.push(character),
                _ => pieces.push((small, character.into())),
            }
        }
        // Four fifths of the size, to half a point.
        let size = half_points(self.font_size * 0.8);
        let piece = |(small, text): (bool, String)| {
            let mut run = self.with_text(text);
            if small {
                run.text = run.text.to_uppercase();
                run.shrunk += run.font_size - size;
                run.font_size = size;
            }
            run
        };
        pieces.into_iter().map(piece).collect()
    }

    /// The same formatting with other text.
    pub(super) fn with_text(&self, text: impl Into<String>) -> Self {
        let mut run = Self {
            run: TextRun {
                text: String::new(),
                ..self.run.clone()
            },
            fonts: self.fonts.clone(),
            look: self.look.clone(),
            note: self.note.clone(),
            ruby: self.ruby.clone(),
            style_id: self.style_id.clone(),
            seam: 0.0,
            ..*self
        };
        run.text = text.into();
        run
    }

    pub(super) fn into_text_run(self) -> TextRun {
        let mut run = self.run;
        if let Some(drawn) =
            (self.fonts.latin.as_deref()).and_then(|font| drawn_as(font, &run.text))
        {
            drawn.font_family.clone_into(&mut run.font_family);
            run.baseline_shift += run.font_size * drawn.raised;
            run.font_size *= drawn.scale;
        }
        run
    }

    pub(super) fn same_look(&self, other: &Self) -> bool {
        self.font_family == other.font_family
            && (self.font_size - other.font_size).abs() < 1e-9
            && self.bold == other.bold
            && self.italic == other.italic
            && self.underline == other.underline
            && self.line_through == other.line_through
            && self.fill == other.fill
            && (self.baseline_shift - other.baseline_shift).abs() < 1e-9
            && self.look == other.look
            && self.object.is_none()
            && self.ruby.is_none()
            && other.ruby.is_none()
            && other.object.is_none()
            && self.note == other.note
    }

    /// Makes the run a superscript.
    pub(super) fn raise(&mut self) {
        let name = self.font_family.split(',').next().unwrap_or_default();
        let share = match plain_name(name).as_str() {
            "calibri" => 0.34,
            "cambria" => 0.23,
            "palatinolinotype" => 0.273,
            _ => 0.349,
        };
        self.baseline_shift += half_points(self.font_size * share);
        self.shrink();
    }

    /// Makes the letters as small as those of a superscript or a subscript,
    /// on a line as tall as before.
    fn shrink(&mut self) {
        let size = self.font_size;
        let name = self.font_family.split(',').next().unwrap_or_default();
        self.font_size = half_points(size * small_share(&plain_name(name)));
        self.shrunk = size - self.font_size;
    }

    /// How wide a character that fills an em is at the start of `runs`.
    pub(super) fn character_width(runs: &[Self]) -> Option<f64> {
        let first = runs.iter().position(|run| !run.text.is_empty())?;
        let run = &runs[first];
        let spacing = run.look.spacing.unwrap_or(0.0) + run.look.wide_spacing;
        let width = run.font_size * run.look.scale.unwrap_or(1.0);
        let Some((target, _)) = &run.look.fit else {
            return Some(width + spacing);
        };
        // The text is spread out or made narrower to be as wide as asked.
        let (mut natural, mut count) = (0.0, 0.0);
        for run in runs[first..]
            .iter()
            .take_while(|next| next.look.fit == run.look.fit)
        {
            let measure = run.measure();
            for character in run.text.chars() {
                natural += measure.natural(character);
                count += 1.0;
            }
        }
        Some(if *target > natural && count > 1.0 {
            width + (target - natural) / (count - 1.0)
        } else {
            width * target / natural.max(0.01)
        })
    }

    /// Measures the characters of the run.
    pub(super) fn measure(&self) -> Measure {
        Measure {
            metrics: FontMetrics::of(&self.font_family)
                .bold(self.bold)
                .italic(self.italic),
            size: self.font_size,
            scale: self.look.scale.unwrap_or(1.0),
            spacing: self.look.spacing.unwrap_or(0.0),
            wide_spacing: self.look.wide_spacing,
            prefers_east_asian: self.fonts.prefers_east_asian == Some(true),
            pictures: self.fonts.latin.as_deref().is_some_and(is_symbol_font),
            own_signs: self.fonts.latin.as_deref().is_some_and(has_pictures),
            kerned: self.is_kerned(),
            half_spaces: self.look.half_spaces,
            proportional_digits: self.look.proportional_digits == Some(true),
        }
    }

    /// How tall a line of the run's text is, and how far below its top the
    /// baseline sits. A run of Japanese is as tall as its Japanese font.
    pub(super) fn line_height(&self, japanese: bool) -> (f64, f64) {
        let (above, below) = self.reach(japanese, Stands::Baseline);
        (above + below, above)
    }

    /// How far the run's text reaches above and below the line that it
    /// `stands` on.
    pub(super) fn reach(&self, japanese: bool, stands: Stands) -> (f64, f64) {
        let (above, below) = self.edges(japanese);
        // Raised text reaches further up, and less far down.
        let offset = self.raised - stands.offset(above, below);
        ((above + offset).max(0.0), (below - offset).max(0.0))
    }

    /// Whether its font has no Arabic letters, and Word takes those of Arial.
    fn lacks_arabic(&self) -> bool {
        (self.fonts.latin.as_deref()).is_some_and(|font| arabic::is_lacked_by(&plain_name(font)))
    }

    /// Whether it has Arabic letters, and all their widths are known.
    pub(super) fn joins_as_known(&self) -> bool {
        arabic::joins(&self.text) && (self.lacks_arabic() || self.measure().knows_arabic())
    }

    /// The same of one of its characters, in the font that draws it.
    pub(super) fn reach_of(&self, character: char, stands: Stands) -> (f64, f64) {
        let is_lacking = arabic::is_letter(character) && self.lacks_arabic();
        if is_lacking {
            let mut run = self.with_text(character);
            run.fonts.latin = Some("Arial".to_owned());
            return run.reach(false, stands);
        }
        if ('\u{1f000}'..='\u{1ffff}').contains(&character)
            && !self.fonts.latin.as_deref().is_some_and(has_pictures)
        {
            // An emoji comes from a font that is taller than most.
            let mut run = self.with_text(character);
            run.fonts.latin = Some("Segoe UI Symbol".to_owned());
            run.fonts.missing = false;
            return run.reach(false, stands);
        }
        if ('\u{f020}'..='\u{f0ff}').contains(&character)
            && !self.fonts.latin.as_deref().is_some_and(is_symbol_font)
        {
            // A sign of a symbol font that the computer lacks makes its line
            // as tall as Arial Unicode MS, in which Word looks for it.
            if (self.fonts.latin.as_deref()).is_some_and(|font| !is_known(font)) {
                let size = self.font_size + self.shrunk;
                let (above, below) = (1.069 * size, 0.271 * size);
                let offset = self.raised - stands.offset(above, below);
                return ((above + offset).max(0.0), (below - offset).max(0.0));
            }
            return self.reach(false, stands);
        }
        self.reach(self.fonts.draws_east_asian(character), stands)
    }

    /// How far above the baseline the rule over the notes of a page stands.
    pub(super) fn dash_height(&self) -> f64 {
        let font = self.fonts.latin.as_deref().unwrap_or("Calibri");
        let share = match font {
            name if name.starts_with("Aptos") => 0.333,
            name if name.starts_with("Noto") => 0.293,
            name if name.starts_with("Calibri") => 0.216,
            _ => 0.228,
        };
        self.font_size * share
    }

    /// How far `w:position` raises what stands in the run.
    pub(super) fn raised(&self) -> f64 {
        self.raised
    }

    /// How far below its line the baseline of the run's text sits.
    pub(super) fn offset(&self, japanese: bool, stands: Stands) -> f64 {
        let (above, below) = self.edges(japanese);
        stands.offset(above, below)
    }

    /// How far a line of the run's text reaches above and below its baseline.
    fn edges(&self, japanese: bool) -> (f64, f64) {
        let font = if japanese {
            self.fonts.east_asian.as_ref().or(self.fonts.latin.as_ref())
        } else {
            self.fonts.latin.as_ref().or(self.fonts.east_asian.as_ref())
        };
        let (height, ascent) = line_of(
            font.filter(|_| !self.fonts.missing || japanese)
                .map_or("Calibri", String::as_str),
            self.bold,
            self.italic,
        );
        let size = self.font_size + self.shrunk;
        // The number of a list item makes its line taller above the text, but
        // not below it.
        let height = if self.is_number { ascent } else { height };
        // The box around a run takes its lines above and below.
        let border = match &self.look.border {
            Some(Some(line)) => line.width,
            _ => 0.0,
        };
        (size * ascent + border, size * (height - ascent) + border)
    }
}

impl Run {
    /// How much room the box around the run takes at each end.
    pub(super) fn edge(&self) -> f64 {
        match &self.look.border {
            Some(Some(line)) => line.width + line.space,
            _ => 0.0,
        }
    }
}

/// The symbols that Latin fonts have too, and that Word sets in those unless
/// the run says otherwise: “№”, arrows, mathematical signs and shapes.
pub(super) fn is_shared_symbol(character: char) -> bool {
    matches!(character,
        '\u{2103}'..='\u{2109}' | 'ℓ' | '№' | 'Ω' | '℮' | '⅓'..='⅞' | '←'..='↕' | '↨'
        | '∂' | '∆' | '∏' | '∑' | '−' | '∕' | '∙' | '√' | '∞' | '∟' | '∩' | '∫' | '≈' | '≠'
        | '≡' | '≤' | '≥' | '⌂' | '⌐' | '⌠' | '⌡' | '─'..='╬' | '▀'..='▓' | '■' | '□' | '▪'
        | '▫' | '▬' | '▲' | '►' | '▼' | '◄' | '◊' | '○' | '●' | '◘' | '◙' | '◦' | '☺'..='☼'
        | '♀' | '♂' | '♠' | '♣' | '♥' | '♦' | '♪' | '♫')
}

/// `<w:textAlignment>`: what the characters and pictures of a line have at
/// one height.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Stands {
    #[default]
    Baseline,
    Top,
    Center,
    Bottom,
}

impl Stands {
    /// How far below that height the baseline sits of what reaches `above`
    /// and `below` its baseline.
    pub(super) fn offset(self, above: f64, below: f64) -> f64 {
        match self {
            Self::Baseline => 0.0,
            Self::Top => above,
            Self::Center => (above - below) / 2.0,
            // Halfway between the baselines and the lower edges, as Word
            // sets them.
            Self::Bottom => -below / 2.0,
        }
    }
}

/// How wide the characters of a run are.
#[derive(Clone, Copy)]
pub(super) struct Measure {
    metrics: FontMetrics,
    size: f64,
    scale: f64,
    spacing: f64,
    wide_spacing: f64,
    prefers_east_asian: bool,
    /// The font is a symbol font, which draws every character itself.
    pictures: bool,
    /// The font has boxes to tick and stars of its own.
    own_signs: bool,
    kerned: bool,
    half_spaces: bool,
    proportional_digits: bool,
}

impl Measure {
    /// The width of a character without the spacing after it.
    pub(super) fn natural(&self, character: char) -> f64 {
        let share = if character == ' ' && self.half_spaces {
            0.5
        } else if let Some(width) = self
            .proportional_digits
            .then(|| self.metrics.proportional_digit(character))
            .flatten()
        {
            width
        } else if self.pictures {
            self.metrics.advance_in(character, false)
        } else if is_shared_mark(character)
            || is_shared_symbol(character)
            || (self.own_signs && is_picture(character))
        {
            self.metrics.advance_in(character, self.prefers_east_asian)
        } else {
            self.metrics.advance(character)
        };
        self.size * share * self.scale
    }

    pub(super) fn advance(&self, character: char) -> f64 {
        let natural = self.natural(character);
        if natural <= 0.0 {
            return 0.0;
        }
        let more = if self.wide_spacing != 0.0 && self.is_full_width(character) {
            self.wide_spacing
        } else {
            0.0
        };
        (natural + self.spacing + more).max(0.0)
    }

    /// Whether the character fills an em, as kanji do and, in a font that is
    /// not proportional, kana.
    pub(super) fn is_full_width(&self, character: char) -> bool {
        let ideograph =
            matches!(character, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..);
        let em = self.size * self.scale;
        ideograph || (!self.metrics.is_proportional() && self.natural(character) > 0.99 * em)
    }

    /// What kerning adds between two characters.
    pub(super) fn between(&self, first: char, second: char) -> f64 {
        if self.kerned {
            self.size * self.scale * self.metrics.kerning(first, second)
        } else {
            0.0
        }
    }

    pub(super) fn text(&self, text: &str) -> f64 {
        self.joined(text)
            .into_iter()
            .map(|character| self.advance(character))
            .sum()
    }

    /// As [`FontMetrics::joined`].
    pub(super) fn joined(&self, text: &str) -> Vec<char> {
        self.metrics.joined(text)
    }

    /// Whether another font would set the text at another width.
    pub(super) fn gives_width(&self, text: &str) -> bool {
        self.metrics.gives_width(text)
            || ((self.scale - 1.0).abs() > 1e-6 && text.chars().any(|c| !c.is_whitespace()))
    }

    /// As [`FontMetrics::knows_arabic`].
    fn knows_arabic(&self) -> bool {
        self.metrics.knows_arabic()
    }

    pub(super) fn is_far_apart(&self) -> bool {
        self.metrics.is_far_apart()
    }

    pub(super) fn is_spaced(&self) -> bool {
        self.spacing.abs() > 1e-6
    }
}

/// Whether all the letters of a text are of a script that Word calls complex:
/// Hebrew, Arabic, the scripts of India, Thai and others.
fn is_complex(text: &str) -> bool {
    let mut letters = text
        .chars()
        .filter(|character| character.is_alphabetic())
        .peekable();
    letters.peek().is_some()
        && letters.all(|character| {
            matches!(character, '\u{590}'..='\u{8ff}' | '\u{900}'..='\u{eff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}')
        })
}
