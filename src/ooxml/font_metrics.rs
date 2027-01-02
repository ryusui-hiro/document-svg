//! How wide the fonts of Office documents set their text, and how tall a line
//! of each is.
//!
//! The proportional Japanese ones (ＭＳ Ｐゴシック, ＭＳ Ｐ明朝, the HGP fonts)
//! set kana and punctuation narrower than the full em that other Japanese
//! fonts give them, by a sixth on average, and Latin fonts differ by as much
//! from one another. Counted with the widths of another font, their text wraps
//! where Office does not wrap it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::LazyLock;

use skrifa::instance::{LocationRef, Size};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};
use unicode_normalization::UnicodeNormalization;

use super::{arabic, text_advance_factor};

/// The widths, one face a line; the file says how it is written.
const WIDTHS: &str = include_str!("font_widths.txt");

/// The pairs of characters that kerning moves, one face a line.
const KERNING: &str = include_str!("font_kerning.txt");

/// A kana that no table lists, as a share of the font size, in a font that
/// sets them at their own widths.
const OTHER_PROPORTIONAL: f64 = 0.85;

/// A file that says it has more signs than this has made them up.
const MOST_SIGNS: usize = 200_000;

/// One face of a font.
struct Face {
    /// The advance of each character from a space to `~`, as shares of the
    /// font size.
    letters: [f64; 95],
    others: HashMap<char, f64>,
    /// The ascent, the descent and the external leading of a line.
    line: (f64, f64, f64),
    units: f64,
    /// How much closer or further apart kerning sets a pair, where that is
    /// known.
    pairs: Option<HashMap<(char, char), f64>>,
    /// Those pairs count for the same letters with accents, too.
    accents: bool,
}

/// The faces of one font: regular, bold, italic and bold italic.
struct Family {
    faces: [Option<Face>; 4],
    /// A Japanese, Chinese or Korean font.
    east_asian: bool,
    /// An East Asian font that sets kana at their own widths.
    proportional: bool,
    /// A Latin font with other widths than those that computers draw in the
    /// place of a font they lack.
    apart: bool,
    /// A font with the letters of Arial, all of them as much narrower.
    like_arial: bool,
    /// A font whose letters are an eighth narrower or wider than Arial's.
    far_apart: bool,
}

impl Family {
    /// The face for a style, or the nearest one that is known.
    fn face(&self, bold: bool, italic: bool) -> &Face {
        let index = usize::from(bold) + 2 * usize::from(italic);
        [index, index & 1, index & 2, 0, 1, 2, 3]
            .into_iter()
            .find_map(|index| self.faces[index].as_ref())
            .expect("every font has a face")
    }
}

impl Face {
    fn parse(units: f64, line: &str, letters: &str, others: &str) -> Self {
        let number = |value: &str| value.parse::<f64>().unwrap_or(0.0) / units;
        let mut widths = [0.5; 95];
        for (width, value) in widths.iter_mut().zip(letters.split(' ')) {
            *width = number(value);
        }
        let mut line = line.split(' ').map(number);
        let mut next = || line.next().unwrap_or(0.0);
        Self {
            letters: widths,
            // The first of them can be a no-break space, so that only a plain
            // space parts them.
            others: others
                .split(' ')
                .filter_map(|entry| {
                    let mut rest = entry.chars();
                    let character = rest.next()?;
                    Some((character, number(rest.as_str())))
                })
                .collect(),
            line: (next(), next(), next()),
            units,
            pairs: None,
            accents: false,
        }
    }

    /// Measures a TrueType or OpenType font. `None` for what is not one.
    fn measure(data: &[u8]) -> Option<Self> {
        let font = FontRef::new(data).ok()?;
        let units = f64::from(font.head().ok()?.units_per_em().max(1));
        let advances = font.glyph_metrics(Size::unscaled(), LocationRef::default());
        let mut others = font
            .charmap()
            .mappings()
            .take(MOST_SIGNS)
            .filter_map(|(code, glyph)| {
                // The signs of a symbol font stand in the private area.
                let code = if (0xf020..=0xf0ff).contains(&code) {
                    code - 0xf000
                } else {
                    code
                };
                let advance = f64::from(advances.advance_width(glyph)?) / units;
                Some((char::from_u32(code)?, advance))
            })
            .collect::<HashMap<_, _>>();
        let known = (' '..='~')
            .filter_map(|letter| others.get(&letter).copied())
            .collect::<Vec<_>>();
        #[allow(clippy::cast_precision_loss)]
        let usual = known.iter().sum::<f64>() / known.len().max(1) as f64;
        let mut letters = [if known.is_empty() { 0.5 } else { usual }; 95];
        for (width, letter) in letters.iter_mut().zip(' '..='~') {
            if let Some(known) = others.remove(&letter) {
                *width = known;
            }
        }
        // As Windows works out a line: what the font says of its reach there,
        // and as much more as its other table asks for.
        let share = |value: i16| f64::from(value) / units;
        let (ascent, descent, gap) = font.hhea().map_or((0.0, 0.0, 0.0), |table| {
            (
                share(table.ascender().to_i16()),
                -share(table.descender().to_i16()),
                share(table.line_gap().to_i16()),
            )
        });
        let line = match font.os2() {
            // A font can ask for the measures that its makers meant.
            Ok(table) if table.fs_selection().bits() & 0x80 != 0 && table.s_typo_ascender() > 0 => {
                (
                    share(table.s_typo_ascender()),
                    -share(table.s_typo_descender()),
                    share(table.s_typo_line_gap()).max(0.0),
                )
            }
            Ok(table) if table.us_win_ascent() > 0 => {
                let up = f64::from(table.us_win_ascent()) / units;
                let down = f64::from(table.us_win_descent()) / units;
                (up, down, (gap - (up + down - ascent - descent)).max(0.0))
            }
            _ => (ascent, descent, gap.max(0.0)),
        };
        let sound = |value: f64| (0.0..=10.0).contains(&value);
        (sound(line.0) && sound(line.1) && sound(line.2) && line.0 + line.1 > 0.1).then_some(Self {
            letters,
            others,
            line,
            units,
            pairs: None,
            accents: false,
        })
    }

