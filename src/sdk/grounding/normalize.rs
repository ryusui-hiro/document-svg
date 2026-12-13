//! The text normalisation quotes are compared under, with a map back to the
//! document's own text.
//!
//! A quote is looked for at four levels, in this order, and the first level
//! that finds it is reported as its [`MatchLevel`]. Each level adds rules to
//! the one before; the same rules are applied to the quote and to the page
//! text, and the page text is never changed: every normalised character
//! keeps the code-point range of the page text it came from, so a match is
//! reported as the document's own words.
//!
//! 1. `exact`: code point for code point.
//! 2. `whitespace`: whitespace next to a CJK character (Han, kana, CJK
//!    punctuation, full-width forms) is removed, because Japanese and
//!    Chinese break lines without a space; any other run of whitespace,
//!    line breaks included, is one space; the quote is trimmed.
//! 3. `nfkc`: before the whitespace rule, invisible format characters (soft
//!    hyphen U+00AD, zero-width space U+200B, zero-width non-joiner and
//!    joiner U+200C and U+200D, word joiner U+2060, byte order mark U+FEFF)
//!    are removed and each character with the combining marks after it is
//!    put in Unicode NFKC: full-width digits and letters become ASCII,
//!    half-width katakana full-width, ligatures such as `ﬁ` their letters,
//!    `℃` becomes `°C`, the ideographic space a space.
//! 4. `hyphenation`: also, a hyphen (U+002D or U+2010) after a letter, at
//!    the end of a line (whitespace that holds a line break) and before a
//!    lower-case letter, is a word broken across lines: the hyphen and the
//!    break are removed.
//!
//! Nothing else is equated: case, dashes other than those two hyphens,
//! quotation marks, punctuation and digit grouping stay as they are.
//!
//! At every level a match may not cut a number ([`NUMBER_RULE`]): a quote
//! that starts with a digit is not found right after a digit or a digit
//! group separator, nor one that ends with a digit right before one, so
//! `48,000` is not quoted from `3,448,000`.

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::canonical_combining_class;

/// The level at which a quote was found: how much normalisation it needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchLevel {
    /// Code point for code point.
    Exact,
    /// After the whitespace rule.
    Whitespace,
    /// After NFKC and removing invisible format characters.
    Nfkc,
    /// After joining words hyphenated across lines.
    Hyphenation,
}

impl MatchLevel {
    /// Every level, in the order they are tried.
    pub const ALL: [MatchLevel; 4] = [
        MatchLevel::Exact,
        MatchLevel::Whitespace,
        MatchLevel::Nfkc,
        MatchLevel::Hyphenation,
    ];

    /// The JSON name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            MatchLevel::Exact => "exact",
            MatchLevel::Whitespace => "whitespace",
            MatchLevel::Nfkc => "nfkc",
            MatchLevel::Hyphenation => "hyphenation",
        }
    }

    fn whitespace(self) -> bool {
        self >= MatchLevel::Whitespace
    }

    fn nfkc(self) -> bool {
        self >= MatchLevel::Nfkc
    }

    fn hyphenation(self) -> bool {
        self >= MatchLevel::Hyphenation
    }
}

/// The rules, one sentence per level, as the report states them.
pub const RULES: [&str; 4] = [
    "exact: code point for code point",
    "whitespace: whitespace next to a CJK character (Han, kana, CJK punctuation, full-width forms) is removed; any other run of whitespace, line breaks included, is one space; the quote is trimmed",
    "nfkc: invisible format characters (U+00AD, U+200B, U+200C, U+200D, U+2060, U+FEFF) are removed and text is put in Unicode NFKC (full-width digits and letters become ASCII, ligatures their letters) before the whitespace rule",
    "hyphenation: a hyphen (U+002D or U+2010) after a letter at the end of a line, before a lower-case letter, is removed with the line break",
];

/// The boundary rule that holds at every level.
pub const NUMBER_RULE: &str = "at every level a match may not cut a number: a quote starting with a digit is not found right after a digit or a digit followed by , or ., and a quote ending with a digit not right before one";

/// The version of these rules. A change to what is equated changes it.
pub const RULES_VERSION: &str = "1";

/// Text after normalisation, each character with the code-point range of
/// the original text it came from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Normalized {
    pub chars: Vec<char>,
    /// `[start, end)` in the original text, one per character of `chars`.
    pub spans: Vec<[usize; 2]>,
}

