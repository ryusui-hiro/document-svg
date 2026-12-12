//! Units a recipe converts between, and reading a number with its unit out
//! of a text.
//!
//! Conversion is only ever explicit: a `convert_unit` step names the unit
//! it wants, and a comparison between two different units is `unknown`
//! rather than converted behind the recipe's back. Units of different
//! dimensions (a pressure and a length) never convert.

use serde::{Deserialize, Serialize};

/// One unit: its symbol, the names it is also written as, its dimension,
/// and how a value in it becomes a value in the dimension's base unit
/// (`base = value * factor + offset`).
#[derive(Clone, Copy, Debug)]
pub struct Unit {
    pub symbol: &'static str,
    pub aliases: &'static [&'static str],
    pub dimension: &'static str,
    pub factor: f64,
    pub offset: f64,
}

const fn unit(
    symbol: &'static str,
    aliases: &'static [&'static str],
    dimension: &'static str,
    factor: f64,
) -> Unit {
    Unit {
        symbol,
        aliases,
        dimension,
        factor,
        offset: 0.0,
    }
}

/// Every unit this version knows, grouped by dimension. The first of a
/// dimension is its base unit.
pub const UNITS: &[Unit] = &[
    unit("Pa", &["pa"], "pressure", 1.0),
    unit("kPa", &["kpa"], "pressure", 1e3),
    unit("MPa", &["mpa"], "pressure", 1e6),
    unit("hPa", &["hpa"], "pressure", 1e2),
    unit("bar", &[], "pressure", 1e5),
    unit("mbar", &[], "pressure", 1e2),
    unit("psi", &[], "pressure", 6_894.757_293_168_361),
    unit("atm", &[], "pressure", 101_325.0),
    Unit {
        symbol: "K",
        aliases: &["kelvin"],
        dimension: "temperature",
        factor: 1.0,
        offset: 0.0,
    },
    Unit {
        symbol: "°C",
        aliases: &["degC", "℃", "deg C", "C"],
        dimension: "temperature",
        factor: 1.0,
        offset: 273.15,
    },
    Unit {
        symbol: "°F",
        aliases: &["degF", "℉", "deg F", "F"],
        dimension: "temperature",
        factor: 5.0 / 9.0,
        offset: 273.15 - 32.0 * 5.0 / 9.0,
    },
    unit("m", &[], "length", 1.0),
    unit("mm", &[], "length", 1e-3),
    unit("cm", &[], "length", 1e-2),
    unit("km", &[], "length", 1e3),
    unit("µm", &["um", "μm"], "length", 1e-6),
    unit("in", &["inch", "\""], "length", 0.0254),
    unit("ft", &["'"], "length", 0.3048),
    unit("kg", &[], "mass", 1.0),
    unit("g", &[], "mass", 1e-3),
    unit("mg", &[], "mass", 1e-6),
    unit("t", &[], "mass", 1e3),
    unit("lb", &["lbs"], "mass", 0.453_592_37),
    unit("s", &["sec"], "time", 1.0),
    unit("ms", &[], "time", 1e-3),
    unit("min", &[], "time", 60.0),
    unit("h", &["hr"], "time", 3_600.0),
    unit("V", &[], "voltage", 1.0),
    unit("mV", &[], "voltage", 1e-3),
    unit("kV", &[], "voltage", 1e3),
    unit("A", &[], "current", 1.0),
    unit("mA", &[], "current", 1e-3),
    unit("W", &[], "power", 1.0),
    unit("kW", &[], "power", 1e3),
    unit("MW", &[], "power", 1e6),
    unit("Hz", &[], "frequency", 1.0),
    unit("kHz", &[], "frequency", 1e3),
    unit("rpm", &["r/min", "min-1"], "rotational_speed", 1.0),
    unit("L/min", &["l/min", "lpm"], "flow", 1.0),
    unit("m3/h", &["m³/h"], "flow", 1_000.0 / 60.0),
    unit("%", &[], "ratio", 0.01),
    unit("ratio", &[], "ratio", 1.0),
];

/// The dimensions of [`UNITS`], in the order they first appear.
#[must_use]
pub fn dimensions() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = Vec::new();
    for unit in UNITS {
        if !names.contains(&unit.dimension) {
            names.push(unit.dimension);
        }
    }
    names
}

