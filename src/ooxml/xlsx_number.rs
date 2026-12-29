//! The digits, literals and text section of a number format, and the
//! numerals Japanese Excel writes for `[DBNum1]`, `[DBNum2]` and `[DBNum3]`.

use super::xlsx::{GENERAL_CHARACTERS, general_number, round_half_up};

/// One piece of a number-format section.
#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Text(char),
    /// `0`, `#` or `?`.
    Digit(char),
    Point,
    Comma,
    /// `*x`: as many of it as there is room for.
    Fill(char),
    /// `General`, `G/標準` as Japanese Excel writes it, or the `@` that stands
    /// for the whole value.
    General,
}

/// Stands before the character that fills the cell; no format holds it.
pub(super) const FILL: char = '\u{1c}';

/// Which numerals `[DBNum1]` to `[DBNum3]` ask for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Numerals {
    /// 一二三
    Kanji,
    /// 壱弐参
    Formal,
    /// １２３
    FullWidth,
}

impl Numerals {
    pub(super) fn of(section: &str) -> Option<Self> {
        let section = section.to_ascii_lowercase();
        [
            ("[dbnum1]", Self::Kanji),
            ("[dbnum2]", Self::Formal),
            ("[dbnum3]", Self::FullWidth),
        ]
        .into_iter()
        .find_map(|(name, numerals)| section.contains(name).then_some(numerals))
    }

    fn digit(self, digit: char) -> char {
        let Some(value) = digit.to_digit(10) else {
            return digit;
        };
        let digits = match self {
            Self::Kanji => ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'],
            Self::Formal => ['〇', '壱', '弐', '参', '四', '伍', '六', '七', '八', '九'],
            Self::FullWidth => ['０', '１', '２', '３', '４', '５', '６', '７', '８', '９'],
        };
        digits[value as usize]
    }

    /// Each digit by itself: 2024 is 二〇二四.
    pub(super) fn digits(self, text: &str) -> String {
        text.chars().map(|digit| self.digit(digit)).collect()
    }

    /// The number with its places named: 2024 is 二千二十四.
    pub(super) fn number(self, text: &str) -> String {
        let (whole, fraction) = text
            .split_once('.')
            .map_or((text, None), |(whole, fraction)| (whole, Some(fraction)));
        let (sign, whole) = whole
            .strip_prefix('-')
            .map_or(("", whole), |whole| ("-", whole));
        if whole.is_empty()
            || whole.len() > 16
            || !whole.bytes().all(|digit| digit.is_ascii_digit())
        {
            return self.digits(text);
        }
        let small = match self {
            Self::Formal => ["", "拾", "百", "阡"],
            _ => ["", "十", "百", "千"],
        };
        let large = match self {
            Self::Formal => ["", "萬", "億", "兆"],
            _ => ["", "万", "億", "兆"],
        };
        let mut output = String::from(sign);
        let count = whole.len();
        let mut group = false;
        for (index, digit) in whole.chars().enumerate() {
            let place = count - 1 - index;
            if digit != '0' {
                group = true;
                // 百 is written without a 一 before it, except in 壱百.
                if digit != '1' || place % 4 == 0 || self != Self::Kanji {
                    output.push(self.digit(digit));
                }
                output.push_str(small[place % 4]);
            }
            if place % 4 == 0 {
                if group {
                    output.push_str(large[place / 4]);
                }
                group = false;
            }
        }
        if output.len() == sign.len() {
            output.push(self.digit('0'));
        }
        if let Some(fraction) = fraction {
            output.push('.');
            output.push_str(&self.digits(fraction));
        }
        output
    }
}

/// Takes a section apart. The second value is how often it says `%`.
fn pieces(section: &str) -> (Vec<Piece>, i32) {
    let mut pieces = Vec::new();
    let mut percent = 0;
    let mut characters = section.chars();
    while let Some(character) = characters.next() {
        if matches!(character, 'G' | 'g') {
            let ahead = characters.clone().take(6).collect::<String>();
            let length = if ahead.starts_with("/標準") {
                3
            } else if ahead.eq_ignore_ascii_case("eneral") {
                6
            } else {
                0
            };
            if length > 0 {
                characters.nth(length - 1);
                pieces.push(Piece::General);
                continue;
            }
        }
        match character {
            '"' => pieces.extend(
                characters
                    .by_ref()
                    .take_while(|&quoted| quoted != '"')
                    .map(Piece::Text),
            ),
            '\\' => pieces.extend(characters.next().map(Piece::Text)),
            // `_x` leaves the width of `x` blank, here a space; `*x` repeats
            // `x` to fill the cell.
            '_' => {
                characters.next();
                pieces.push(Piece::Text(' '));
            }
            '*' => pieces.extend(characters.next().map(Piece::Fill)),
            '[' => {
                let bracket = characters
                    .by_ref()
                    .take_while(|&inner| inner != ']')
                    .collect::<String>();
                // `[$€-407]` is a currency symbol and locale; colours and
                // conditions such as `[Red]` or `[<1000]` print nothing.
                if let Some(currency) = bracket.strip_prefix('$') {
                    let symbol = currency.split('-').next().unwrap_or_default();
                    pieces.extend(symbol.chars().map(Piece::Text));
                }
            }
            '0' | '#' | '?' => pieces.push(Piece::Digit(character)),
            '.' => pieces.push(Piece::Point),
            ',' => pieces.push(Piece::Comma),
            '@' => pieces.push(Piece::General),
            '%' => {
                percent += 1;
                pieces.push(Piece::Text('%'));
            }
            _ => pieces.push(Piece::Text(character)),
        }
    }
    (pieces, percent)
}

