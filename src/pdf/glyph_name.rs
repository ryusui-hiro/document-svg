//! What a glyph name says: the text of the names that encodings,
//! `/Differences` arrays and font programs use (ISO 32000-1, 9.10.2), and
//! the encodings that Symbol and ZapfDingbats have built in (Annex D).

use stet_fonts::encoding::{SYMBOL_ENCODING, ZAPFDINGBATS_ENCODING};

/// Runs of the ZapfDingbats encoding: first code, its character, length.
/// Unicode took its Dingbats block from this font, in the font's order, and
/// left out the shapes that it had already.
const DINGBAT_RUNS: [(u8, u32, u8); 31] = [
    (0x20, 0x0020, 1),
    (0x21, 0x2701, 4),
    (0x25, 0x260E, 1),
    (0x26, 0x2706, 4),
    (0x2A, 0x261B, 1),
    (0x2B, 0x261E, 1),
    (0x2C, 0x270C, 28),
    (0x48, 0x2605, 1),
    (0x49, 0x2729, 35),
    (0x6C, 0x25CF, 1),
    (0x6D, 0x274D, 1),
    (0x6E, 0x25A0, 1),
    (0x6F, 0x274F, 4),
    (0x73, 0x25B2, 1),
    (0x74, 0x25BC, 1),
    (0x75, 0x25C6, 1),
    (0x76, 0x2756, 1),
    (0x77, 0x25D7, 1),
    (0x78, 0x2758, 7),
    (0x80, 0x2768, 14),
    (0xA1, 0x2761, 7),
    (0xA8, 0x2663, 1),
    (0xA9, 0x2666, 1),
    (0xAA, 0x2665, 1),
    (0xAB, 0x2660, 1),
    (0xAC, 0x2460, 10),
    (0xB6, 0x2776, 31),
    (0xD5, 0x2192, 1),
    (0xD6, 0x2194, 2),
    (0xD8, 0x2798, 24),
    (0xF1, 0x27B1, 14),
];

/// The built-in encoding of the standard font of this name whose codes are
/// not letters, if it is one.
pub(super) fn symbol_font_encoding(base_font: &str) -> Option<&'static [&'static str; 256]> {
    let name = base_font
        .rsplit('+')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .flat_map(char::to_lowercase)
        .collect::<String>();
    // `Symbol`, `SymbolMT`, `Symbol,Bold` and the like, but not a font of
    // another make such as `SymbolProportionalBT`.
    let symbol = name.strip_prefix("symbol").is_some_and(|rest| {
        ["", "mt", "bold", "italic", "bolditalic", "neu", "std"].contains(&rest)
    });
    if symbol {
        Some(&SYMBOL_ENCODING)
    } else if name.starts_with("zapfdingbats") || name == "dingbats" || name == "zadb" {
        Some(&ZAPFDINGBATS_ENCODING)
    } else {
        None
    }
}

/// The text a glyph name stands for, or `None` for a name that says nothing
/// (`g123`, `.notdef`).
pub(super) fn glyph_name_text(name: &str) -> Option<String> {
    if let Some(value) = stet_fonts::agl::glyph_name_to_unicode(name) {
        return char::from_u32(u32::from(value)).map(String::from);
    }
    // A suffix after the first period tells variants apart: `a.alt`, `one.sc`.
    let (name, variant) = match name.split_once('.') {
        Some(("", _)) => return None,
        Some((name, _)) => (name, true),
        None => (name, false),
    };
    if variant && let Some(text) = glyph_name_text(name) {
        return Some(text);
    }
    // `f_f_i` is a ligature of what its parts stand for.
    if name.contains('_') {
        return name.split('_').map(glyph_name_text).collect();
    }
    if let Some(character) = symbol_character(name)
        .or_else(|| dingbat_character(name))
        .or_else(|| afii_character(name))
    {
        return Some(character.into());
    }
    let hex = |digits: &str| {
        (digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(digits, 16).ok())
            .flatten()
            .and_then(char::from_u32)
    };
    // `uni20AC0308` is several UTF-16 values, `u1F600` one character.
    if let Some(digits) = name.strip_prefix("uni")
        && digits.len() >= 4
        && digits.len().is_multiple_of(4)
        && digits.is_ascii()
    {
        return (0..digits.len())
            .step_by(4)
            .map(|start| hex(&digits[start..start + 4]))
            .collect();
    }
    if let Some(digits) = name.strip_prefix('u')
        && (4..=6).contains(&digits.len())
    {
        return hex(digits).map(String::from);
    }
    None
}