    fn letter(&self, character: char) -> Option<f64> {
        self.letters
            .get((character as usize).checked_sub(0x20)?)
            .copied()
    }

    /// The width that a letter the table lacks has in Arial, as much wider
    /// or narrower as the letters of this face are.
    fn estimate(&self, character: char) -> Option<f64> {
        let other = built("arial")?.face(false, false);
        let letters = |face: &Self| -> Option<f64> { ('a'..='z').map(|c| face.letter(c)).sum() };
        Some(other.advance(character)? * letters(self)? / letters(other)?)
    }

    /// The width of a character that the face is known to hold.
    fn advance(&self, character: char) -> Option<f64> {
        if let Some(width) = self
            .letter(character)
            .or_else(|| self.others.get(&character).copied())
        {
            return Some(width);
        }
        // The table leaves out letters that are as wide without their accent.
        let base = character.nfd().next()?;
        (base != character).then(|| self.letter(base))?
    }
}

/// The fonts, and which of them each name means.
struct Fonts {
    families: Vec<Family>,
    names: HashMap<&'static str, usize>,
}

static FONTS: LazyLock<Fonts> = LazyLock::new(|| {
    let mut fonts = Fonts {
        families: Vec::new(),
        names: HashMap::new(),
    };
    for entry in WIDTHS.lines().filter(|line| !line.starts_with('#')) {
        let mut fields = entry.splitn(6, '|');
        let mut next = || fields.next().unwrap_or_default();
        let (names, style, units) = (next(), next(), next().parse().unwrap_or(1_000.0));
        let face = Face::parse(units, next(), next(), next());
        let first = names.split(',').next().unwrap_or_default();
        let family = *fonts.names.entry(first).or_insert_with(|| {
            fonts.families.push(Family {
                faces: [None, None, None, None],
                east_asian: is_japanese(first) || is_chinese_or_korean(first),
                proportional: face.others.contains_key(&'と'),
                apart: false,
                like_arial: false,
                far_apart: false,
            });
            fonts.families.len() - 1
        });
        for name in names.split(',') {
            fonts.names.insert(name, family);
        }
        let style = "rbiz".find(style).unwrap_or(0);
        fonts.families[family].faces[style] = Some(face);
    }
    for entry in KERNING.lines().filter(|line| !line.starts_with('#')) {
        let mut fields = entry.splitn(3, '|');
        let mut next = || fields.next().unwrap_or_default();
        let (name, styles, list) = (next(), next(), next());
        let Some(&family) = fonts.names.get(name) else {
            continue;
        };
        let pairs = list
            .split(' ')
            .filter_map(|pair| {
                let mut rest = pair.chars();
                let mut next = || rest.next().map(|sign| if sign == '␣' { ' ' } else { sign });
                let (first, second) = (next()?, next()?);
                let change = rest.as_str().parse::<f64>().ok()?;
                Some(((first, second), change / 2_048.0))
            })
            .collect::<HashMap<_, _>>();
        for style in styles.chars().filter_map(|style| "rbiz".find(style)) {
            if let Some(face) = &mut fonts.families[family].faces[style] {
                face.pairs = Some(pairs.clone());
                face.accents = styles.ends_with('+');
            }
        }
    }
    let usual = ["arial", "timesnewroman", "couriernew"].map(|name| {
        fonts
            .names
            .get(name)
            .map(|&family| fonts.families[family].face(false, false).letters)
    });
    for family in fonts
        .families
        .iter_mut()
        .filter(|family| !family.east_asian)
    {
        let letters = family.face(false, false).letters;
        if let Some(arial) = usual[0] {
            let total = |letters: &[f64; 95]| letters.iter().sum::<f64>();
            let scale = total(&arial) / total(&letters).max(1e-6);
            family.like_arial = are_alike(&arial, &letters.map(|letter| letter * scale));
            family.far_apart = !(0.89..=1.14).contains(&scale);
        }
        family.apart = !usual
            .iter()
            .flatten()
            .any(|usual| are_alike(usual, &letters));
    }
    fonts
});

thread_local! {
    /// The fonts that the document at hand holds itself, by their plain names.
    static HELD: RefCell<Vec<(String, Rc<Family>)>> = const { RefCell::new(Vec::new()) };
}

/// Fonts that most computers have, or another one as wide.
const EVERYWHERE: [&str; 6] = [
    "arial",
    "timesnewroman",
    "couriernew",
    "calibri",
    "cambria",
    "symbol",
];

/// While it lives, text is measured with the fonts that a document holds,
/// where they are none of those known here.
pub(crate) struct HeldFonts {
    before: Vec<(String, Rc<Family>)>,
}

impl HeldFonts {
    /// The fonts of a document: of each face the name, whether it is bold and
    /// slanted, and its file.
    pub(crate) fn hold<'a>(
        faces: impl IntoIterator<Item = (&'a str, bool, bool, &'a [u8])>,
    ) -> Self {
        let mut fonts = Vec::<(String, Family)>::new();
        for (name, bold, italic, data) in faces {
            let name = plain_name(name);
            let Some(face) = Face::measure(data) else {
                continue;
            };
            let at = fonts
                .iter()
                .position(|(known, _)| *known == name)
                .unwrap_or_else(|| {
                    let family = Family {
                        faces: [None, None, None, None],
                        east_asian: face.others.contains_key(&'と')
                            || face.others.contains_key(&'的'),
                        apart: true,
                        like_arial: false,
                        far_apart: false,
                        proportional: face.others.get(&'と').is_some_and(|width| *width < 0.99),
                    };
                    fonts.push((name, family));
                    fonts.len() - 1
                });
            fonts[at].1.faces[usize::from(bold) + 2 * usize::from(italic)] = Some(face);
        }
        let fonts = fonts
            .into_iter()
            .map(|(name, family)| (name, Rc::new(family)))
            .collect();
        Self {
            before: HELD.replace(fonts),
        }
    }
}

impl Drop for HeldFonts {
    fn drop(&mut self) {
        HELD.replace(std::mem::take(&mut self.before));
    }
}

