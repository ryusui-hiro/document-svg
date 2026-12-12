//! Reading a record's values by their field's type and writing them as
//! text: numbers, money, dates, booleans and lists, by locale.

use serde_json::Value;

use super::model::{CurrencyDisplay, Field, FieldKind};

/// A value read by its field's type.
#[derive(Clone, Debug, PartialEq)]
pub enum Typed {
    Text(String),
    /// A decimal number as digits, so nothing is lost to binary floating point.
    Number(Decimal),
    Money {
        amount: Decimal,
        currency: String,
    },
    Date(chrono::NaiveDate),
    Boolean(bool),
    Image(String),
    List(Vec<Value>),
}

/// A decimal number kept as its digits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decimal {
    pub negative: bool,
    /// Integer digits, without leading zeros (`"0"` for none).
    pub integer: String,
    /// Fraction digits, as given.
    pub fraction: String,
}

impl Decimal {
    /// Reads `-12.50`, `3`, `1e3`. Grouping separators are refused, since a
    /// comma means a thousands separator in one locale and a decimal mark in
    /// another.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (negative, body) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (mantissa, exponent) = match body.find(['e', 'E']) {
            Some(at) => {
                let exponent = body[at + 1..]
                    .parse::<i32>()
                    .map_err(|_| format!("{text:?} is not a number"))?;
                (&body[..at], exponent)
            }
            None => (body, 0),
        };
        let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        if (integer.is_empty() && fraction.is_empty())
            || !integer.chars().all(|c| c.is_ascii_digit())
            || !fraction.chars().all(|c| c.is_ascii_digit())
        {
            return Err(if text.contains(',') {
                format!(
                    "{text:?} is not a number: write it without thousands separators, with . as the decimal mark"
                )
            } else {
                format!("{text:?} is not a number")
            });
        }
        if exponent.unsigned_abs() > 64 {
            return Err(format!("{text:?} is too large or too small"));
        }
        let mut digits = format!("{integer}{fraction}");
        let mut point = i64::try_from(integer.len()).unwrap_or(0) + i64::from(exponent);
        if point < 0 {
            digits.insert_str(0, &"0".repeat(point.unsigned_abs() as usize));
            point = 0;
        }
        let point = point as usize;
        if digits.len() < point {
            digits.push_str(&"0".repeat(point - digits.len()));
        }
        let (integer, fraction) = digits.split_at(point);
        let integer = integer.trim_start_matches('0');
        let integer = if integer.is_empty() { "0" } else { integer };
        let zero = integer == "0" && fraction.chars().all(|c| c == '0');
        Ok(Self {
            negative: negative && !zero,
            integer: integer.to_owned(),
            fraction: fraction.to_owned(),
        })
    }

    /// The number as an `f64`, for comparisons.
    #[must_use]
    pub fn to_f64(&self) -> f64 {
        let text = format!(
            "{}{}.{}0",
            if self.negative { "-" } else { "" },
            self.integer,
            self.fraction
        );
        text.parse().unwrap_or(0.0)
    }

    /// Rounded to `decimals` fraction digits, half away from zero.
    #[must_use]
    pub fn round(&self, decimals: usize) -> Self {
        if self.fraction.len() <= decimals {
            let mut fraction = self.fraction.clone();
            fraction.push_str(&"0".repeat(decimals - fraction.len()));
            return Self {
                fraction,
                ..self.clone()
            };
        }
        let up = self.fraction.as_bytes()[decimals] >= b'5';
        let mut digits: Vec<u8> = format!("{}{}", self.integer, &self.fraction[..decimals])
            .bytes()
            .collect();
        if up {
            let mut index = digits.len();
            loop {
                if index == 0 {
                    digits.insert(0, b'1');
                    break;
                }
                index -= 1;
                if digits[index] == b'9' {
                    digits[index] = b'0';
                } else {
                    digits[index] += 1;
                    break;
                }
            }
        }
        let text = String::from_utf8(digits).unwrap_or_default();
        let (integer, fraction) = text.split_at(text.len() - decimals);
        let integer = integer.trim_start_matches('0');
        let integer = if integer.is_empty() { "0" } else { integer };
        let zero = integer == "0" && fraction.chars().all(|c| c == '0');
        Self {
            negative: self.negative && !zero,
            integer: integer.to_owned(),
            fraction: fraction.to_owned(),
        }
    }
}