/// The unit written as `name`: its symbol exactly, or one of its aliases.
/// A symbol is matched case-sensitively first (`mA` is not `MA`), then
/// aliases.
#[must_use]
pub fn find(name: &str) -> Option<&'static Unit> {
    let name = name.trim();
    UNITS
        .iter()
        .find(|unit| unit.symbol == name)
        .or_else(|| UNITS.iter().find(|unit| unit.aliases.contains(&name)))
}

/// A number and its unit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Quantity {
    pub value: f64,
    pub unit: String,
}

impl Quantity {
    /// `450 kPa`.
    #[must_use]
    pub fn display(&self) -> String {
        format!("{} {}", format_number(self.value), self.unit)
    }
}

/// Converts `value` from one unit to another of the same dimension.
///
/// # Errors
///
/// When either unit is unknown or the two measure different things.
pub fn convert(value: f64, from: &str, to: &str) -> Result<f64, String> {
    let source = find(from).ok_or_else(|| format!("unknown unit {from:?}"))?;
    let target = find(to).ok_or_else(|| format!("unknown unit {to:?}"))?;
    if source.dimension != target.dimension {
        return Err(format!(
            "{} is a {} and {} a {}; they do not convert",
            source.symbol, source.dimension, target.symbol, target.dimension
        ));
    }
    let base = value * source.factor + source.offset;
    Ok(round((base - target.offset) / target.factor))
}

/// Rounded to 12 significant digits, so that `0.42 MPa` is `420 kPa`
/// rather than `420.00000000000006 kPa`, the same on every platform.
#[must_use]
pub fn round(value: f64) -> f64 {
    if value == 0.0 || !value.is_finite() {
        return value;
    }
    let magnitude = value.abs().log10().floor() as i32;
    let scale = 10f64.powi(11 - magnitude);
    if !scale.is_finite() || scale == 0.0 {
        return value;
    }
    (value * scale).round() / scale
}

/// A number as a person writes it: no exponent, no trailing zeros, at
/// most six decimals.
#[must_use]
pub fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        return format!("{}", value as i64);
    }
    let text = format!("{value:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// Full-width digits, signs and the ideographic space as their ASCII
/// forms, so that `４５０ ｋＰａ` reads as `450 kPa`.
#[must_use]
pub fn fold_width(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// What a text held: one number and what followed it.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadNumber {
    pub value: f64,
    /// The words after the number, trimmed.
    pub rest: String,
    /// The words before it, trimmed.
    pub before: String,
}

/// Reads exactly one number from `text`: an optional sign, digits with
/// optional thousands commas, an optional decimal part.
///
/// # Errors
///
/// When the text holds no number or more than one: which one was meant
/// is not guessed.
pub fn read_number(text: &str) -> Result<ReadNumber, String> {
    let folded = fold_width(text);
    let chars: Vec<char> = folded.chars().collect();
    let mut found: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let starts_sign = (chars[i] == '-' || chars[i] == '+' || chars[i] == '−')
            && chars.get(i + 1).is_some_and(char::is_ascii_digit)
            && (i == 0 || !chars[i - 1].is_alphanumeric());
        if chars[i].is_ascii_digit() || starts_sign {
            let start = i;
            i += 1;
            while i < chars.len() {
                let c = chars[i];
                let digit_follows = chars.get(i + 1).is_some_and(char::is_ascii_digit);
                if c.is_ascii_digit() || ((c == '.' || c == ',') && digit_follows) {
                    i += 1;
                } else {
                    break;
                }
            }
            // A number glued to letters before it (`PX-200`, `S-1001`) is
            // part of a name, not a measurement.
            let glued = start > 0
                && (chars[start - 1].is_alphabetic()
                    || (matches!(chars[start - 1], '-' | '_' | '/' | '#')
                        && start > 1
                        && chars[start - 2].is_alphanumeric()));
            if !glued {
                found.push((start, i));
            }
        } else {
            i += 1;
        }
    }
    match found.as_slice() {
        [] => Err(format!("no number in {text:?}")),
        [(start, end)] => {
            let digits: String = chars[*start..*end]
                .iter()
                .filter(|c| **c != ',')
                .map(|c| if *c == '−' { '-' } else { *c })
                .collect();
            let value: f64 = digits
                .parse()
                .map_err(|_| format!("{digits:?} is not a number"))?;
            Ok(ReadNumber {
                value,
                rest: chars[*end..].iter().collect::<String>().trim().to_string(),
                before: chars[..*start]
                    .iter()
                    .collect::<String>()
                    .trim()
                    .to_string(),
            })
        }
        _ => Err(format!(
            "{text:?} holds {} numbers; which one is meant is not guessed",
            found.len()
        )),
    }
}