/// A font whose measures are known.
#[derive(Clone, Copy)]
enum Known {
    Built(&'static Family),
    /// One that the document holds.
    Held(usize),
}

impl Known {
    fn with<T>(self, tell: impl FnOnce(&Family) -> T) -> T {
        match self {
            Self::Built(family) => tell(family),
            Self::Held(at) => {
                let held = HELD.with_borrow(|fonts| fonts.get(at).map(|(_, font)| font.clone()));
                match held {
                    Some(family) => tell(&family),
                    None => tell(MISSING.expect("Calibri is among the fonts")),
                }
            }
        }
    }
}

/// Whether two fonts set most letters and digits as wide, so that text in one
/// is as long in the other.
fn are_alike(usual: &[f64; 95], other: &[f64; 95]) -> bool {
    let (mut all, mut differing) = (0.0, 0.0);
    for character in (b'a'..=b'z').chain(b'0'..=b'9').chain([b' ']) {
        let place = usize::from(character - b' ');
        all += usual[place];
        differing += (usual[place] - other[place]).abs();
    }
    differing < 0.02 * all
}

fn family(plain_name: &str) -> Option<Known> {
    built(plain_name).map(Known::Built).or_else(|| {
        HELD.with_borrow(|fonts| fonts.iter().position(|(name, _)| name == plain_name))
            .map(Known::Held)
    })
}

fn built(plain_name: &str) -> Option<&'static Family> {
    let fonts = &*FONTS;
    fonts
        .names
        .get(plain_name)
        .map(|&index| &fonts.families[index])
}

#[derive(Clone, Copy)]
enum Metrics {
    Known(Known),
    /// Another East Asian font, whose letters are not known.
    EastAsian,
}

/// Symbols that a Japanese font sets a full em wide and a Latin one does not.
fn is_wide_symbol(character: char) -> bool {
    matches!(
        character,
        '×' | '÷' | '±' | '¶' | '§' | '°' | '´' | '¨' | '\u{0391}'..='\u{03c9}' | '\u{0401}'..='\u{0451}'
        | '\u{2010}'..='\u{2026}' | '\u{2030}'..='\u{203b}' | '\u{2100}'..='\u{2bff}'
    )
}

/// The marks that Latin fonts and East Asian ones both have, and that Word
/// sets in the Latin font unless the run says otherwise.
pub(crate) fn is_shared_mark(character: char) -> bool {
    matches!(
        character,
        '\u{a0}'..='\u{52f}' | '\u{2010}'..='\u{2026}' | '\u{2030}' | '\u{20ac}' | '™'
    )
}

/// Whether Office sets a character in the font for East Asian text: kana,
/// ideographs, full-width forms, and the symbols that are as wide.
pub(crate) fn is_east_asian(character: char) -> bool {
    matches!(u32::from(character),
        0x1100..=0x11FF
        | 0x2E80..=0x9FFF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7FF
        | 0xE000..=0xFAFF
        | 0xFE10..=0xFE6F
        | 0xFF00..=0xFFEF
        | 0x1F100..=0x1F2FF
        | 0x20000..=0x3FFFF)
        || (is_wide_symbol(character) && !matches!(character, '\u{2010}'..='\u{2015}'))
}

/// The font for Latin letters, what looks like it where that is missing, and
/// then the font for East Asian text with others of its kind: without one in
/// between, Arial beside ＭＳ 明朝 becomes a font with serifs.
pub(crate) fn stack_of(latin: &str, east_asian: &str) -> String {
    before(latin, &with_fallback(east_asian))
}

/// `latin` and what looks like it, and then `others`, a whole list of fonts.
pub(crate) fn before(latin: &str, others: &str) -> String {
    // The name of a kind would end the search for a font.
    let latin = [", sans-serif", ", serif", ", monospace"]
        .iter()
        .find_map(|kind| latin.strip_suffix(kind))
        .unwrap_or(latin);
    let usual = match with_fallback(latin).strip_prefix(latin) {
        Some(", sans-serif") => ["Arial", "'Liberation Sans'"],
        Some(", serif") => ["Times New Roman", "'Liberation Serif'"],
        Some(", monospace") => ["Courier New", "'Liberation Mono'"],
        _ => return format!("{latin}, {others}"),
    };
    let mut stack = latin.to_owned();
    for name in usual {
        if !name.eq_ignore_ascii_case(latin.trim_matches(['\'', '"'])) {
            stack.push_str(", ");
            stack.push_str(name);
        }
    }
    stack + ", " + others
}

/// How far below the baseline a font has its underline, and how thick it is,
/// as shares of the font size.
pub(crate) fn underline_of(font_family: &str, bold: bool) -> (f64, f64) {
    let name = font_family.split(',').next().unwrap_or_default();
    match plain_name(name).as_str() {
        "arial" | "arialmt" | "arialnarrow" | "helvetica" => {
            (0.106, if bold { 0.105 } else { 0.073 })
        }
        "timesnewroman" | "times" => (0.109, if bold { 0.095 } else { 0.049 }),
        "calibri" | "calibrilight" | "carlito" => (0.113, 0.0654),
        "cambria" | "caladea" => (0.075, 0.05),
        "couriernew" | "courier" => (0.233, if bold { 0.1 } else { 0.041 }),
        "verdana" => (0.091, if bold { 0.105 } else { 0.059 }),
        "tahoma" => (0.077, 0.0625),
        "georgia" => (0.088, if bold { 0.06 } else { 0.047 }),
        "aptos" | "aptosdisplay" => (0.04, 0.025),
        "comicsansms" => (0.125, 0.083),
        name if built(name).is_some_and(|family| family.east_asian) => (0.142, 0.055),
        _ => (0.105, 0.055),
    }
}

/// Whether a character is Japanese, Chinese or Korean whatever font it is in:
/// not a Cyrillic or a Greek letter, nor an apostrophe, which such fonts have
/// too.
pub(crate) fn is_cjk(character: char) -> bool {
    is_east_asian(character) && !is_shared_mark(character) && !is_greek(character)
}

fn is_greek(character: char) -> bool {
    matches!(character, '\u{370}'..='\u{3ff}')
}