/// How a locale writes numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumberStyle {
    pub group: &'static str,
    pub decimal: &'static str,
    /// Currency after the amount, separated by a no-break space.
    pub currency_after: bool,
}

/// The number style of a BCP 47 locale, and whether the locale is one this
/// table knows (unknown ones are written as English).
#[must_use]
pub fn number_style(locale: &str) -> (NumberStyle, bool) {
    let language = locale
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let english = NumberStyle {
        group: ",",
        decimal: ".",
        currency_after: false,
    };
    match language.as_str() {
        "en" | "ja" | "zh" | "ko" | "th" | "he" | "ms" | "hi" => (english, true),
        "de" | "es" | "it" | "nl" | "pt" | "id" | "tr" | "da" | "el" => (
            NumberStyle {
                group: ".",
                decimal: ",",
                currency_after: true,
            },
            true,
        ),
        "fr" | "sv" | "nb" | "no" | "fi" | "pl" | "cs" | "ru" | "uk" => (
            NumberStyle {
                group: "\u{a0}",
                decimal: ",",
                currency_after: true,
            },
            true,
        ),
        _ => (english, false),
    }
}

/// Digits after the decimal mark for an ISO 4217 currency.
#[must_use]
pub fn minor_unit(currency: &str) -> usize {
    match currency {
        "JPY" | "KRW" | "VND" | "CLP" | "ISK" | "UGX" | "PYG" | "XOF" | "XAF" => 0,
        "BHD" | "KWD" | "OMR" | "JOD" | "TND" | "LYD" | "IQD" => 3,
        _ => 2,
    }
}

/// The common symbol of a currency, or its code when it has none or the
/// symbol would be ambiguous in `locale`.
#[must_use]
pub fn currency_symbol(currency: &str, locale: &str) -> String {
    let language = locale.split(['-', '_']).next().unwrap_or("");
    match currency {
        "USD" => "$",
        "EUR" => "€",
        "GBP" => "£",
        "JPY" => "¥",
        "CNY" if language == "zh" => "¥",
        "CNY" => "CN¥",
        "KRW" => "₩",
        "INR" => "₹",
        "TWD" => "NT$",
        "HKD" => "HK$",
        "AUD" => "A$",
        "CAD" => "CA$",
        _ => return currency.to_owned(),
    }
    .to_owned()
}

/// Writes `value` with `style`: grouped integer digits and the fraction.
#[must_use]
pub fn write_number(value: &Decimal, style: NumberStyle, grouping: bool) -> String {
    let mut integer = String::new();
    let digits = value.integer.as_bytes();
    for (index, digit) in digits.iter().enumerate() {
        if grouping && index > 0 && (digits.len() - index).is_multiple_of(3) {
            integer.push_str(style.group);
        }
        integer.push(char::from(*digit));
    }
    let mut text = String::new();
    if value.negative {
        text.push('-');
    }
    text.push_str(&integer);
    if !value.fraction.is_empty() {
        text.push_str(style.decimal);
        text.push_str(&value.fraction);
    }
    text
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// Whether a raw value counts as missing: absent, null, blank text or an
/// empty list.
#[must_use]
pub fn is_missing(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.trim().is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        _ => false,
    }
}

