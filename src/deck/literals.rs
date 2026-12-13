//! Numbers a model wrote itself instead of taking them from the data.
//!
//! A number literal is, in text outside `{{...}}` bindings and outside the
//! deck's `allow_literals`:
//!
//! - any character Unicode counts as a number (general categories Nd, Nl
//!   and No): ASCII and full-width digits, Roman numerals (Ⅲ), circled
//!   numbers (①), fractions (½), superscripts (²) and 〇; with the
//!   separators between its digits (`1,980`, `3.5`, `2027-04-01`, `12:30`),
//!   a currency sign before it and a percent sign after it;
//! - a run of the kanji numerals 一二三四五六七八九十百千万億兆 directly
//!   followed by a unit of amount, time or count: 円, 年, か月 (ヶ月, カ月,
//!   ケ月), 件, 台, 割, 倍 or a percent sign (`一億二千万円`, `三年`).
//!
//! Kanji numerals in ordinary words (一部, 統一, 万一) and numbers spelled
//! out in words (`twelve`, `十二`) are not found. Headings get no exception:
//! a numbered heading takes its number from `{{page}}`, and a heading that
//! must name a number (`FY2027`) puts it in the data or in `allow_literals`.

/// Kanji that write numbers.
const KANJI_NUMERALS: &str = "〇一二三四五六七八九十百千万億兆";
/// Units that make a run of kanji numerals an amount, a time or a count.
const KANJI_UNITS: [&str; 12] = [
    "円", "年", "か月", "ヶ月", "カ月", "ケ月", "件", "台", "割", "倍", "%", "％",
];
const CURRENCY_SIGNS: &str = "$¥￥€£₩₹";
const SEPARATORS: &str = ",.:/-'，．：／";

/// The text with every `{{...}}` binding and every allowed literal
/// replaced by a space. An unclosed `{{` is left as it is.
fn masked(text: &str, allowed: &[String]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(length) = rest[start + 2..].find("}}") else {
            break;
        };
        out.push_str(&rest[..start]);
        out.push(' ');
        rest = &rest[start + 4 + length..];
    }
    out.push_str(rest);
    let mut allowed: Vec<&String> = allowed.iter().filter(|text| !text.is_empty()).collect();
    allowed.sort_by_key(|text| std::cmp::Reverse(text.len()));
    for literal in allowed {
        out = out.replace(literal.as_str(), " ");
    }
    out
}

/// The number literals in `text`, in order, as written.
#[must_use]
pub fn number_literals(text: &str, allowed: &[String]) -> Vec<String> {
    let characters: Vec<char> = masked(text, allowed).chars().collect();
    let mut found = Vec::new();
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        if character.is_numeric() {
            let mut start = index;
            if start > 0 && CURRENCY_SIGNS.contains(characters[start - 1]) {
                start -= 1;
            }
            let mut end = index + 1;
            while end < characters.len() {
                if characters[end].is_numeric() {
                    end += 1;
                } else if SEPARATORS.contains(characters[end])
                    && characters
                        .get(end + 1)
                        .is_some_and(|next| next.is_numeric())
                {
                    end += 2;
                } else {
                    break;
                }
            }
            if characters
                .get(end)
                .is_some_and(|next| matches!(next, '%' | '％'))
            {
                end += 1;
            }
            found.push(characters[start..end].iter().collect());
            index = end;
            continue;
        }
        if KANJI_NUMERALS.contains(character) {
            let mut end = index;
            while end < characters.len() && KANJI_NUMERALS.contains(characters[end]) {
                end += 1;
            }
            let after: String = characters[end..characters.len().min(end + 2)]
                .iter()
                .collect();
            let unit = KANJI_UNITS.iter().find(|unit| after.starts_with(**unit));
            if let Some(unit) = unit {
                let mut literal: String = characters[index..end].iter().collect();
                literal.push_str(unit);
                found.push(literal);
                index = end + unit.chars().count();
                continue;
            }
            index = end;
            continue;
        }
        index += 1;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::number_literals;

    fn found(text: &str) -> Vec<String> {
        number_literals(text, &[])
    }

    #[test]
    fn bindings_and_words_are_not_literals() {
        assert!(found("Initial cost {{a_initial}}").is_empty());
        assert!(found("Option A, Option B and Option C").is_empty());
        assert!(found("一部の設備を統一し、万一に備える").is_empty());
        assert!(found("三つの案").is_empty());
        assert!(found("{{page}} / {{pages}}").is_empty());
        assert!(found("").is_empty());
    }

    #[test]
    fn digits_amounts_and_dates_are_literals() {
        assert_eq!(found("Cost ¥48,000,000 in total"), ["¥48,000,000"]);
        assert_eq!(found("FY2027 plan"), ["2027"]);
        assert_eq!(found("by 2027-04-01."), ["2027-04-01"]);
        assert_eq!(found("downtime fell 50%"), ["50%"]);
        assert_eq!(found("第3案"), ["3"]);
        assert_eq!(found("５年で回収"), ["５"]);
        assert_eq!(found("① 目的 ② 現状"), ["①", "②"]);
        assert_eq!(found("Ⅲ期"), ["Ⅲ"]);
        assert_eq!(found("1.5x faster, 3 lines"), ["1.5", "3"]);
        assert_eq!(found("{{a_initial}} × 3"), ["3"]);
    }

    #[test]
    fn kanji_numerals_count_only_before_a_unit() {
        assert_eq!(found("総額一億二千万円"), ["一億二千万円"]);
        assert_eq!(found("三年で回収"), ["三年"]);
        assert_eq!(found("二割削減"), ["二割"]);
        assert_eq!(found("十二か月"), ["十二か月"]);
        assert!(found("十分に検討した").is_empty());
    }

    #[test]
    fn allowed_literals_and_unclosed_bindings() {
        let allowed = ["ISO 9001".to_owned()];
        assert!(number_literals("Certified to ISO 9001", &allowed).is_empty());
        assert_eq!(
            number_literals("ISO 9001 and ISO 14001", &allowed),
            ["14001"]
        );
        assert_eq!(found("{{a 3"), ["3"]);
    }
}
