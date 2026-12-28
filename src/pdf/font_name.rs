//! Font names to CSS: cleaning a PDF font name of its subset tag, the CSS
//! font stack and style words, fallbacks for symbol fonts, and when text is
//! drawn as outlines instead.

use std::borrow::Cow;

use super::collection::Collection;

pub(super) fn clean_font_name(name: &[u8]) -> String {
    let name = font_name_text(name);
    let name = name
        .split_once('+')
        .map_or(name.as_ref(), |(_, value)| value);
    match name {
        "ArialMT" => "Arial".into(),
        "Arial-BoldMT" => "Arial".into(),
        "Arial-ItalicMT" => "Arial".into(),
        "Arial-BoldItalicMT" => "Arial".into(),
        _ => name.replace([',', '-'], " "),
    }
}

/// A font name's text. Older Japanese software wrote names such as
/// `ＭＳ 明朝` in Shift_JIS.
fn font_name_text(name: &[u8]) -> Cow<'_, str> {
    if let Ok(name) = std::str::from_utf8(name) {
        return Cow::Borrowed(name);
    }
    encoding_rs::SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(name)
        .unwrap_or_else(|| String::from_utf8_lossy(name))
}

const JAPANESE_SANS: &str = "'Hiragino Sans', 'Yu Gothic', YuGothic, Meiryo, 'Noto Sans CJK JP', 'Noto Sans JP', sans-serif";
const JAPANESE_SERIF: &str = "'Hiragino Mincho ProN', 'Yu Mincho', YuMincho, 'MS PMincho', 'Noto Serif CJK JP', 'Noto Serif JP', serif";

/// A CJK font that is not in the file, with fonts of its kind and language
/// to stand in for it. Left to choose, a browser may take a Chinese font for
/// Japanese text, whose characters differ in shape.
pub(super) fn cjk_font_stack(family: &str, collection: Collection, serif: bool) -> String {
    const SERIF_NAMES: [&str; 18] = [
        "mincho",
        "明朝",
        "ryumin",
        "heiseimin",
        "kozmin",
        "futomin",
        "midashimin",
        "hiramin",
        "shueimin",
        "serif",
        "song",
        "simsun",
        "宋",
        "ming",
        "batang",
        "myungjo",
        "kyokasho",
        "教科書",
    ];
    const SANS_NAMES: [&str; 20] = [
        "gothic",
        "ゴシック",
        "kakugo",
        "kozgo",
        "futogo",
        "midashigo",
        "hirakaku",
        "hiramaru",
        "shingo",
        "jun101",
        "meiryo",
        "メイリオ",
        "osaka",
        "sans",
        "hei",
        "yahei",
        "gulim",
        "dotum",
        "malgun",
        "goth",
    ];
    if family.contains(',') {
        return family.to_owned();
    }
    let normalized = family
        .chars()
        .filter(|character| !character.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    let named = |names: &[&str]| names.iter().any(|name| normalized.contains(name));
    let serif = named(&SERIF_NAMES) || (serif && !named(&SANS_NAMES));
    let stack = match (collection, serif) {
        (Collection::Japan1, false) => JAPANESE_SANS,
        (Collection::Japan1, true) => JAPANESE_SERIF,
        (Collection::Gb1, false) => {
            "'PingFang SC', 'Microsoft YaHei', 'Noto Sans CJK SC', 'Noto Sans SC', sans-serif"
        }
        (Collection::Gb1, true) => {
            "'Songti SC', SimSun, 'Noto Serif CJK SC', 'Noto Serif SC', serif"
        }
        (Collection::Cns1, false) => {
            "'PingFang TC', 'Microsoft JhengHei', 'Noto Sans CJK TC', 'Noto Sans TC', sans-serif"
        }
        (Collection::Cns1, true) => {
            "'Songti TC', PMingLiU, 'Noto Serif CJK TC', 'Noto Serif TC', serif"
        }
        (Collection::Korea1 | Collection::Kr, false) => {
            "'Apple SD Gothic Neo', 'Malgun Gothic', 'Noto Sans CJK KR', 'Noto Sans KR', sans-serif"
        }
        (Collection::Korea1 | Collection::Kr, true) => {
            "AppleMyungjo, Batang, 'Noto Serif CJK KR', 'Noto Serif KR', serif"
        }
    };
    let family = family.replace('\'', "");
    if family.trim().is_empty() {
        stack.to_owned()
    } else {
        format!("'{}', {stack}", family.trim())
    }
}

pub(super) fn stable_pdf_symbol_fallback<'a>(family: &str, text: &'a str) -> Option<&'a str> {
    let normalized = family
        .chars()
        .filter(|character| !character.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    if !normalized.starts_with("wingdings") {
        return None;
    }
    match text {
        "\u{26ab}" => Some("\u{25cf}"),
        "\u{25c6}" | "\u{2713}" | "\u{27a2}" => Some(text),
        _ => None,
    }
}

