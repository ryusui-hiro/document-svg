//! The scales of value axes and the numbers at their ticks.

use super::{BarGrouping, ChartAxis, ChartData, ChartSeries, number};

pub(super) const GRID_COLOR: &str = "#D9D9D9";
pub(super) const AXIS_COLOR: &str = "#666666";

/// A value axis's range and the distance between its ticks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Scale {
    pub minimum: f64,
    pub maximum: f64,
    pub step: f64,
}

impl Scale {
    pub fn ticks(&self) -> Vec<f64> {
        let count = ((self.maximum - self.minimum) / self.step)
            .round()
            .clamp(0.0, 200.0) as usize;
        (0..=count)
            .map(|index| clean(self.minimum + index as f64 * self.step))
            .collect()
    }
}

/// Round away the noise that repeated addition leaves on a tick value.
fn clean(value: f64) -> f64 {
    let rounded = (value * 1e9).round() / 1e9;
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// Excel's automatic axis: it starts at zero unless the values sit far from
/// it, leaves a twentieth of the range as headroom, and rounds the ends out to
/// a step of 1, 2 or 5 times a power of ten.
pub(super) fn scale_for(
    low: f64,
    high: f64,
    axis: Option<&ChartAxis>,
    length: f64,
    spacing: f64,
) -> Scale {
    scale_with(low, high, axis, length, spacing, 0.05)
}

/// The axis of a chart with depth ends at the first tick that takes in the
/// values, without the headroom of a flat one.
pub(super) fn scale_with_depth(
    low: f64,
    high: f64,
    axis: Option<&ChartAxis>,
    length: f64,
    spacing: f64,
) -> Scale {
    scale_with(low, high, axis, length, spacing, 0.0)
}

/// The axis of shares ends at the whole.
pub(super) fn scale_of_shares(
    low: f64,
    high: f64,
    axis: Option<&ChartAxis>,
    length: f64,
    spacing: f64,
) -> Scale {
    scale_with(low, high, axis, length, spacing, 0.0)
}

fn scale_with(
    low: f64,
    high: f64,
    axis: Option<&ChartAxis>,
    length: f64,
    spacing: f64,
    headroom: f64,
) -> Scale {
    let fixed_minimum = axis.and_then(|axis| axis.minimum);
    let fixed_maximum = axis.and_then(|axis| axis.maximum);
    let (mut low, mut high) = (low.min(high), low.max(high));
    if !low.is_finite() || !high.is_finite() {
        (low, high) = (0.0, 1.0);
    }
    if low >= 0.0 && (high - low) > high / 6.0 {
        low = 0.0;
    }
    if high <= 0.0 && (high - low) > -low / 6.0 {
        high = 0.0;
    }
    if (high - low).abs() < 1e-12 {
        if high == 0.0 {
            high = 1.0;
        } else if high > 0.0 {
            low = 0.0;
        } else {
            high = 0.0;
        }
    }
    let range = high - low;
    if high > 0.0 && fixed_maximum.is_none() {
        high += range * headroom;
    }
    if low < 0.0 && fixed_minimum.is_none() {
        low -= range * headroom;
    }
    let low = fixed_minimum.unwrap_or(low);
    let high = fixed_maximum.unwrap_or(high).max(low + 1e-9);
    let intervals = (length / spacing).clamp(2.0, 10.0);
    // One that would draw thousands of ticks is not what the file meant.
    let step = axis
        .and_then(|axis| axis.step)
        .filter(|step| (high - low) / step <= 200.0)
        .unwrap_or_else(|| nice_step((high - low) / intervals));
    Scale {
        minimum: fixed_minimum.unwrap_or_else(|| clean((low / step).floor() * step)),
        maximum: fixed_maximum.unwrap_or_else(|| clean((high / step).ceil() * step)),
        step,
    }
}

fn nice_step(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0.0 {
        return 1.0;
    }
    let magnitude = 10f64.powf(raw.log10().floor());
    let normal = raw / magnitude;
    let factor = [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .find(|factor| normal <= factor + 1e-9)
        .unwrap_or(10.0);
    clean(factor * magnitude)
}

/// A tick value written the way Excel's General format, or the axis's own
/// percent or thousands format, shows it.
pub(super) fn tick_text(value: f64, step: f64, format: Option<&str>) -> String {
    let format = format.unwrap_or("General");
    if format.contains('%') {
        let decimals = decimals_for(step * 100.0);
        return format!("{:.*}%", decimals, value * 100.0);
    }
    if format.contains("#,##0") {
        let decimals = format.split_once('.').map_or(0, |(_, rest)| {
            rest.chars().take_while(|c| *c == '0').count()
        });
        return group_thousands(&format!("{value:.decimals$}"));
    }
    if let Some(decimals) = format
        .strip_prefix("0.")
        .filter(|rest| !rest.is_empty() && rest.chars().all(|c| c == '0'))
        .map(str::len)
    {
        return format!("{value:.decimals$}");
    }
    // General: as few digits as the value needs, so 0, 0.05, 0.1.
    number(value)
}

fn decimals_for(step: f64) -> usize {
    (0..9)
        .find(|decimals| {
            let scaled = step * 10f64.powi(*decimals as i32);
            (scaled - scaled.round()).abs() < 1e-6
        })
        .unwrap_or(9)
}

fn group_thousands(text: &str) -> String {
    let (sign, rest) = text
        .strip_prefix('-')
        .map_or(("", text), |rest| ("-", rest));
    let (whole, fraction) = rest
        .split_once('.')
        .map_or((rest, None), |(whole, fraction)| (whole, Some(fraction)));
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    match fraction {
        Some(fraction) => format!("{sign}{grouped}.{fraction}"),
        None => format!("{sign}{grouped}"),
    }
}

/// A data value as a label shows it: whole numbers plainly, others to the
/// precision the file stores, up to four places.
pub(super) fn value_text(value: f64) -> String {
    number(value)
}

pub(super) fn find_axis<'a>(chart: &'a ChartData, id: Option<&String>) -> Option<&'a ChartAxis> {
    id.and_then(|id| chart.axes.iter().find(|axis| &axis.id == id))
}