/// How tall a line of one font is, and how far below its top the baseline
/// sits, as shares of the font size: the font's own ascent and descent, with
/// the three tenths more that Word gives East Asian fonts.
pub(crate) fn line_of(font_family: &str, bold: bool, italic: bool) -> (f64, f64) {
    let name = plain_name(font_family.split(',').next().unwrap_or_default());
    if let Some(family) = family(&name) {
        return family.with(|family| {
            let face = family.face(bold, italic);
            let (ascent, descent, leading) = face.line;
            // Arial Unicode MS counts by the characters that it has.
            if family.east_asian || name == "arialunicodems" {
                let height = ascent + descent;
                // Word rounds it down to a unit of the font.
                (
                    (height * 1.3 * face.units + 1e-6).floor() / face.units,
                    ascent + height * 0.15,
                )
            } else {
                // The external leading stands above the text.
                (ascent + descent + leading, ascent + leading)
            }
        });
    }
    match name.as_str() {
        // Word shows Microsoft YaHei for them.
        _ if is_gone(&name) => line_of("microsoftyahei", bold, italic),
        "symbol" => (1.225, 1.005),
        "wingdings" | "wingdings2" | "wingdings3" | "webdings" => (1.109, 0.899),
        _ if is_japanese(&name) || is_chinese_or_korean(&name) => (1.3, 1.009),
        _ => (1.15, 0.938),
    }
}

/// Whether a font, by its [`plain_name`], is one of the Chinese ones that
/// Windows has not had since Vista.
pub(crate) fn is_gone(name: &str) -> bool {
    name.ends_with("_gb2312") || name.ends_with("_gbk")
}

/// How far a font reaches above the baseline and below it, as shares of the
/// font size.
pub(crate) fn reach_of(font_family: &str) -> (f64, f64) {
    let name = plain_name(font_family.split(',').next().unwrap_or_default());
    match family(&name) {
        Some(family) => {
            let (ascent, descent, _) = family.with(|family| family.face(false, false).line);
            (ascent, descent)
        }
        _ if is_japanese(&name) || is_chinese_or_korean(&name) => (0.859, 0.141),
        _ => (0.905, 0.212),
    }
}

/// How far text that Excel turns reaches above and below its baseline, as
/// measured in PDF files that it wrote: the space between lines stands above
/// the text, and the font's own descent is a little less in Latin fonts. The
/// third share is that space.
pub(crate) fn turned_reach(font_family: &str) -> (f64, f64, f64) {
    let name = plain_name(font_family.split(',').next().unwrap_or_default());
    let (ascent, descent) = reach_of(font_family);
    let (leading, east_asian) = family(&name).map_or_else(
        || (0.0, is_japanese(&name) || is_chinese_or_korean(&name)),
        |family| family.with(|family| (family.face(false, false).line.2, family.east_asian)),
    );
    let less = leading.max(if east_asian { 0.0 } else { 0.1 });
    (ascent + 2.0 * leading + 0.1, descent - less, leading)
}

/// Whether a font, by its [`plain_name`], is a Chinese or a Korean one.
fn is_chinese_or_korean(name: &str) -> bool {
    [
        "simsun",
        "simhei",
        "宋体",
        "黑体",
        "楷体",
        "仿宋",
        "等线",
        "kaiti",
        "fangsong",
        "dengxian",
        "yahei",
        "雅黑",
        "mingliu",
        "細明體",
        "標楷體",
        "dfkai",
        "jhenghei",
        "正黑體",
        "malgun",
        "맑은",
        "batang",
        "바탕",
        "gulim",
        "굴림",
        "dotum",
        "돋움",
        "gungsuh",
        "궁서",
        "sunextb",
    ]
    .iter()
    .any(|part| name.contains(part))
}

/// Whether a font, by its [`plain_name`], is a Japanese one.
fn is_japanese(name: &str) -> bool {
    [
        "明朝",
        "ゴシック",
        "mincho",
        "gothic",
        "メイリオ",
        "meiryo",
        "ヒラギノ",
        "hiragino",
        "教科書",
        "楷書",
        "行書",
        "ポップ",
        "角ゴ",
        "丸ゴ",
        "notosanscjk",
        "notosansjp",
        "notoserifcjk",
        "notoserifjp",
        "sourcehan",
        "源ノ",
        "小塚",
    ]
    .iter()
    .any(|part| name.contains(part))
        && ![
            "centurygothic",
            "franklingothic",
            "lettergothic",
            "newsgothic",
        ]
        .iter()
        .any(|part| name.contains(part))
        || name.starts_with("hg")
        || name.starts_with("biz")
}

/// The font that Office shows in place of one that the computer lacks.
static MISSING: LazyLock<Option<&'static Family>> = LazyLock::new(|| built("calibri"));

/// Word takes a sign that the font of the text lacks from Cambria Math, or a
/// box to tick, a star and the like from Segoe UI Symbol.
static SIGNS: LazyLock<[Option<&'static Family>; 2]> =
    LazyLock::new(|| ["cambriamath", "segoeuisymbol"].map(built));

/// The signs that most fonts of Windows have themselves.
const COMMON_SIGNS: &str = "‗•‼‾⁄←↑→↓↔↕↨∂∆∏∑−∕∙√∞∟∩∫≈≠≡≤≥⌂⌐⌠⌡■□▪▫▬▲►▼◄◊○●◘◙◦☺☻☼♀♂♠♣♥♦♪♫";

/// The advance of a sign that the font of the text lacks.
fn borrowed_sign(character: char) -> Option<f64> {
    if character < '\u{2030}' || COMMON_SIGNS.contains(character) {
        return None;
    }
    (SIGNS.iter().flatten()).find_map(|family| family.face(false, false).advance(character))
}

/// Whether the file of a font in a document tells more than is known here: not
/// of those that most computers have, or another one as wide.
pub(crate) fn is_worth_measuring(name: &str) -> bool {
    let name = plain_name(name);
    !EVERYWHERE.contains(&name.as_str()) || built(&name).is_none()
}

/// Whether the document at hand holds a font itself that is not known here.
pub(crate) fn is_held(name: &str) -> bool {
    matches!(family(&plain_name(name)), Some(Known::Held(_)))
}

/// Whether the widths of a font are known.
pub(crate) fn is_known(name: &str) -> bool {
    metrics(name).is_some()
}

/// The family of a font that is named by one of its faces, as in “Arial
/// Bold”, and whether that face is bold and slanted.
pub(crate) fn face_name(name: &str) -> Option<(&str, bool, bool)> {
    if name.contains(',') || is_known(name) {
        return None;
    }
    let cut = |name: &'_ str, end: &str| {
        let at = name.len().checked_sub(end.len())?;
        (name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(end)).then_some(at)
    };
    let (rest, italic) = [" italic", " oblique"]
        .iter()
        .find_map(|end| cut(name, end))
        .map_or((name, false), |at| (&name[..at], true));
    let (rest, bold) = cut(rest, " bold").map_or((rest, false), |at| (&rest[..at], true));
    ((bold || italic) && is_known(rest)).then_some((rest, bold, italic))
}

