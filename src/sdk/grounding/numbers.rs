//! Numbers and units read from claims and from the document's text.
//!
//! Text is read after the `hyphenation` normalisation (see
//! [`super::normalize`]), so full-width digits count as digits. A number is
//! ASCII digits, optionally grouped in threes by commas (`1,200,000`), with
//! an optional decimal part (`3.5`). A percentage can instead use a single
//! comma with one or two fractional digits (`0,25 %`).
//! A PDF can draw one number as several strings of one operator, which
//! the index keeps as separate elements with a line break between them;
//! [`super::verify`] leaves out those line breaks, and only those, before
//! the cited text comes here.
//! A minus sign (U+002D or U+2212) right
//! before it, after a space, an opening bracket or the start, makes it
//! negative. Digits that are part of an identifier are not numbers: right
//! after an ASCII letter (`IP54`, `A1`), or after `-`, `_` or `/` that
//! follows a letter or digit (`A-1`, `Q-2026-0042`, `5Y7/1`), or right
//! before `-`, `_` or `/` and a letter or digit (`2026-12`).
//!
//! A unit belongs to a number when the text right after it (past spaces)
//! starts with the unit at a unit boundary (see `unit_ends_here`), or the
//! text right before it (past spaces) ends with the unit, for currency
//! signs such as `¥` and `$`.

use super::normalize::{MatchLevel, normalize_str};

/// One number found in text.
#[derive(Clone, Debug, PartialEq)]
pub struct NumberToken {
    pub value: f64,
    /// As written, after normalisation.
    pub text: String,
    /// `[start, end)` in the normalised text, in characters.
    pub range: [usize; 2],
}

fn is_separator(c: char) -> bool {
    matches!(c, '-' | '_' | '/')
}

/// One compact decimal comma, only with a percent sign. Do not take
/// the tail of a longer numeric list or mixed punctuation as a rate.
/// Whitespace can separate the unit, but not the digits or comma.
fn decimal_percent_end(chars: &[char], start: usize, end: usize) -> Option<usize> {
    if start >= 2 && matches!(chars[start - 1], ',' | '.') && chars[start - 2].is_ascii_digit() {
        return None;
    }
    let [',', '0'..='9', rest @ ..] = &chars[end..] else {
        return None;
    };
    let after = end + 2 + usize::from(rest.first().is_some_and(char::is_ascii_digit));
    matches!(&chars[after..], ['%', ..] | [' ', '%', ..]).then_some(after)
}

/// The numbers in `text`, which must already be normalised.
#[must_use]
pub fn numbers_in(chars: &[char]) -> Vec<NumberToken> {
    let mut found = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if !chars[index].is_ascii_digit()
            || (index > 0 && (chars[index - 1].is_ascii_digit() || chars[index - 1] == '.'))
        {
            index += 1;
            continue;
        }
        let start = index;
        let mut end = index;
        while end < chars.len() && chars[end].is_ascii_digit() {
            end += 1;
        }
        let first_group = end - start;
        let decimal_percent = decimal_percent_end(chars, start, end);
        if let Some(after) = decimal_percent {
            end = after;
        } else if first_group <= 3 {
            while end + 4 <= chars.len()
                && chars[end] == ','
                && chars[end + 1..end + 4].iter().all(char::is_ascii_digit)
                && chars.get(end + 4).is_none_or(|c| !c.is_ascii_digit())
            {
                end += 4;
            }
        }
        if end + 1 < chars.len() && chars[end] == '.' && chars[end + 1].is_ascii_digit() {
            end += 1;
            while end < chars.len() && chars[end].is_ascii_digit() {
                end += 1;
            }
        }
        index = end;
        let before = start.checked_sub(1).map(|i| chars[i]);
        let before2 = start.checked_sub(2).map(|i| chars[i]);
        let after = chars.get(end).copied();
        let after2 = chars.get(end + 1).copied();
        let identifier = before.is_some_and(|c| c.is_ascii_alphabetic())
            || (before.is_some_and(is_separator)
                && before2.is_some_and(|c| c.is_ascii_alphanumeric()))
            || (after.is_some_and(is_separator)
                && after2.is_some_and(|c| c.is_ascii_alphanumeric()));
        if identifier {
            continue;
        }
        let text: String = chars[start..end].iter().collect();
        let decimal = if decimal_percent.is_some() { "." } else { "" };
        let Ok(mut value) = text.replace(',', decimal).parse::<f64>() else {
            continue;
        };
        let mut range_start = start;
        if matches!(before, Some('-' | '\u{2212}'))
            && before2
                .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '（' | ':' | '：'))
        {
            value = -value;
            range_start -= 1;
        }
        found.push(NumberToken {
            value,
            text: chars[range_start..end].iter().collect(),
            range: [range_start, end],
        });
    }
    found
}