/// Whether text drawn one glyph at a time can be left to another font. The
/// letters of joining and stacking scripts change shape with their
/// neighbours, which a browser cannot do across glyphs that each have their
/// own place; private characters and controls mean nothing outside the font.
pub(super) fn needs_embedded_glyphs(text: &str) -> bool {
    text.chars().any(|character| {
        character.is_control() && !character.is_whitespace()
            || matches!(u32::from(character),
                // Combining marks.
                0x0300..=0x036F
                // Hebrew, Arabic, Syriac, Thaana, N'Ko and the scripts of
                // India and South East Asia, with Tibetan and Burmese.
                | 0x0590..=0x109F
                // Khmer and Mongolian.
                | 0x1780..=0x18AF
                // Presentation forms.
                | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFC
                // Private use.
                | 0xE000..=0xF8FF | 0xF0000..=0x10FFFF)
    })
}

/// Text as a reader's font should show it. A soft hyphen in a PDF is a
/// hyphen the page shows, and browsers show nothing for it.
pub(super) fn displayed_text(text: &str) -> Cow<'_, str> {
    if text.contains('\u{ad}') {
        Cow::Owned(text.replace('\u{ad}', "-"))
    } else {
        Cow::Borrowed(text)
    }
}

/// A CSS font list that ends in a generic family, if one is known.
pub(super) fn with_generic_family(stack: String, generic: Option<&str>) -> String {
    const GENERIC: [&str; 3] = ["sans-serif", "serif", "monospace"];
    let last = stack.rsplit(',').next().unwrap_or_default().trim();
    match generic {
        Some(generic) if !GENERIC.contains(&last) => {
            if stack.contains(',') || stack.starts_with('\'') {
                format!("{stack}, {generic}")
            } else {
                format!("'{}', {generic}", stack.replace('\'', ""))
            }
        }
        _ => stack,
    }
}

pub(super) fn should_outline_pdf_text(
    requires_outline: bool,
    has_embedded_font: bool,
    explicit_fidelity_mode: bool,
) -> bool {
    requires_outline || (has_embedded_font && explicit_fidelity_mode)
}