/// Reads `value` as `field` says. `currency` is the record's currency code
/// for money given by `currency_field`.
pub fn read_value(field: &Field, value: &Value, currency: Option<&str>) -> Result<Typed, String> {
    let kind = field.kind();
    let text = || text_of(value).ok_or_else(|| format!("a {} cannot be {value}", kind.name()));
    Ok(match kind {
        FieldKind::Text => Typed::Text(text()?),
        FieldKind::Number => Typed::Number(Decimal::parse(&text()?)?),
        FieldKind::Money => {
            let currency = field
                .currency
                .as_deref()
                .or(currency)
                .ok_or("the currency is missing")?
                .trim()
                .to_ascii_uppercase();
            if currency.len() != 3 || !currency.chars().all(|c| c.is_ascii_uppercase()) {
                return Err(format!("{currency:?} is not an ISO 4217 currency code"));
            }
            Typed::Money {
                amount: Decimal::parse(&text()?)?,
                currency,
            }
        }
        FieldKind::Date => {
            let text = text()?;
            let date = chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
                .map_err(|_| format!("{text:?} is not a date written YYYY-MM-DD"))?;
            Typed::Date(date)
        }
        FieldKind::Boolean => match value {
            Value::Bool(flag) => Typed::Boolean(*flag),
            _ => match text()?.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" | "y" => Typed::Boolean(true),
                "false" | "no" | "0" | "n" => Typed::Boolean(false),
                other => return Err(format!("{other:?} is not true or false")),
            },
        },
        FieldKind::Image => Typed::Image(text()?.trim().to_owned()),
        FieldKind::List => match value {
            Value::Array(items) => Typed::List(items.clone()),
            _ => {
                let separator = field.separator.as_deref().unwrap_or("|");
                Typed::List(
                    text()?
                        .split(separator)
                        .map(str::trim)
                        .filter(|item| !item.is_empty())
                        .map(|item| Value::String(item.to_owned()))
                        .collect(),
                )
            }
        },
    })
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Writes `date` with a `YYYY`/`MM`/`M`/`DD`/`D`/`MMM`/`MMMM` pattern.
#[must_use]
pub fn write_date(date: chrono::NaiveDate, pattern: &str) -> String {
    use chrono::Datelike;
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(character) = rest.chars().next() {
        if character == '['
            && let Some(end) = rest.find(']')
        {
            out.push_str(&rest[1..end]);
            rest = &rest[end + 1..];
            continue;
        }
        let month = date.month0() as usize;
        let tokens: [(&str, String); 7] = [
            ("YYYY", format!("{:04}", date.year())),
            ("MMMM", MONTHS[month].to_owned()),
            ("MMM", MONTHS[month][..3].to_owned()),
            ("MM", format!("{:02}", date.month())),
            ("M", date.month().to_string()),
            ("DD", format!("{:02}", date.day())),
            ("D", date.day().to_string()),
        ];
        if let Some((token, value)) = tokens.iter().find(|(token, _)| rest.starts_with(token)) {
            out.push_str(value);
            rest = &rest[token.len()..];
        } else {
            out.push(character);
            rest = &rest[character.len_utf8()..];
        }
    }
    out
}

/// Whether a date pattern holds only known tokens, literal text and
/// closed `[...]`.
#[must_use]
pub fn valid_date_pattern(pattern: &str) -> bool {
    let mut depth = 0i32;
    for character in pattern.chars() {
        match character {
            '[' => depth += 1,
            ']' => depth -= 1,
            _ => {}
        }
        if !(0..=1).contains(&depth) {
            return false;
        }
    }
    depth == 0
}