fn is_digit(piece: &Piece) -> bool {
    matches!(piece, Piece::Digit(_))
}

/// Shows `value`, not negative, as a section says: each digit takes the
/// place of a `0`, `#` or `?`, and the text between them stays where it is,
/// so 1234567 is 123-4567 in `000-0000`.
pub(super) fn format_section(value: f64, section: &str) -> String {
    let mut text = format_section_with_fill(value, section);
    if let Some(at) = text.find(FILL) {
        let character = text[at + FILL.len_utf8()..].chars().next();
        let end = at + FILL.len_utf8() + character.map_or(0, char::len_utf8);
        text.replace_range(at..end, "");
    }
    text
}

/// A number as [`format_section`] writes it, with [`FILL`] before the
/// character that the format repeats to fill the cell, if it has one.
pub(super) fn format_section_with_fill(value: f64, section: &str) -> String {
    let fill = |character: char| [FILL, character];
    let (mut pieces, percent) = pieces(section);
    let numerals = Numerals::of(section);
    let general = || {
        let text = general_number(value, GENERAL_CHARACTERS).unwrap_or_else(|| value.to_string());
        numerals.map_or_else(|| text.clone(), |numerals| numerals.number(&text))
    };
    let Some(first) = pieces.iter().position(is_digit) else {
        return pieces
            .iter()
            .map(|piece| match piece {
                Piece::Text(character) => character.to_string(),
                Piece::General => general(),
                Piece::Fill(character) => fill(*character).iter().collect(),
                Piece::Point => ".".into(),
                Piece::Comma => ",".into(),
                Piece::Digit(_) => String::new(),
            })
            .collect();
    };
    // Only the first point parts the digits; one that stands before them all,
    // as in `.00`, does too.
    let point = pieces.iter().position(|piece| *piece == Piece::Point);
    let whole_end = point.unwrap_or(pieces.len());
    let mut thousands = 0;
    let mut grouping = false;
    for index in 0..pieces.len() {
        if pieces[index] != Piece::Comma {
            continue;
        }
        let end = if index < whole_end {
            whole_end
        } else {
            pieces.len()
        };
        if index < first {
            pieces[index] = Piece::Text(',');
        } else if !pieces[index..end].iter().any(is_digit) {
            // After the last digit each comma divides by a thousand.
            thousands += 1;
        } else {
            grouping |= index < whole_end;
        }
    }
    let decimals = pieces[whole_end..].iter().filter(|p| is_digit(p)).count();
    let scaled = value.abs() * 100f64.powi(percent) / 1_000f64.powi(thousands);
    let rounded = round_half_up(scaled, decimals.min(30));
    let (whole, fraction) = rounded.split_once('.').unwrap_or((&rounded, ""));
    let whole = whole.trim_start_matches('0').as_bytes();
    // From the end, `#` shows no zero and `?` a space for it.
    let mut fraction = fraction.chars().map(Some).collect::<Vec<_>>();
    let codes = pieces[whole_end..].iter().filter_map(|piece| match piece {
        Piece::Digit(code) => Some(*code),
        _ => None,
    });
    let codes = codes.collect::<Vec<_>>();
    for (digit, code) in fraction.iter_mut().zip(&codes).rev() {
        match code {
            '#' if *digit == Some('0') => *digit = None,
            '?' if *digit == Some('0') => *digit = Some(' '),
            _ => break,
        }
    }
    let show = |digit: char| numerals.map_or(digit, |numerals| numerals.digit(digit));
    let places = pieces[..whole_end].iter().filter(|p| is_digit(p)).count();
    let mut output = String::new();
    let mut place = places;
    let push_whole = |output: &mut String, place: usize, code: char| {
        let digit = whole
            .len()
            .checked_sub(place)
            .and_then(|index| whole.get(index))
            .map(|digit| char::from(*digit));
        let digit = match (digit, code) {
            (Some(digit), _) => show(digit),
            (None, '0') => show('0'),
            (None, '?') => ' ',
            _ => return,
        };
        output.push(digit);
        if grouping && place > 1 && (place - 1).is_multiple_of(3) && digit != ' ' {
            output.push(',');
        }
    };
    if places == 0 {
        // `.00` still shows the digits before the point.
        for place in (1..=whole.len()).rev() {
            push_whole(&mut output, place, '#');
        }
    }
    let mut fraction = fraction.into_iter();
    for (index, piece) in pieces.iter().enumerate() {
        match piece {
            Piece::Text(character) => output.push(*character),
            Piece::Fill(character) => output.extend(fill(*character)),
            Piece::General => output.push_str(&general()),
            Piece::Point if Some(index) == point => {
                output.push(if numerals == Some(Numerals::FullWidth) {
                    '．'
                } else {
                    '.'
                });
            }
            Piece::Point => output.push('.'),
            Piece::Comma => {}
            Piece::Digit(code) if index < whole_end => {
                if place == places {
                    // The first digit's place takes those that have none.
                    for more in (places + 1..=whole.len()).rev() {
                        push_whole(&mut output, more, '#');
                    }
                }
                push_whole(&mut output, place, *code);
                place -= 1;
            }
            Piece::Digit(_) => output.extend(fraction.next().flatten().map(show)),
        }
    }
    output
}

