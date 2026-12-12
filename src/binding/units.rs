//! Unit conversion between the units instrument readings usually come in.
//!
//! Conversions are exact affine maps to a base unit per dimension, applied
//! in a fixed order, so the same reading always converts to the same
//! number. A unit this table does not know, or one of another dimension,
//! is a mismatch: nothing is guessed.

use serde::{Deserialize, Serialize};

/// What a unit measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dimension {
    Pressure,
    Temperature,
    Length,
    Ratio,
    VolumeFlow,
    Frequency,
    Voltage,
    Current,
}

impl Dimension {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Dimension::Pressure => "pressure",
            Dimension::Temperature => "temperature",
            Dimension::Length => "length",
            Dimension::Ratio => "ratio",
            Dimension::VolumeFlow => "volume_flow",
            Dimension::Frequency => "frequency",
            Dimension::Voltage => "voltage",
            Dimension::Current => "current",
        }
    }
}

/// A unit: base value = value × scale + offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unit {
    pub symbol: &'static str,
    pub dimension: Dimension,
    pub scale: f64,
    pub offset: f64,
}

const fn unit(symbol: &'static str, dimension: Dimension, scale: f64, offset: f64) -> Unit {
    Unit {
        symbol,
        dimension,
        scale,
        offset,
    }
}

/// Every unit known, by its canonical symbol.
pub const UNITS: &[Unit] = &[
    unit("Pa", Dimension::Pressure, 1.0, 0.0),
    unit("kPa", Dimension::Pressure, 1_000.0, 0.0),
    unit("MPa", Dimension::Pressure, 1_000_000.0, 0.0),
    unit("bar", Dimension::Pressure, 100_000.0, 0.0),
    unit("mbar", Dimension::Pressure, 100.0, 0.0),
    unit("psi", Dimension::Pressure, 6_894.757_293_168_361, 0.0),
    unit("kgf/cm2", Dimension::Pressure, 98_066.5, 0.0),
    unit("K", Dimension::Temperature, 1.0, 0.0),
    unit("degC", Dimension::Temperature, 1.0, 273.15),
    unit(
        "degF",
        Dimension::Temperature,
        5.0 / 9.0,
        459.67 * 5.0 / 9.0,
    ),
    unit("m", Dimension::Length, 1.0, 0.0),
    unit("cm", Dimension::Length, 0.01, 0.0),
    unit("mm", Dimension::Length, 0.001, 0.0),
    unit("%", Dimension::Ratio, 0.01, 0.0),
    unit("ratio", Dimension::Ratio, 1.0, 0.0),
    unit("m3/s", Dimension::VolumeFlow, 1.0, 0.0),
    unit("m3/h", Dimension::VolumeFlow, 1.0 / 3_600.0, 0.0),
    unit("L/min", Dimension::VolumeFlow, 0.001 / 60.0, 0.0),
    unit("L/s", Dimension::VolumeFlow, 0.001, 0.0),
    unit("Hz", Dimension::Frequency, 1.0, 0.0),
    unit("rpm", Dimension::Frequency, 1.0 / 60.0, 0.0),
    unit("V", Dimension::Voltage, 1.0, 0.0),
    unit("mV", Dimension::Voltage, 0.001, 0.0),
    unit("A", Dimension::Current, 1.0, 0.0),
    unit("mA", Dimension::Current, 0.001, 0.0),
];

/// Other spellings of the units above.
const ALIASES: &[(&str, &str)] = &[
    ("°C", "degC"),
    ("℃", "degC"),
    ("celsius", "degC"),
    ("°F", "degF"),
    ("℉", "degF"),
    ("fahrenheit", "degF"),
    ("kelvin", "K"),
    ("percent", "%"),
    ("m³/h", "m3/h"),
    ("m^3/h", "m3/h"),
    ("m³/s", "m3/s"),
    ("l/min", "L/min"),
    ("l/s", "L/s"),
    ("kgf/cm²", "kgf/cm2"),
    ("min-1", "rpm"),
];

/// The unit a symbol names, by its canonical symbol or an alias. Letter
/// case matters (`mA` is not `MA`), except in the spelled-out aliases.
#[must_use]
pub fn lookup(symbol: &str) -> Option<Unit> {
    let symbol = symbol.trim();
    let canonical = ALIASES
        .iter()
        .find(|(alias, _)| *alias == symbol || alias.eq_ignore_ascii_case(symbol))
        .map_or(symbol, |(_, canonical)| canonical);
    UNITS.iter().copied().find(|unit| unit.symbol == canonical)
}

/// Why a value could not be converted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mismatch {
    /// The symbol is not in the table.
    Unknown(String),
    /// Both are known but measure different things.
    Dimension { from: Dimension, to: Dimension },
}

impl std::fmt::Display for Mismatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Mismatch::Unknown(symbol) => write!(formatter, "the unit {symbol:?} is not known"),
            Mismatch::Dimension { from, to } => write!(
                formatter,
                "a {} cannot be shown as a {}",
                from.name(),
                to.name()
            ),
        }
    }
}

/// Converts `value` from one unit to another. The result is rounded to
/// twelve significant digits, so float noise does not reach the output.
///
/// # Errors
///
/// When either unit is unknown or they measure different things.
pub fn convert(value: f64, from: &str, to: &str) -> Result<f64, Mismatch> {
    let source = lookup(from).ok_or_else(|| Mismatch::Unknown(from.trim().to_string()))?;
    let target = lookup(to).ok_or_else(|| Mismatch::Unknown(to.trim().to_string()))?;
    if source.dimension != target.dimension {
        return Err(Mismatch::Dimension {
            from: source.dimension,
            to: target.dimension,
        });
    }
    if source.symbol == target.symbol {
        return Ok(value);
    }
    let base = value * source.scale + source.offset;
    Ok(round_significant((base - target.offset) / target.scale, 12))
}

/// `value` rounded to `digits` significant digits.
#[must_use]
pub fn round_significant(value: f64, digits: i32) -> f64 {
    if value == 0.0 || !value.is_finite() {
        return value;
    }
    let magnitude = value.abs().log10().floor() as i32;
    let factor = 10f64.powi(digits - 1 - magnitude);
    let rounded = (value * factor).round() / factor;
    if rounded == 0.0 { 0.0 } else { rounded }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressures_temperatures_and_flows_convert_exactly_enough() {
        assert_eq!(convert(4.12, "bar", "kPa").unwrap(), 412.0);
        assert_eq!(convert(412.0, "kPa", "bar").unwrap(), 4.12);
        assert_eq!(convert(100.0, "°C", "degF").unwrap(), 212.0);
        assert_eq!(convert(32.0, "degF", "degC").unwrap(), 0.0);
        assert_eq!(convert(0.0, "degC", "K").unwrap(), 273.15);
        assert_eq!(convert(60.0, "L/min", "m3/h").unwrap(), 3.6);
        assert_eq!(convert(55.0, "%", "ratio").unwrap(), 0.55);
        assert_eq!(convert(7.0, "kPa", "kPa").unwrap(), 7.0);
    }

    #[test]
    fn unknown_units_and_other_dimensions_are_mismatches() {
        assert_eq!(
            convert(1.0, "m", "kPa"),
            Err(Mismatch::Dimension {
                from: Dimension::Length,
                to: Dimension::Pressure
            })
        );
        assert_eq!(
            convert(1.0, "furlong", "m"),
            Err(Mismatch::Unknown("furlong".into()))
        );
        // Case matters for symbols: MA is not mA.
        assert!(lookup("MA").is_none());
        assert_eq!(lookup("Celsius").unwrap().symbol, "degC");
    }
}