/// The numbers in `text`, normalised first.
#[must_use]
pub fn numbers(text: &str) -> Vec<NumberToken> {
    let chars: Vec<char> = normalize_str(text, MatchLevel::Hyphenation)
        .chars()
        .collect();
    numbers_in(&chars)
}

/// Whether two numbers are the same: equal to one part in 10^9.
#[must_use]
pub fn same_number(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

/// Do not truncate a name (kW), an attached power (m² normalises to m2)
/// or a denominator (kg/m³). A space before a digit can separate two
/// readings, and a slash followed by a number can separate two quantities.
/// Do not join them or treat digits after a Japanese counter as powers.
fn unit_ends_here(last: char, rest: &[char]) -> bool {
    if let Some(next) = rest.first()
        && (next.is_ascii_alphabetic() || (last.is_ascii_alphabetic() && next.is_ascii_digit()))
    {
        return false;
    }
    // Normalisation collapses whitespace, including element breaks.
    let rest = rest.strip_prefix(&[' ']).unwrap_or(rest);
    if let ['/' | '⁄' | '∕', denominator @ ..] = rest {
        let denominator = denominator.strip_prefix(&[' ']).unwrap_or(denominator);
        if denominator
            .first()
            .is_some_and(|c| c.is_alphabetic() || *c == '°')
        {
            return false;
        }
    }
    true
}

/// Whether `unit` is written next to the number at `range` in `chars`
/// (normalised text): after it, or before it for a currency sign.
#[must_use]
pub fn unit_next_to(chars: &[char], range: [usize; 2], unit: &str) -> bool {
    let unit: Vec<char> = normalize_str(unit, MatchLevel::Hyphenation)
        .chars()
        .collect();
    if unit.is_empty() {
        return true;
    }
    let mut after = range[1];
    while after < chars.len() && chars[after] == ' ' {
        after += 1;
    }
    if chars.len() >= after + unit.len()
        && chars[after..after + unit.len()] == unit[..]
        && unit_ends_here(unit[unit.len() - 1], &chars[after + unit.len()..])
    {
        return true;
    }
    // A free-standing unit before this number can belong to the previous
    // value ("10 kg 20", "2026年5月"). Only currency signs can be prefixes.
    if !currency_prefix(&unit) {
        return false;
    }
    let mut before = range[0];
    while before > 0 && chars[before - 1] == ' ' {
        before -= 1;
    }
    before >= unit.len()
        && chars[before - unit.len()..before] == unit[..]
        && (before == unit.len() || !chars[before - unit.len() - 1].is_ascii_alphabetic())
}

/// Currency signs after NFKC. Include a short uppercase qualifier as in
/// the template formatter's CA$, HK$ and CN¥, but not a bare word or code.
fn currency_prefix(unit: &[char]) -> bool {
    // NFKC expands the rupee and rial signs to letters.
    if matches!(unit, ['R', 's'] | ['ر', 'ی', 'ا', 'ل']) {
        return true;
    }
    let Some((&sign, qualifier)) = unit.split_last() else {
        return false;
    };
    if qualifier.len() > 3 || !qualifier.iter().all(char::is_ascii_uppercase) {
        return false;
    }
    // Unicode General_Category=Sc; the fullwidth forms fold into these.
    matches!(sign,
        '$' | '¢'..='¥' | '֏' | '؋' | '\u{07fe}'..='\u{07ff}'
        | '\u{09f2}'..='\u{09f3}' | '\u{09fb}' | '\u{0af1}' | '\u{0bf9}'
        | '฿' | '៛' | '\u{20a0}'..='\u{20c4}' | '\u{a838}'
        | '\u{11fdd}'..='\u{11fe0}' | '\u{1e2ff}' | '\u{1ecb0}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(text: &str) -> Vec<f64> {
        numbers(text).into_iter().map(|token| token.value).collect()
    }

    #[test]
    fn reads_grouped_decimal_and_full_width_numbers() {
        assert_eq!(values("1,200 円"), [1200.0]);
        assert_eq!(values("1,200,000 円と 12,000"), [1_200_000.0, 12_000.0]);
        assert_eq!(values("3.5 kW"), [3.5]);
        assert_eq!(values("受注後４５日"), [45.0]);
        assert_eq!(values("２０２６年１２月１日"), [2026.0, 12.0, 1.0]);
        // Commas that are not thousands separators.
        assert_eq!(values("1234,567"), [1234.0, 567.0]);
        assert_eq!(values("1,23"), [1.0, 23.0]);
        assert_eq!(values("total 1,200"), [1200.0]);
    }

    #[test]
    fn a_decimal_comma_percentage_is_one_number_with_its_original_range() {
        assert_eq!(
            numbers("à −0,25 %"),
            [NumberToken {
                value: -0.25,
                text: "−0,25".into(),
                range: [2, 7],
            }]
        );
        assert_eq!(values("1,5% ０，２５\u{a0}％ 1,05 %"), [1.5, 0.25, 1.05]);
        assert_eq!(values("1,250 % 1,250.5% 0.25 %"), [1250.0, 1250.5, 0.25]);
        assert_eq!(
            values("1, 5% 2,\n7 % 0\n,25 %"),
            [1.0, 5.0, 2.0, 7.0, 0.0, 25.0]
        );
        assert_eq!(values("1,2,3%"), [1.0, 2.0, 3.0]);
        assert_eq!(values("1,5 1,25 kg"), [1.0, 5.0, 1.0, 25.0]);
        assert!(numbers("A-1,5 %").is_empty());
    }

    #[test]
    fn identifiers_are_not_numbers() {
        assert_eq!(values("制御盤 A-1"), Vec::<f64>::new());
        assert_eq!(values("Q-2026-0042"), Vec::<f64>::new());
        assert_eq!(values("IP54 以上"), Vec::<f64>::new());
        assert_eq!(values("Pump P-7: vibration"), Vec::<f64>::new());
        assert_eq!(values("2026-12-01"), Vec::<f64>::new());
    }

    #[test]
    fn a_minus_sign_after_a_space_is_negative() {
        assert_eq!(values("−5 ℃ から 40 ℃"), [-5.0, 40.0]);
        assert_eq!(values("range -10 to 10"), [-10.0, 10.0]);
    }

    #[test]
    fn units_are_read_next_to_the_number() {
        let check = |text: &str, unit: &str| {
            let chars: Vec<char> = normalize_str(text, MatchLevel::Hyphenation)
                .chars()
                .collect();
            let token = &numbers_in(&chars)[0];
            unit_next_to(&chars, token.range, unit)
        };
        assert!(check("3.5 kW とする", "kW"));
        assert!(!check("3.5 kW とする", "W"));
        assert!(!check("3.5 kW とする", "k"));
        assert!(check("1,200 円", "円"));
        assert!(check("1,200円", "円"));
        assert!(check("40 ℃", "℃"));
        assert!(check("40 ℃", "°C"));
        assert!(check("¥1,200", "¥"));
        assert!(check("85 % 以下", "%"));
        assert!(!check("85 % 以下", "mm"));
        assert!(!check("23m2", "m"));
        assert!(!check("23 ㎡", "m"));
        assert!(check("23 ㎡", "m²"));
        assert!(!check("15 µg／m³", "μg"));
        assert!(!check("10 kg / m3", "kg"));
        assert!(!check("40 km\n/\nh", "km"));
        assert!(check("40 km\n/\nh", "km / h"));
        assert!(check("2400 kg/m\n3", "kg/m 3"));
        assert!(!check("2400 kg/m\n3", "kg/m³"));
        assert!(check("12 kg\n15 kg", "kg"));
        assert!(check("12 kg / 15 kg", "kg"));
        assert!(check("2026年12月", "年"));
    }

    #[test]
    fn only_currency_signs_can_precede_a_number() {
        let check = |text: &str, unit: &str| {
            let chars: Vec<char> = normalize_str(text, MatchLevel::Hyphenation)
                .chars()
                .collect();
            let token = numbers_in(&chars).pop().unwrap();
            unit_next_to(&chars, token.range, unit)
        };
        assert!(!check("10 kg 20", "kg"));
        assert!(!check("10 kg\n20", "kg"));
        assert!(check("10 kg 20 mm", "mm"));
        assert!(!check("2026年5月", "年"));
        assert!(check("2026年5月", "月"));
        assert!(check("5 USD", "USD"));
        assert!(!check("kg 20", "kg"));
        for unit in ["$", "￥", "€", "£", "₩", "₹", "₨", "﷼", "CA$", "CN¥"] {
            assert!(check(&format!("{unit} 20"), unit), "{unit}");
        }
        assert!(!check("CA$ 20", "$"));
    }

    #[test]
    fn numbers_are_compared_to_one_part_in_a_billion() {
        assert!(same_number(1200.0, 1200.0000000001));
        assert!(!same_number(1200.0, 12000.0));
        assert!(same_number(0.1 + 0.2, 0.3));
    }
}