/// What a cell shows of a text: the section for text, or the text itself.
pub(super) fn format_text(text: &str, sections: &[&str]) -> Option<String> {
    let last = *sections.last()?;
    let (pieces, _) = pieces(last);
    let has_text = pieces.contains(&Piece::General) && last.contains('@');
    if !has_text && sections.len() < 4 {
        return None;
    }
    let mut output = String::new();
    for piece in &pieces {
        match piece {
            Piece::Text(character) => output.push(*character),
            Piece::General => output.push_str(text),
            Piece::Digit(code) => output.push(*code),
            Piece::Point => output.push('.'),
            Piece::Comma => output.push(','),
            Piece::Fill(_) => {}
        }
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::{Numerals, format_section, format_text};

    #[test]
    fn digits_go_around_the_text_between_them() {
        for (value, code, expected) in [
            (1_234_567.0, "000-0000", "123-4567"),
            (312_345_678.0, "00-0000-0000", "03-1234-5678"),
            (20_241_225.0, "0000\"/\"00\"/\"00", "2024/12/25"),
            (12.0, "000-0000", "000-0012"),
            (1_234_567.0, "#,##0", "1,234,567"),
            (1_234_567.0, "#,##0,", "1,235"),
            (1_234_567.0, "#,##0.0,,\"百万\"", "1.2百万"),
            (12.0, "0,000", "0,012"),
            (1.5, "0.##", "1.5"),
            (1.0, "0.##", "1."),
            (1.25, "#,##0.0##", "1.25"),
            (0.5, "#.00", ".50"),
            (12.5, ".00", "12.50"),
            (3.0, "??0", "  3"),
            (2.5, "0.0??", "2.5  "),
            (0.0, "#", ""),
            (0.123, "0.0%", "12.3%"),
            (5.0, "\"第\"0\"回\"", "第5回"),
            (7.0, "@\"様\"", "7様"),
        ] {
            assert_eq!(format_section(value, code), expected, "{code}");
        }
    }

    #[test]
    fn japanese_numerals_follow_excel() {
        for (value, code, expected) in [
            (1_234.0, "[DBNum1]General", "千二百三十四"),
            (1_234.0, "[DBNum2][$-411]G/標準", "壱阡弐百参拾四"),
            (1_234.0, "[DBNum1]###0", "一二三四"),
            (1_234.0, "[DBNum3]0", "１２３４"),
            (100_000.0, "[DBNum1]G/標準\"円\"", "十万円"),
            (120_340_000.0, "[DBNum1]General", "一億二千三十四万"),
            (0.0, "[DBNum1]General", "〇"),
            (2_024.0, "[DBNum1]0", "二〇二四"),
            (10.5, "[DBNum1]General", "十.五"),
        ] {
            assert_eq!(format_section(value, code), expected, "{code}");
        }
        assert_eq!(Numerals::FullWidth.number("25"), "２十５");
    }

    #[test]
    fn text_takes_the_section_for_text() {
        assert_eq!(format_text("山田", &["@\"様\""]).as_deref(), Some("山田様"));
        assert_eq!(
            format_text("山田", &["0", "-0", "0", "\"〒\"@"]).as_deref(),
            Some("〒山田")
        );
        assert_eq!(format_text("山田", &["", "", "", ""]).as_deref(), Some(""));
        assert_eq!(
            format_text("山田", &["yyyy/m/d", "@"]).as_deref(),
            Some("山田")
        );
        assert_eq!(format_text("山田", &["0.00"]), None);
    }
}