pub(super) fn pdf_font_stack(family: &str) -> String {
    if family.contains(',') {
        return family.to_owned();
    }
    let normalized = family
        .chars()
        .filter(|character| !character.is_whitespace() && *character != '-')
        .flat_map(char::to_lowercase)
        .collect::<String>();
    if normalized.contains("meiryo")
        || normalized.contains("msgothic")
        || normalized.contains("yugothic")
        || normalized.contains("gothic")
        || normalized.contains("ゴシック")
        || normalized.contains("メイリオ")
    {
        let hiragino = if normalized.contains("bold") {
            "Hiragino Sans W6"
        } else {
            "Hiragino Sans W3"
        };
        return format!(
            "'{family}', '{hiragino}', 'Hiragino Sans', 'Yu Gothic', YuGothic, sans-serif"
        );
    }
    if normalized.contains("mincho") || normalized.contains("明朝") {
        return format!("'{family}', 'Hiragino Mincho ProN', 'Yu Mincho', serif");
    }
    if normalized.contains("arial")
        || normalized.contains("calibri")
        || normalized.contains("trebuchet")
    {
        return format!("'{family}', Arial, Verdana, sans-serif");
    }
    // A PostScript name such as `Wingdings-Regular` or `Garamond,Bold`
    // becomes a family no installed font has, so a browser fell back to its
    // default font -- for a symbol font, letters instead of symbols. The
    // family without its style words follows as a fallback; weight and
    // style are set separately.
    let mut base = family.trim();
    while let Some((rest, last)) = base.rsplit_once(' ') {
        if !is_font_style_word(last) {
            break;
        }
        base = rest.trim_end();
    }
    // The standard 14 families (ISO 32000-1 9.6.2.2) are often not
    // installed under their PostScript names (Helvetica, Times and Courier
    // are absent on Windows and most Linux systems), so a stack without
    // a generic family fell back to the browser's default serif face:
    // Helvetica-Bold came out as a bold serif and Courier as proportional
    // text. Their metric-compatible stand-ins and generic family follow.
    let generic = {
        let base = base.to_ascii_lowercase();
        if base.starts_with("helvetica") {
            Some("Helvetica, Arial, 'Liberation Sans', sans-serif")
        } else if base.starts_with("times") {
            Some("'Times New Roman', Times, 'Liberation Serif', serif")
        } else if base.starts_with("courier") {
            Some("'Courier New', Courier, 'Liberation Mono', monospace")
        } else {
            None
        }
    };
    if let Some(generic) = generic {
        let rest = generic
            .split(", ")
            .filter(|entry| !entry.trim_matches('\'').eq_ignore_ascii_case(family.trim()))
            .collect::<Vec<_>>()
            .join(", ");
        return format!("'{family}', {rest}");
    }
    if base != family.trim() && !base.is_empty() {
        return format!("'{family}', '{base}'");
    }
    family.to_owned()
}

fn is_font_style_word(word: &str) -> bool {
    [
        "regular",
        "roman",
        "normal",
        "book",
        "bold",
        "italic",
        "oblique",
        "bolditalic",
        "boldoblique",
        "semibold",
        "demibold",
        "light",
        "medium",
        "black",
    ]
    .contains(&word.to_ascii_lowercase().as_str())
}

pub(super) fn is_browser_font_family(family: &str) -> bool {
    let family = family.to_ascii_lowercase();
    // A face of the family that a reader does not have under its name, or
    // that CSS cannot ask for: Arial Narrow drawn as Arial has its letters
    // run into each other, and Cambria Math has glyphs Cambria has not.
    const FACES_OF_THEIR_OWN: [&str; 15] = [
        "narrow",
        "condensed",
        "compressed",
        "extended",
        "expanded",
        "black",
        "heavy",
        "ultra",
        "demi",
        "rounded",
        "unicode",
        "math",
        "inserat",
        "smallcap",
        "small cap",
    ];
    if FACES_OF_THEIR_OWN.iter().any(|face| family.contains(face))
        || family
            .split_whitespace()
            .any(|word| matches!(word, "cond" | "sc" | "cyr" | "ce" | "greek" | "tur") || word.ends_with("cn"))
        // Weights that a browser has no other font for. The Japanese system
        // fonts do come in them.
        || ["arial", "helvetica", "times", "courier"].iter().any(|known| family.contains(known))
            && ["medium", "light", "thin"].iter().any(|weight| family.contains(weight))
    {
        return false;
    }
    // "symbol" and "zapfdingbats" are deliberately absent: this list only
    // ever matters for an *embedded* font (`requires_outline` is already
    // false for a non-embedded reference), and an embedded font merely
    // named "Symbol" or "ZapfDingbats" gives no guarantee it matches any
    // system font glyph-for-glyph. A word processor's own subsetted
    // "Symbol"-named font commonly encodes its glyphs at Private Use Area
    // code points that mean nothing outside that specific embedded font,
    // and trusting the name renders as a missing-glyph box everywhere the
    // literal PUA text is not backed by that exact font.
    [
        "arial",
        "helvetica",
        "times",
        "courier",
        "calibri",
        "cambria",
        "verdana",
        "georgia",
        "tahoma",
        "trebuchet",
        "meiryo",
        "yu gothic",
        "yugothic",
        "hiragino",
        "noto sans",
        "noto serif",
    ]
    .iter()
    .any(|candidate| family.contains(candidate))
}