impl Normalized {
    /// The normalised text.
    #[must_use]
    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    /// The original range covered by normalised characters `[start, end)`.
    #[must_use]
    pub fn original_range(&self, start: usize, end: usize) -> Option<[usize; 2]> {
        if start >= end || end > self.spans.len() {
            return None;
        }
        Some([self.spans[start][0], self.spans[end - 1][1]])
    }

    /// Every start where `needle` occurs, overlapping occurrences included.
    #[must_use]
    pub fn find_all(&self, needle: &[char]) -> Vec<usize> {
        if needle.is_empty() || needle.len() > self.chars.len() {
            return Vec::new();
        }
        (0..=self.chars.len() - needle.len())
            .filter(|&start| self.chars[start..start + needle.len()] == *needle)
            .collect()
    }
}

/// True for the characters the whitespace rule treats as CJK: Han
/// (with extensions and compatibility ideographs), hiragana, katakana,
/// CJK radicals, symbols and punctuation, and full-width and half-width
/// forms. Hangul is not included: Korean separates words with spaces.
#[must_use]
pub fn is_cjk(c: char) -> bool {
    matches!(
        u32::from(c),
        0x2E80..=0x2FFF
            | 0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x3134F
    )
}

/// Invisible format characters the `nfkc` level removes.
#[must_use]
pub fn is_invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}' | '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}'
    )
}

/// Normalises `text` at `level`.
#[must_use]
pub fn normalize(text: &str, level: MatchLevel) -> Normalized {
    let original: Vec<char> = text.chars().collect();
    let mut chars: Vec<(char, [usize; 2])> = if level.nfkc() {
        nfkc(&original)
    } else {
        original
            .iter()
            .enumerate()
            .map(|(index, c)| (*c, [index, index + 1]))
            .collect()
    };
    if level.hyphenation() {
        chars = join_hyphenated(chars);
    }
    if level.whitespace() {
        chars = fold_whitespace(chars);
    }
    let (chars, spans) = chars.into_iter().unzip();
    Normalized { chars, spans }
}

/// Normalises a short piece of text (a quote, a prefix, a unit) and returns
/// it as a string.
#[must_use]
pub fn normalize_str(text: &str, level: MatchLevel) -> String {
    normalize(text, level).text()
}

fn nfkc(original: &[char]) -> Vec<(char, [usize; 2])> {
    let mut out = Vec::with_capacity(original.len());
    let mut index = 0;
    while index < original.len() {
        let start = index;
        index += 1;
        while index < original.len() && joins_previous(original[index]) {
            index += 1;
        }
        let chunk: String = original[start..index]
            .iter()
            .filter(|c| !is_invisible_format(**c))
            .collect();
        for c in chunk.nfkc() {
            if !is_invisible_format(c) {
                out.push((c, [start, index]));
            }
        }
    }
    out
}

/// A character that composes with the one before it: a combining mark, or
/// one whose compatibility decomposition starts with one (the half-width
/// katakana voiced sound marks).
fn joins_previous(c: char) -> bool {
    std::iter::once(c)
        .nfkd()
        .next()
        .is_some_and(|first| canonical_combining_class(first) != 0)
}

fn join_hyphenated(chars: Vec<(char, [usize; 2])>) -> Vec<(char, [usize; 2])> {
    let mut out = Vec::with_capacity(chars.len());
    let mut index = 0;
    while index < chars.len() {
        let (c, span) = chars[index];
        if matches!(c, '-' | '\u{2010}')
            && out
                .last()
                .is_some_and(|(before, _): &(char, _)| before.is_alphabetic() && !is_cjk(*before))
        {
            let mut next = index + 1;
            let mut line_break = false;
            while next < chars.len() && chars[next].0.is_whitespace() {
                line_break |= matches!(chars[next].0, '\n' | '\r' | '\u{2028}' | '\u{2029}');
                next += 1;
            }
            if line_break && next < chars.len() && chars[next].0.is_lowercase() {
                index = next;
                continue;
            }
        }
        out.push((c, span));
        index += 1;
    }
    out
}