/// The weight of a font that is a family of its own and heavier or lighter
/// than most, as its name tells: HGPｺﾞｼｯｸE, Arial Black, Calibri Light.
pub(crate) fn weight_of(name: &str) -> Option<u16> {
    let name = plain_name(name);
    let ends = |endings: &[&str]| endings.iter().any(|ending| name.ends_with(ending));
    if ends(&["ゴシックub", "ポップ体", "ﾎﾟｯﾌﾟ体"]) || name == "impact" {
        Some(800)
    } else if ends(&["ゴシックe", "明朝e"]) {
        Some(700)
    } else if ends(&["black", "heavy"]) {
        Some(900)
    } else if ends(&["semibold", "demibold", "demi"]) {
        Some(600)
    } else if ends(&["extrabold", "ultrabold"]) {
        Some(800)
    } else if ends(&["bold"]) {
        Some(700)
    } else if ends(&["extralight", "ultralight"]) {
        Some(200)
    } else if ends(&["light"]) {
        Some(300)
    } else if ends(&["thin", "hairline"]) {
        Some(100)
    } else {
        None
    }
}

/// Whether a font is one for Japanese, Chinese or Korean text.
pub(crate) fn is_for_east_asian(name: &str) -> bool {
    let name = plain_name(name);
    is_japanese(&name) || is_chinese_or_korean(&name)
}

/// Whether a font is known to hold no East Asian characters.
pub(crate) fn is_latin_only(font_family: &str) -> bool {
    let name = plain_name(font_family.split(',').next().unwrap_or_default());
    family(&name).is_some() && !is_japanese(&name) && !is_chinese_or_korean(&name)
}

/// A font name in lower case, without spaces, quotes and full-width letters.
pub(crate) fn plain_name(name: &str) -> String {
    name.trim()
        .trim_matches(['\'', '"'])
        .chars()
        .filter(|character| !character.is_whitespace())
        .map(|character| match character {
            // Names are written in full-width letters or in plain ones.
            '\u{ff01}'..='\u{ff5e}' => {
                char::from_u32(u32::from(character) - 0xfee0).unwrap_or(character)
            }
            _ => character,
        })
        .collect::<String>()
        .to_lowercase()
        .replace("ｺﾞｼｯｸ", "ゴシック")
}

/// The metrics of one font name, if it is one of those known here.
fn metrics(name: &str) -> Option<Metrics> {
    let name = plain_name(name);
    family(&name)
        .or_else(|| {
            // The HGP fonts are near enough one another.
            name.starts_with("hgp")
                .then(|| family("hgpゴシックm"))
                .flatten()
        })
        .or_else(|| {
            // Windows shows Arial for Helvetica, whatever its weight.
            let near = [
                ("helvetica", "arial"),
                ("mssansserif", "microsoftsansserif"),
            ];
            let (_, shown) = near.iter().find(|(start, _)| name.starts_with(start))?;
            family(shown)
        })
        .map(Metrics::Known)
        .or_else(|| {
            (name.starts_with('游')
                || name.starts_with("yu")
                || is_japanese(&name)
                || is_chinese_or_korean(&name))
            .then_some(Metrics::EastAsian)
        })
}

/// Measures text in a font stack: Latin letters in its first font, Japanese
/// in the first one that is known here.
#[derive(Clone, Copy)]
pub(crate) struct FontMetrics {
    latin: Option<Metrics>,
    japanese: Option<Metrics>,
    bold: bool,
    italic: bool,
    /// A font that is not known, and heavy by its name: Office shows the bold
    /// face of another in its place.
    heavy: bool,
    /// The font of the Latin letters, where the document holds it itself.
    held: Option<usize>,
}

/// The font of a list that sets Japanese, Chinese and Korean text: the first
/// one that is such a font, or else the first one of all.
pub(crate) fn east_asian_of(font_family: &str) -> &str {
    let mut names = font_family.split(',').map(str::trim);
    names
        .clone()
        .find(|name| match metrics(name) {
            Some(Metrics::Known(family)) => family.with(|family| family.east_asian),
            Some(Metrics::EastAsian) => true,
            None => false,
        })
        .or_else(|| names.next())
        .unwrap_or_default()
}

impl FontMetrics {
    pub(crate) fn of(font_family: &str) -> Self {
        let mut names = font_family.split(',').map(metrics);
        let latin = names.next().flatten();
        let east_asian = |font: &Metrics| match font {
            Metrics::Known(family) => family.with(|family| family.east_asian),
            Metrics::EastAsian => true,
        };
        Self {
            latin,
            japanese: latin
                .filter(east_asian)
                .or_else(|| names.flatten().find(east_asian)),
            bold: false,
            italic: false,
            heavy: latin.is_none()
                && weight_of(font_family.split(',').next().unwrap_or_default())
                    .is_some_and(|weight| weight >= 600),
            held: HELD.with_borrow(|fonts| {
                if fonts.is_empty() {
                    return None;
                }
                let name = plain_name(font_family.split(',').next().unwrap_or_default());
                fonts.iter().position(|(held, _)| *held == name)
            }),
        }
    }