/// Puts each line of a stacked line chart on top of the one before.
pub(super) fn stack_lines(series: &mut [ChartSeries], grouping: BarGrouping) {
    let points = series
        .iter()
        .map(|series| series.values.len())
        .max()
        .unwrap_or(0);
    for point in 0..points {
        let total = series
            .iter()
            .filter_map(|series| series.values.get(point).copied().flatten())
            .map(f64::abs)
            .sum::<f64>();
        let mut below = 0.0;
        for series in series.iter_mut() {
            if let Some(Some(value)) = series.values.get_mut(point) {
                below += *value;
                *value = if grouping == BarGrouping::PercentStacked && total > 0.0 {
                    below / total
                } else {
                    below
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_scales_start_at_zero_and_round_out_with_headroom() {
        let scale = scale_for(0.0, 115.0, None, 150.0, 22.0);
        assert_eq!(
            (scale.minimum, scale.maximum, scale.step),
            (0.0, 140.0, 20.0)
        );
        let scale = scale_for(0.0, 0.31, None, 150.0, 22.0);
        assert_eq!(
            (scale.minimum, scale.maximum, scale.step),
            (0.0, 0.35, 0.05)
        );
        // Values far from zero do not drag the axis down to it.
        let scale = scale_for(96.0, 104.0, None, 150.0, 22.0);
        assert!(scale.minimum > 90.0, "{scale:?}");
        // The file's own distance between ticks goes before any other.
        let axis = ChartAxis {
            step: Some(300.0),
            maximum: Some(900.0),
            ..ChartAxis::default()
        };
        let scale = scale_for(0.0, 841.0, Some(&axis), 50.0, 22.0);
        assert_eq!(scale.ticks(), [0.0, 300.0, 600.0, 900.0]);
        // Negative values get room below as well.
        let scale = scale_for(-5.0, 10.0, None, 150.0, 22.0);
        assert!(scale.minimum < -5.0 && scale.maximum > 10.0, "{scale:?}");
    }

    #[test]
    fn tick_labels_follow_the_axis_format() {
        assert_eq!(tick_text(0.25, 0.05, Some("0%")), "25%");
        assert_eq!(tick_text(0.15, 0.05, None), "0.15");
        assert_eq!(tick_text(0.1, 0.05, None), "0.1");
        assert_eq!(tick_text(1.0, 0.5, Some("0.00")), "1.00");
        assert_eq!(tick_text(12000.0, 2000.0, Some("#,##0")), "12,000");
        assert_eq!(tick_text(40.0, 20.0, None), "40");
    }
}