/// The unit a text names at its start (`kPa`, `°C`, `deg C`), and what
/// follows it.
#[must_use]
pub fn leading_unit(text: &str) -> Option<(&'static Unit, String)> {
    let text = text.trim_start();
    let mut best: Option<(&'static Unit, usize)> = None;
    for unit in UNITS {
        for name in std::iter::once(&unit.symbol).chain(unit.aliases.iter()) {
            if let Some(rest) = text.strip_prefix(name) {
                let ends = rest
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_alphanumeric() && c != '/');
                if ends && best.is_none_or(|(_, length)| name.len() > length) {
                    best = Some((unit, name.len()));
                }
            }
        }
    }
    best.map(|(unit, length)| (unit, text[length..].trim().to_string()))
}

/// The unit a heading or label states at its end, in brackets: `Max
/// pressure (MPa)`, `温度［℃］`.
#[must_use]
pub fn bracketed_unit(label: &str) -> Option<&'static Unit> {
    let label = fold_width(label);
    let label = label.trim_end();
    let close = label.chars().last()?;
    let open = match close {
        ')' => '(',
        ']' => '[',
        '）' => '（',
        '］' => '［',
        _ => return None,
    };
    let start = label.rfind(open)?;
    let inside = &label[start + open.len_utf8()..label.len() - close.len_utf8()];
    find(inside)
}

/// The label without a bracketed unit at its end: `Max pressure (MPa)` is
/// `Max pressure`.
#[must_use]
pub fn without_bracketed_unit(label: &str) -> String {
    let folded = fold_width(label);
    let trimmed = folded.trim_end();
    if bracketed_unit(trimmed).is_some() {
        let open = trimmed
            .rfind(['(', '[', '（', '［'])
            .unwrap_or(trimmed.len());
        trimmed[..open].trim_end().to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions_are_explicit_and_stay_within_a_dimension() {
        assert_eq!(convert(0.42, "MPa", "kPa").unwrap(), 420.0);
        assert_eq!(convert(65.3, "psi", "kPa").unwrap(), 450.227_651_244);
        assert_eq!(convert(160.0, "°F", "°C").unwrap(), 71.111_111_111_1);
        assert_eq!(convert(0.0, "°C", "K").unwrap(), 273.15);
        assert!(
            convert(1.0, "kPa", "mm")
                .unwrap_err()
                .contains("do not convert")
        );
        assert!(convert(1.0, "kPa", "furlong").is_err());
    }

    #[test]
    fn exactly_one_number_is_read() {
        let read = read_number("450 kPa").unwrap();
        assert_eq!((read.value, read.rest.as_str()), (450.0, "kPa"));
        assert_eq!(read_number("１，２００ ｍｍ").unwrap().value, 1200.0);
        assert_eq!(read_number("-3.5 °C").unwrap().value, -3.5);
        assert_eq!(
            read_number("PX-200").unwrap_err(),
            "no number in \"PX-200\""
        );
        assert!(
            read_number("450 / 460 kPa")
                .unwrap_err()
                .contains("2 numbers")
        );
        assert_eq!(leading_unit("°C").unwrap().0.symbol, "°C");
        assert_eq!(leading_unit("kPa gauge").unwrap().1, "gauge");
        assert!(leading_unit("kilos").is_none());
        assert_eq!(bracketed_unit("Max pressure (MPa)").unwrap().symbol, "MPa");
        assert_eq!(bracketed_unit("温度［℃］").unwrap().symbol, "°C");
        assert_eq!(without_bracketed_unit("Max pressure (MPa)"), "Max pressure");
        assert_eq!(format_number(420.0), "420");
        assert_eq!(format_number(450.227_651_244), "450.227651");
    }
}