    /// The widths of the bold face, where they differ.
    pub(crate) fn bold(self, bold: bool) -> Self {
        Self { bold, ..self }
    }

    /// The widths of the italic face, where they differ.
    pub(crate) fn italic(self, italic: bool) -> Self {
        Self { italic, ..self }
    }

    /// The advance of `character` as a share of the font size.
    pub(crate) fn advance(self, character: char) -> f64 {
        self.advance_in(
            character,
            is_east_asian(character) && !self.keeps_latin(character),
        )
    }

    /// Whether a character that fonts of both kinds have stays in the Latin
    /// font: a Cyrillic letter, or any other one where the Japanese font is
    /// not known.
    fn keeps_latin(self, character: char) -> bool {
        (matches!(character, '\u{400}'..='\u{52f}')
            || !matches!(self.japanese, Some(Metrics::Known(_))))
            && self.latin_holds(character)
    }

    /// Whether the Latin font is known to hold a character.
    fn latin_holds(self, character: char) -> bool {
        matches!(self.latin, Some(Metrics::Known(known)) if known.with(|family| {
            let face = family.face(self.bold, self.italic);
            !family.east_asian
                && (face.advance(character).is_some()
                    || (family.like_arial && face.estimate(character).is_some()))
        }))
    }

    /// The advance of `character` in the East Asian font, or in the Latin one.
    pub(crate) fn advance_in(self, character: char, wide: bool) -> f64 {
        let general = text_advance_factor(character);
        let character = match character {
            // Word prints the no-break hyphen as a hyphen.
            '\u{2011}' => '-',
            // Fonts have an en space as wide as the dash of that name, and a
            // figure space as wide as a digit.
            '\u{2000}' | '\u{2002}' if !wide => '\u{2013}',
            '\u{2007}' if !wide => '0',
            _ => character,
        };
        if general <= 0.0 || character == '\t' {
            return general;
        }
        let known = match if wide { self.japanese } else { self.latin } {
            Some(Metrics::Known(family)) => {
                family.with(|family| family.face(self.bold, self.italic).advance(character))
            }
            Some(Metrics::EastAsian) if wide && is_wide_symbol(character) => return 1.0,
            Some(Metrics::EastAsian) => return general,
            // Office shows Calibri where a font is missing.
            None if !wide => MISSING.and_then(|family| {
                family
                    .face(self.bold || self.heavy, self.italic)
                    .advance(character)
            }),
            None => return borrowed_sign(character).unwrap_or(general),
        };
        let known = known.or_else(|| {
            let held = Known::Held(self.held.filter(|_| !wide)?);
            held.with(|family| family.face(self.bold, self.italic).advance(character))
        });
        // Office takes these letters from Arial where the font has none.
        let known = known.or_else(|| {
            let arial = built("arial").filter(|_| !wide && arabic::is_letter(character))?;
            arial.face(self.bold, false).advance(character)
        });
        let known = known.or_else(|| match self.latin {
            Some(Metrics::Known(family)) if !wide && character < '\u{530}' => {
                family.with(|family| family.face(self.bold, self.italic).estimate(character))
            }
            _ => None,
        });
        let known = known.or_else(|| {
            let latin = match self.latin {
                Some(Metrics::Known(family)) => !family.with(|family| family.east_asian),
                Some(Metrics::EastAsian) => false,
                None => true,
            };
            borrowed_sign(character).filter(|_| !wide && latin)
        });
        known.unwrap_or_else(|| match character {
            '\u{3041}'..='\u{30fc}' | '\u{ff10}'..='\u{ff5a}' if self.is_proportional() => {
                OTHER_PROPORTIONAL
            }
            _ if is_wide_symbol(character)
                && matches!(if wide { self.japanese } else { self.latin }, Some(Metrics::Known(family)) if family.with(|family| family.east_asian)) =>
            {
                1.0
            }
            _ => general,
        })
    }

    /// Whether the document holds the font of the Latin letters itself, as one
    /// that other computers may not have.
    pub(crate) fn is_held(self) -> bool {
        self.held.is_some()
    }

    /// Whether the widths of this font differ enough from those of the fonts
    /// shown in its place that its text should be given its width.
    pub(crate) fn is_particular(self) -> bool {
        let letters_apart = |family: &Family| {
            let face = family.face(false, false);
            family.east_asian && face.advance('i') != face.advance('m')
        };
        self.is_proportional()
            || self.is_held()
            || matches!(self.latin, Some(Metrics::Known(Known::Built(family))) if letters_apart(family))
    }

    /// Whether `text` should be given the width it has in this font: another
    /// font would be drawn in its place with other widths, and this one is
    /// known to hold every character.
    pub(crate) fn gives_width(self, text: &str) -> bool {
        text.chars().any(|character| !character.is_whitespace())
            && (self.is_particular()
                || (matches!(self.latin, Some(Metrics::Known(Known::Built(family))) if family.apart)
                    && text.chars().all(|character| self.holds(character))))
    }

    /// Whether the widths of its joined Arabic letters are known.
    pub(crate) fn knows_arabic(self) -> bool {
        self.latin_holds('\u{fe91}')
    }

    /// Whether the letters of another font have to be drawn much narrower or
    /// wider to take the room that they have in this one.
    pub(crate) fn is_far_apart(self) -> bool {
        matches!(self.latin, Some(Metrics::Known(Known::Built(family))) if family.far_apart)
    }

    /// Whether the width of a character is known and not a guess.
    fn holds(self, character: char) -> bool {
        if text_advance_factor(character) <= 0.0 {
            return character != '\t';
        }
        let japanese = |known: Known| known.with(|family| family.east_asian);
        self.latin_holds(character)
            || (is_cjk(character)
                && matches!(self.japanese, Some(Metrics::Known(known)) if japanese(known)))
    }