/// The parts of tall brackets and the marks of the Symbol font. Adobe's list
/// gives them private characters that other fonts do not have; Unicode has
/// since added real ones.
fn symbol_character(name: &str) -> Option<char> {
    Some(match name {
        "radicalex" => '\u{203E}',
        "arrowvertex" => '\u{23D0}',
        "arrowhorizex" => '\u{23AF}',
        "registerserif" | "registersans" => '®',
        "copyrightserif" | "copyrightsans" => '©',
        "trademarkserif" | "trademarksans" => '™',
        "parenlefttp" => '\u{239B}',
        "parenleftex" => '\u{239C}',
        "parenleftbt" => '\u{239D}',
        "parenrighttp" => '\u{239E}',
        "parenrightex" => '\u{239F}',
        "parenrightbt" => '\u{23A0}',
        "bracketlefttp" => '\u{23A1}',
        "bracketleftex" => '\u{23A2}',
        "bracketleftbt" => '\u{23A3}',
        "bracketrighttp" => '\u{23A4}',
        "bracketrightex" => '\u{23A5}',
        "bracketrightbt" => '\u{23A6}',
        "bracelefttp" => '\u{23A7}',
        "braceleftmid" => '\u{23A8}',
        "braceleftbt" => '\u{23A9}',
        "braceex" => '\u{23AA}',
        "bracerighttp" => '\u{23AB}',
        "bracerightmid" => '\u{23AC}',
        "bracerightbt" => '\u{23AD}',
        "integralex" => '\u{23AE}',
        _ => return None,
    })
}

/// The character of a ZapfDingbats glyph name (`a20`).
fn dingbat_character(name: &str) -> Option<char> {
    if !name.starts_with('a') || !name[1..].bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let code = ZAPFDINGBATS_ENCODING
        .iter()
        .position(|candidate| *candidate == name)?;
    let code = u8::try_from(code).ok()?;
    DINGBAT_RUNS
        .iter()
        .find(|(first, _, length)| (*first..=*first + (length - 1)).contains(&code))
        .and_then(|(first, character, _)| char::from_u32(character + u32::from(code - first)))
}

/// The Cyrillic and Hebrew letters that the Adobe Glyph List names by their
/// number in the AFII register.
fn afii_character(name: &str) -> Option<char> {
    let number = name.strip_prefix("afii")?.parse::<u32>().ok()?;
    let value = match number {
        10017..=10022 => 0x0410 + (number - 10017),
        10023 => 0x0401,
        10024..=10049 => 0x0416 + (number - 10024),
        10050 => 0x0490,
        10051..=10061 => 0x0402 + (number - 10051),
        10062 => 0x040E,
        10065..=10070 => 0x0430 + (number - 10065),
        10071 => 0x0451,
        10072..=10097 => 0x0436 + (number - 10072),
        10098 => 0x0491,
        10099..=10109 => 0x0452 + (number - 10099),
        10110 => 0x045E,
        10145 => 0x040F,
        10193 => 0x045F,
        57664..=57690 => 0x05D0 + (number - 57664),
        61352 => 0x2116,
        _ => return None,
    };
    char::from_u32(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(name: &str) -> Option<String> {
        glyph_name_text(name)
    }

    #[test]
    fn reads_the_names_that_encodings_use() {
        for (name, expected) in [
            ("Aacute", "Á"),
            ("a.alt", "a"),
            ("f_f_i", "ffi"),
            ("uni00E90301", "é\u{301}"),
            ("u1F600", "😀"),
            ("afii10017", "А"),
            ("afii10097", "я"),
            ("afii10071", "ё"),
            ("afii57664", "א"),
            ("a20", "✔"),
            ("a21", "✕"),
            ("a71", "●"),
            ("a191", "➾"),
            ("parenlefttp", "⎛"),
        ] {
            assert_eq!(text(name).as_deref(), Some(expected), "{name}");
        }
        for name in [".notdef", "g123", "cid_12", "a", "a999", "uni12", ""] {
            assert_ne!(text(name).as_deref(), Some(""), "{name}");
        }
        assert_eq!(text(".notdef"), None);
        assert_eq!(text("g123"), None);
        assert_eq!(text("a999"), None);
    }

    #[test]
    fn every_glyph_of_the_symbol_fonts_has_a_character() {
        for encoding in [&SYMBOL_ENCODING, &ZAPFDINGBATS_ENCODING] {
            for name in encoding.iter().filter(|name| **name != ".notdef") {
                assert!(text(name).is_some(), "{name}");
            }
        }
        assert!(symbol_font_encoding("ABCDEF+Symbol,Bold").is_some());
        assert!(symbol_font_encoding("ZapfDingbats").is_some());
        assert!(symbol_font_encoding("SymbolProportionalBT").is_none());
        assert!(symbol_font_encoding("Arial").is_none());
    }
}