/// A typed value written as text for `field` in `locale`.
#[must_use]
pub fn write_value(field: &Field, value: &Typed, locale: &str) -> String {
    let locale = field.locale.as_deref().unwrap_or(locale);
    let (style, _) = number_style(locale);
    let grouping = field.grouping.unwrap_or(true);
    match value {
        Typed::Text(text) | Typed::Image(text) => text.clone(),
        Typed::Number(number) => {
            let number = match field.decimals {
                Some(decimals) => number.round(decimals as usize),
                None => number.clone(),
            };
            format!(
                "{}{}{}",
                field.prefix.as_deref().unwrap_or(""),
                write_number(&number, style, grouping),
                field.suffix.as_deref().unwrap_or("")
            )
        }
        Typed::Money { amount, currency } => {
            let decimals = field
                .decimals
                .map_or_else(|| minor_unit(currency), |d| d as usize);
            let rounded = amount.round(decimals);
            let negative = rounded.negative;
            let digits = write_number(
                &Decimal {
                    negative: false,
                    ..rounded
                },
                style,
                grouping,
            );
            let symbol = match field.display.unwrap_or_default() {
                CurrencyDisplay::Symbol => currency_symbol(currency, locale),
                CurrencyDisplay::Code => currency.clone(),
            };
            let pattern = field.pattern.clone().unwrap_or_else(|| {
                let code_like = symbol.chars().all(|c| c.is_ascii_uppercase());
                match (style.currency_after, code_like) {
                    (true, _) => "{amount}\u{a0}{symbol}".to_owned(),
                    (false, true) => "{symbol}\u{a0}{amount}".to_owned(),
                    (false, false) => "{symbol}{amount}".to_owned(),
                }
            });
            let text = pattern
                .replace("{amount}", &digits)
                .replace("{symbol}", &symbol)
                .replace("{code}", currency);
            if negative { format!("-{text}") } else { text }
        }
        Typed::Date(date) => write_date(*date, field.format.as_deref().unwrap_or("YYYY-MM-DD")),
        Typed::Boolean(flag) => match &field.labels {
            Some([yes, no]) => if *flag { yes } else { no }.clone(),
            None => flag.to_string(),
        },
        Typed::List(items) => items
            .iter()
            .map(|item| text_of(item).unwrap_or_else(|| item.to_string()))
            .collect::<Vec<_>>()
            .join(field.join.as_deref().unwrap_or(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn money(currency: &str) -> Field {
        Field {
            kind: Some(FieldKind::Money),
            currency: Some(currency.into()),
            ..Field::default()
        }
    }

    fn written(field: &Field, raw: &str, locale: &str) -> String {
        let typed = read_value(field, &Value::String(raw.into()), None).unwrap();
        write_value(field, &typed, locale)
    }

    #[test]
    fn rounds_decimals_half_away_from_zero_without_floating_point() {
        assert_eq!(Decimal::parse("2.675").unwrap().round(2).fraction, "68");
        assert_eq!(Decimal::parse("0.995").unwrap().round(2).integer, "1");
        assert!(!Decimal::parse("-0.004").unwrap().round(2).negative);
        assert_eq!(Decimal::parse("1.5e3").unwrap().integer, "1500");
        assert_eq!(Decimal::parse("25e-3").unwrap().fraction, "025");
        assert!(Decimal::parse("1,980").unwrap_err().contains("thousands"));
        assert!(Decimal::parse("abc").is_err());
    }

    #[test]
    fn writes_money_by_currency_and_locale() {
        assert_eq!(written(&money("JPY"), "1980", "ja-JP"), "¥1,980");
        assert_eq!(written(&money("USD"), "12.5", "en-US"), "$12.50");
        assert_eq!(written(&money("EUR"), "1234.5", "de-DE"), "1.234,50\u{a0}€");
        assert_eq!(written(&money("KWD"), "1.2345", "en"), "KWD\u{a0}1.235");
        assert_eq!(written(&money("USD"), "-3", "en"), "-$3.00");
        let yen = Field {
            pattern: Some("{amount}円".into()),
            ..money("JPY")
        };
        assert_eq!(written(&yen, "12800", "ja"), "12,800円");
    }

    #[test]
    fn writes_numbers_dates_booleans_and_lists() {
        let weight = Field {
            kind: Some(FieldKind::Number),
            decimals: Some(1),
            suffix: Some(" kg".into()),
            ..Field::default()
        };
        assert_eq!(written(&weight, "1234.56", "en"), "1,234.6 kg");
        let date = Field {
            kind: Some(FieldKind::Date),
            format: Some("YYYY年M月D日".into()),
            ..Field::default()
        };
        assert_eq!(written(&date, "2026-04-01", "ja"), "2026年4月1日");
        let english = Field {
            kind: Some(FieldKind::Date),
            format: Some("D MMM YYYY".into()),
            ..Field::default()
        };
        assert_eq!(written(&english, "2026-04-01", "en"), "1 Apr 2026");
        assert!(
            read_value(&date, &Value::String("2026-02-30".into()), None).is_err(),
            "not a calendar date"
        );
        let flag = Field {
            kind: Some(FieldKind::Boolean),
            labels: Some(["在庫あり".into(), "在庫なし".into()]),
            ..Field::default()
        };
        assert_eq!(written(&flag, "no", "ja"), "在庫なし");
        let list = Field {
            kind: Some(FieldKind::List),
            ..Field::default()
        };
        assert_eq!(written(&list, "a | b||c", "en"), "a, b, c");
    }
}