    /// How much closer (below 0) or further apart kerning sets two characters
    /// of the Latin font, as a share of the font size.
    pub(crate) fn kerning(self, first: char, second: char) -> f64 {
        match self.latin {
            Some(Metrics::Known(family)) => family.with(|family| {
                let face = family.face(self.bold, self.italic);
                let Some(pairs) = &face.pairs else {
                    return 0.0;
                };
                let change = pairs.get(&(first, second)).copied();
                change
                    .or_else(|| {
                        if !face.accents || (first.is_ascii() && second.is_ascii()) {
                            return None;
                        }
                        let plain = |letter: char| letter.nfd().next().unwrap_or(letter);
                        pairs.get(&(plain(first), plain(second))).copied()
                    })
                    .unwrap_or(0.0)
            }),
            _ => 0.0,
        }
    }

    /// Whether the pairs of letters that the Latin font kerns are known, or that
    /// it has none.
    pub(crate) fn knows_pairs(self) -> bool {
        match self.latin {
            Some(Metrics::Known(family)) => family.with(|family| {
                let face = family.face(self.bold, self.italic);
                family.east_asian || face.pairs.is_some()
            }),
            Some(Metrics::EastAsian) => true,
            None => false,
        }
    }

    /// The width of a digit where a document asks for digits that are as wide
    /// as they look (`<w14:numSpacing>`), if that differs. Only those of Times
    /// New Roman are known, from a PDF file that Word wrote.
    pub(crate) fn proportional_digit(self, character: char) -> Option<f64> {
        let Some(Metrics::Known(Known::Built(family))) = self.latin else {
            return None;
        };
        let serif = metrics("Times New Roman");
        let same = matches!(serif, Some(Metrics::Known(Known::Built(known))) if std::ptr::eq(known, family));
        if !same || self.bold || self.italic {
            return None;
        }
        let units = match character {
            '0' => 1_067,
            '1' => 724,
            '3' | '7' => 939,
            '5' => 981,
            _ => return None,
        };
        Some(f64::from(units) / 2_048.0)
    }

    /// The width of `text` at a font size of 1.
    pub(crate) fn width(self, text: &str) -> f64 {
        self.joined(text)
            .into_iter()
            .map(|character| self.advance(character))
            .sum()
    }

    /// The characters to measure for those of `text`: Arabic letters as they
    /// are joined, as far as the widths of those shapes are known.
    pub(crate) fn joined(self, text: &str) -> Vec<char> {
        if arabic::joins(text) {
            let own = self.latin_holds('\u{628}');
            let arial = built("arial").filter(|_| !own);
            arabic::joined(text, |shape| {
                self.latin_holds(shape)
                    || arial
                        .is_some_and(|arial| arial.face(self.bold, false).advance(shape).is_some())
            })
        } else {
            text.chars().collect()
        }
    }

    /// Whether the font is an East Asian one that gives each letter half an em.
    pub(crate) fn is_half_width(self) -> bool {
        let east_asian = match self.latin {
            Some(Metrics::Known(family)) => family.with(|family| family.east_asian),
            Some(Metrics::EastAsian) => true,
            None => false,
        };
        east_asian
            && ['i', 'W']
                .iter()
                .all(|&letter| (self.advance(letter) - 0.5).abs() < 0.001)
    }

    /// Whether Japanese text in this font is narrower than in the font a
    /// computer without it shows instead.
    pub(crate) fn is_proportional(self) -> bool {
        matches!(self.japanese, Some(Metrics::Known(family)) if family.with(|family| family.proportional))
    }
}

/// The font `name` followed by fonts of its kind that other systems have.
///
/// A name alone leaves the choice to the browser, which sets Japanese text
/// in ＭＳ Ｐゴシック as Mincho, and Calibri as Times, where the font is
/// missing.
pub(crate) fn with_fallback(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() || name.contains(',') {
        return name.to_owned();
    }
    let lower = name.to_lowercase();
    let has = |parts: &[&str]| parts.iter().any(|part| lower.contains(part));
    // Half-width kana (ＨＧPｺﾞｼｯｸM) and full-width forms are part of these names.
    let japanese_serif = has(&["明朝", "mincho", "教科書", "楷書", "行書", "kyokasho"]);
    let japanese_sans = has(&[
        "ゴシック",
        "ｺﾞｼｯｸ",
        "メイリオ",
        "meiryo",
        "角ゴ",
        "丸ゴ",
        "丸ｺﾞ",
        "ポップ",
        "ﾎﾟｯﾌﾟ",
        "ms gothic",
        "ms pgothic",
        "ms ui gothic",
        "yu gothic",
        "biz ud",
    ]) || (lower.starts_with("hg") && has(&["gothic"]));
    // Those with narrow kana: without the font, Linux has the IPA fonts for
    // them, whose brackets have no empty half either.
    let narrow = lower.contains('ｐ') || lower.starts_with("hgp") || has(&["ms p"]);
    let fallback = if japanese_serif && narrow {
        "'Hiragino Mincho ProN', 'Yu Mincho', 'Noto Serif CJK JP', IPAPMincho, serif"
    } else if japanese_sans && narrow {
        "'Hiragino Sans', 'Yu Gothic', Meiryo, 'Noto Sans CJK JP', IPAPGothic, sans-serif"
    } else if japanese_serif {
        "'Hiragino Mincho ProN', 'Yu Mincho', 'Noto Serif CJK JP', serif"
    } else if japanese_sans {
        "'Hiragino Sans', 'Yu Gothic', Meiryo, 'Noto Sans CJK JP', sans-serif"
    } else if has(&[
        "consolas",
        "courier",
        "mono",
        "menlo",
        "inconsolata",
        "source code",
        "fira code",
        "cascadia",
        "lucida console",
    ]) {
        "monospace"
    } else if has(&["helvetica", "univers", "frutiger", "arial", "sans"]) {
        // “Helvetica 55 Roman” is upright, not one with serifs.
        "sans-serif"
    } else if has(&[
        "times",
        "garamond",
        "georgia",
        "cambria",
        "antiqua",
        "palatino",
        "constantia",
        "bookman",
        "baskerville",
        "bodoni",
        "didot",
        "minion",
        "caslon",
        "rockwell",
        "century",
        "charter",
        "merriweather",
        "playfair",
        "lora",
        "tinos",
        "slab",
        "roman",
        "serif",
        "simsun",
        "宋",
        "仿",
        "楷",
        "kaiti",
        "mingliu",
        "明體",
        "batang",
        "바탕",
        "gungsuh",
        "궁서",
    ]) && !has(&["sans", "century gothic"])
    {
        "serif"
    } else {
        "sans-serif"
    };
    format!("{name}, {fallback}")
}