fn fold_whitespace(chars: Vec<(char, [usize; 2])>) -> Vec<(char, [usize; 2])> {
    let mut out: Vec<(char, [usize; 2])> = Vec::with_capacity(chars.len());
    let mut index = 0;
    while index < chars.len() {
        if !chars[index].0.is_whitespace() {
            out.push(chars[index]);
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && chars[index].0.is_whitespace() {
            index += 1;
        }
        let before = out.last().map(|(c, _)| *c);
        let after = chars.get(index).map(|(c, _)| *c);
        let drop = match (before, after) {
            (Some(before), Some(after)) => is_cjk(before) || is_cjk(after),
            _ => true,
        };
        if !drop {
            out.push((' ', [chars[start].1[0], chars[index - 1].1[1]]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, level: MatchLevel) -> String {
        normalize_str(text, level)
    }

    #[test]
    fn exact_keeps_everything() {
        assert_eq!(at(" a\n b ", MatchLevel::Exact), " a\n b ");
    }

    #[test]
    fn whitespace_collapses_runs_and_drops_breaks_next_to_cjk() {
        assert_eq!(
            at("  Total\n\t findings ", MatchLevel::Whitespace),
            "Total findings"
        );
        assert_eq!(
            at("本見積の有\n効期限", MatchLevel::Whitespace),
            "本見積の有効期限"
        );
        assert_eq!(at("制御盤 A-1", MatchLevel::Whitespace), "制御盤A-1");
        assert_eq!(at("受注後\n45日", MatchLevel::Whitespace), "受注後45日");
        // Hangul keeps its spaces.
        assert_eq!(at("견적 번호", MatchLevel::Whitespace), "견적 번호");
        // Full-width digits are not changed before the nfkc level.
        assert_eq!(at("４５日", MatchLevel::Whitespace), "４５日");
    }

    #[test]
    fn nfkc_folds_compatibility_characters() {
        assert_eq!(at("４５日", MatchLevel::Nfkc), "45日");
        assert_eq!(at("ＡＢＣ　１２３", MatchLevel::Nfkc), "ABC 123");
        assert_eq!(at("ﬁnal", MatchLevel::Nfkc), "final");
        assert_eq!(at("40 ℃", MatchLevel::Nfkc), "40 °C");
        assert_eq!(at("ｶﾞｲﾄﾞ", MatchLevel::Nfkc), "ガイド");
        // A base character and its combining mark compose.
        assert_eq!(at("か\u{3099}", MatchLevel::Nfkc), "が");
        assert_eq!(at("e\u{301}", MatchLevel::Nfkc), "é");
        assert_eq!(at("soft\u{ad}ware\u{200b}", MatchLevel::Nfkc), "software");
        // Case and dashes are not equated.
        assert_eq!(at("Valve", MatchLevel::Nfkc), "Valve");
        assert_eq!(at("a\u{2212}b", MatchLevel::Nfkc), "a\u{2212}b");
    }

    #[test]
    fn hyphenation_joins_words_broken_across_lines_only() {
        assert_eq!(
            at("conditions of speci-\nfication", MatchLevel::Hyphenation),
            "conditions of specification"
        );
        assert_eq!(
            at("speci\u{2010}\n fication", MatchLevel::Hyphenation),
            "specification"
        );
        // Not at the end of a line, before a capital or a digit, or after a digit.
        assert_eq!(at("well-known", MatchLevel::Hyphenation), "well-known");
        assert_eq!(at("Pump P-\n7", MatchLevel::Hyphenation), "Pump P- 7");
        assert_eq!(at("North-\nEast", MatchLevel::Hyphenation), "North- East");
        assert_eq!(at("2026-\nabc", MatchLevel::Hyphenation), "2026- abc");
        // The nfkc level leaves the hyphen and the break.
        assert_eq!(at("speci-\nfication", MatchLevel::Nfkc), "speci- fication");
    }

    #[test]
    fn spans_point_back_into_the_original() {
        let text = "有\n効期限は３０日";
        let normalized = normalize(text, MatchLevel::Hyphenation);
        assert_eq!(normalized.text(), "有効期限は30日");
        let needle: Vec<char> = "30日".chars().collect();
        let starts = normalized.find_all(&needle);
        assert_eq!(starts, [5]);
        let range = normalized.original_range(5, 8).unwrap();
        let original: String = text
            .chars()
            .skip(range[0])
            .take(range[1] - range[0])
            .collect();
        assert_eq!(original, "３０日");
        let joined = normalize("speci-\nfication", MatchLevel::Hyphenation);
        assert_eq!(joined.original_range(0, joined.chars.len()), Some([0, 15]));
    }
}
