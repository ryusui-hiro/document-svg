//! Trend lines and the sizes of error bars.

use super::look::{Errors, Trend};

/// What an error bar takes below and above `value`.
pub(super) fn error_of(
    errors: &Errors,
    value: f64,
    point: usize,
    all: &[f64],
) -> Option<(f64, f64)> {
    let count = all.len() as f64;
    let mean = all.iter().sum::<f64>() / count.max(1.0);
    let spread = || {
        let squares = all.iter().map(|value| (value - mean).powi(2)).sum::<f64>();
        (squares / (count - 1.0).max(1.0)).sqrt()
    };
    let custom = |values: &[Option<f64>]| match values {
        [one] => one.unwrap_or(0.0),
        values => values.get(point).copied().flatten().unwrap_or(0.0),
    };
    let size = match errors.kind.as_str() {
        "percentage" => value.abs() * errors.value / 100.0,
        "stdErr" => spread() / count.max(1.0).sqrt(),
        "stdDev" => {
            // Bars of the standard deviation stand around the mean.
            let size = spread() * errors.value;
            return Some((value - (mean - size), mean + size - value));
        }
        "cust" => {
            return Some((custom(&errors.minus_values), custom(&errors.plus_values)));
        }
        _ => errors.value,
    };
    size.is_finite().then_some((size, size))
}

/// The points of a trend line through `points`.
pub(super) fn points(trend: &Trend, points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    if trend.kind == "movingAvg" {
        return points
            .windows(trend.period.min(points.len().max(1)))
            .filter(|window| window.len() == trend.period)
            .map(|window| {
                let mean = window.iter().map(|(_, y)| y).sum::<f64>() / window.len() as f64;
                (window[window.len() - 1].0, mean)
            })
            .collect();
    }
    let along = |x: f64| match trend.kind.as_str() {
        "log" | "power" => x.ln(),
        _ => x,
    };
    let bent = matches!(trend.kind.as_str(), "exp" | "power");
    let used = points
        .iter()
        .map(|(x, y)| (along(*x), if bent { y.ln() } else { *y }))
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .collect::<Vec<_>>();
    let order = if trend.kind == "poly" { trend.order } else { 1 };
    let start = trend
        .intercept
        .map(|start| if bent { start.ln() } else { start })
        .filter(|start| start.is_finite());
    let Some(factors) = fitted(&used, order, start) else {
        return Vec::new();
    };
    let (low, high) = points
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), (x, _)| {
            (low.min(*x), high.max(*x))
        });
    let (low, high) = (low - trend.backward, high + trend.forward);
    let steps = if trend.kind == "linear" { 1 } else { 60 };
    (0..=steps)
        .map(|step| low + (high - low) * f64::from(step) / f64::from(steps))
        .map(|x| {
            let at = along(x);
            let y = factors
                .iter()
                .rev()
                .fold(0.0, |sum, factor| sum * at + factor);
            (x, if bent { y.exp() } else { y })
        })
        .filter(|(_, y)| y.is_finite())
        .collect()
}

/// The factors of the polynomial of `order` nearest to the points, the lowest
/// first; `start` fixes the first one.
fn fitted(points: &[(f64, f64)], order: usize, start: Option<f64>) -> Option<Vec<f64>> {
    let lowest = usize::from(start.is_some());
    let size = order + 1 - lowest;
    if points.len() < size {
        return None;
    }
    let first = start.unwrap_or(0.0);
    let mut rows = vec![vec![0.0; size + 1]; size];
    for (x, y) in points {
        let powers = (0..size)
            .map(|index| x.powi(i32::try_from(index + lowest).unwrap_or(1)))
            .collect::<Vec<_>>();
        for (row, power) in rows.iter_mut().zip(&powers) {
            for (cell, other) in row.iter_mut().zip(&powers) {
                *cell += power * other;
            }
            row[size] += power * (y - first);
        }
    }
    for column in 0..size {
        let best = (column..size)
            .max_by(|a, b| rows[*a][column].abs().total_cmp(&rows[*b][column].abs()))?;
        rows.swap(column, best);
        let lead = rows[column][column];
        if lead.abs() < 1e-12 {
            return None;
        }
        let source = rows[column].clone();
        for (index, row) in rows.iter_mut().enumerate() {
            if index != column {
                let factor = row[column] / lead;
                for (cell, value) in row.iter_mut().zip(&source) {
                    *cell -= factor * value;
                }
            }
        }
    }
    let mut factors = (0..size)
        .map(|index| rows[index][size] / rows[index][index])
        .collect::<Vec<_>>();
    if let Some(start) = start {
        factors.insert(0, start);
    }
    Some(factors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_and_a_curve_are_found_again() {
        let line = fitted(&[(1.0, 3.0), (2.0, 5.0), (3.0, 7.0)], 1, None).unwrap();
        assert!((line[0] - 1.0).abs() < 1e-9 && (line[1] - 2.0).abs() < 1e-9);
        let curve = (0..5)
            .map(|x| (f64::from(x), f64::from(x * x) - 2.0))
            .collect::<Vec<_>>();
        let curve = fitted(&curve, 2, None).unwrap();
        assert!((curve[0] + 2.0).abs() < 1e-9 && (curve[2] - 1.0).abs() < 1e-9);
        let through = fitted(&[(1.0, 2.0), (2.0, 4.0)], 1, Some(0.0)).unwrap();
        assert!(through[0] == 0.0 && (through[1] - 2.0).abs() < 1e-9);
        assert!(fitted(&[(1.0, 2.0)], 1, None).is_none());
    }
}