#[cfg(test)]
mod tests {
    use super::{FontMetrics, stack_of, weight_of, with_fallback};

    fn width(family: &str, text: &str) -> f64 {
        let metrics = FontMetrics::of(family);
        text.chars()
            .map(|character| metrics.advance(character))
            .sum()
    }

    #[test]
    fn signs_of_tahoma_are_as_wide_as_in_office() {
        // These had been guessed from Arial, and broke lines too early.
        let near = |text: &str, wanted: f64| (width("Tahoma", text) - wanted).abs() < 0.001;
        assert!(near(",", 0.303) && near("-", 0.363) && near(")", 0.383));
        assert!(near(", ", 0.616));
    }

    #[test]
    fn an_unknown_heavy_font_is_as_wide_as_a_bold_one() {
        let bold = |family: &str| FontMetrics::of(family).bold(true).width("Help");
        let regular = |family: &str| FontMetrics::of(family).width("Help");
        assert_eq!(regular("Bahnschrift SemiBold"), bold("Calibri"));
        assert_eq!(regular("Bahnschrift"), regular("Calibri"));
    }

    #[test]
    fn a_font_tells_its_weight_in_its_name() {
        for (name, weight) in [
            ("HGPｺﾞｼｯｸE", Some(700)),
            ("HG創英角ｺﾞｼｯｸUB", Some(800)),
            ("HGP創英角ﾎﾟｯﾌﾟ体", Some(800)),
            ("'Arial Black'", Some(900)),
            ("Segoe UI Semibold", Some(600)),
            ("Calibri Light", Some(300)),
            ("HGPｺﾞｼｯｸM", None),
            ("ＭＳ 明朝", None),
            ("Arial", None),
        ] {
            assert_eq!(weight_of(name), weight, "{name}");
        }
    }

    #[test]
    fn proportional_japanese_fonts_are_narrower_than_full_width() {
        let text = "インプットデータを処理・加工するものを指す。";
        let full = width("'Yu Gothic'", text);
        assert_eq!(full, 22.0);
        for family in [
            "ＭＳ Ｐゴシック",
            "MS PGothic, sans-serif",
            "HGPｺﾞｼｯｸM",
            "ＭＳ Ｐ明朝",
            "BIZ UDPゴシック",
            "BIZ UDP明朝 Medium",
        ] {
            let narrow = width(family, text);
            assert!((17.5..20.5).contains(&narrow), "{family}: {narrow}");
        }
        assert_eq!(width("ＭＳ ゴシック", text), full);
        assert_eq!(width("ＭＳ ゴシック", "ABC il"), 3.0);
        assert_eq!(width("BIZ UDゴシック", "ABC il"), 3.0);
    }

    #[test]
    fn letters_take_the_first_font_and_japanese_the_first_known_one() {
        let stack = "Arial, 'ＭＳ Ｐゴシック', sans-serif";
        assert_eq!(width(stack, "ABC"), width("Arial", "ABC"));
        assert_eq!(width(stack, "かな"), width("ＭＳ Ｐゴシック", "かな"));
    }

    #[test]
    fn a_missing_font_is_replaced_by_one_of_its_kind() {
        for (name, generic) in [
            ("ＭＳ Ｐゴシック", ", sans-serif"),
            ("HGPｺﾞｼｯｸM", ", sans-serif"),
            ("Helvetica 55 Roman", ", sans-serif"),
            ("MS PGothic", ", sans-serif"),
            ("ＭＳ 明朝", ", serif"),
            ("Yu Mincho", ", serif"),
            ("Calibri", ", sans-serif"),
            ("Century Gothic", ", sans-serif"),
            ("Merriweather Sans", ", sans-serif"),
            ("Kreon", ", sans-serif"),
            ("Garamond", ", serif"),
            ("宋体", ", serif"),
            ("Courier New", ", monospace"),
        ] {
            let stack = with_fallback(name);
            assert!(
                stack.starts_with(name) && stack.ends_with(generic),
                "{stack}"
            );
        }
        assert_eq!(with_fallback("Arial, serif"), "Arial, serif");
    }

    #[test]
    fn latin_letters_keep_their_kind_beside_a_font_with_serifs() {
        let mincho = with_fallback("ＭＳ 明朝");
        for (latin, others) in [
            ("Arial", "Arial, 'Liberation Sans'"),
            ("Verdana", "Verdana, Arial, 'Liberation Sans'"),
            ("Georgia", "Georgia, Times New Roman, 'Liberation Serif'"),
            ("Consolas", "Consolas, Courier New, 'Liberation Mono'"),
            ("Meiryo", "Meiryo"),
            (
                "Cambria, serif",
                "Cambria, Times New Roman, 'Liberation Serif'",
            ),
        ] {
            assert_eq!(stack_of(latin, "ＭＳ 明朝"), format!("{others}, {mincho}"));
        }
    }

    #[test]
    fn text_is_given_its_width_where_another_font_has_another() {
        let gives = |family: &str, text: &str| FontMetrics::of(family).gives_width(text);
        assert!(gives("Calibri", "Price №1") && gives("Arial Narrow", "цена № 1"));
        assert!(!gives("Arial", "Price") && !gives("Times New Roman", "Price"));
        assert!(!gives("Calibri", "  ") && !gives("No Such Font", "Price"));
        // A width that is only a guess would spoil the font where it is there.
        assert!(!gives("Calibri", "a\u{10a0}"));
        assert!(FontMetrics::of("Arial Narrow").is_far_apart());
        assert!(!FontMetrics::of("Calibri").is_far_apart());
    }

    #[test]
    fn letters_of_other_alphabets_have_the_width_of_the_latin_font() {
        let text = "Минимальная цена";
        assert!(width("Calibri, 'Yu Gothic', sans-serif", text) < width("Arial", text));
        assert_eq!(
            width("Arial, 'ＭＳ Ｐゴシック'", text),
            width("Arial", text)
        );
    }
}
