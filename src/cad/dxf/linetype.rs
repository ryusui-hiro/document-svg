//! Dashes, as AutoCAD fits a line type to a line.
//!
//! AutoCAD does not simply start the pattern at one end. It lets a line
//! begin and end with a dash and takes up what is left over in the two end
//! dashes, so that both ends look alike; a line too short for the pattern
//! is drawn without gaps; and the pattern of a circle is stretched so that
//! it closes. The rules here were measured in sheets that AutoCAD 2020 and
//! 2021 plotted.

/// A longer line repeats the fitted pattern instead of listing every dash.
const MAX_LISTED_REPEATS: f64 = 60.0;
/// A pattern shorter than this on the page, in points, cannot be told from
/// a solid line.
const SHORTEST_PATTERN: f64 = 1.0;

/// How a line type is laid along one line, in the units of the line.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Dashes {
    /// Dash, gap, dash and so on. Empty for a solid line.
    pub array: Vec<f64>,
    pub offset: f64,
    /// Where each repeat of the pattern starts, and how much it is
    /// stretched; for the texts and shapes of complex line types.
    pub repeats: Vec<f64>,
    pub stretch: f64,
}

impl Dashes {
    fn solid() -> Self {
        Self {
            array: Vec::new(),
            offset: 0.0,
            repeats: Vec::new(),
            stretch: 1.0,
        }
    }
}

/// Joins neighbouring dashes, and neighbouring gaps, and lets the pattern
/// begin with a dash. `None` where there is nothing to dash.
fn alternating(pattern: &[f64]) -> Option<Vec<f64>> {
    let mut joined: Vec<f64> = Vec::with_capacity(pattern.len());
    for &element in pattern {
        match joined.last_mut() {
            Some(last) if (*last >= 0.0) == (element >= 0.0) => *last += element,
            _ => joined.push(element),
        }
    }
    if joined.first().is_some_and(|first| *first < 0.0) {
        joined.rotate_left(1);
        if joined.len() % 2 == 1 {
            // Two gaps have met at the end.
            let gap = joined.pop()?;
            *joined.last_mut()? += gap;
        }
    } else if joined.len() % 2 == 1 && joined.len() > 1 {
        // Two dashes meet where the pattern repeats.
        let dash = joined.pop()?;
        joined[0] += dash;
    }
    (joined.len() >= 2).then_some(joined)
}

/// Fits a pattern to an open line of this length. Lengths are in points.
pub(super) fn along_line(pattern: &[f64], length: f64) -> Dashes {
    let Some(parts) = alternating(pattern) else {
        return Dashes::solid();
    };
    let period: f64 = parts.iter().map(|part| part.abs()).sum();
    if period < SHORTEST_PATTERN || !period.is_finite() || length <= period {
        return Dashes::solid();
    }
    let dash = parts[0];
    if dash == 0.0 {
        // Dots have no length to share: one stands at each end.
        return around(pattern, length);
    }
    let count = (length / period).floor();
    if count > MAX_LISTED_REPEATS {
        // The share of each end is small; stretch the whole pattern.
        let stretch = length / (count * period);
        return Dashes {
            array: parts.iter().map(|part| part.abs() * stretch).collect(),
            offset: dash * stretch / 2.0,
            repeats: (0..count as usize)
                .map(|index| (index as f64 * period - dash / 2.0) * stretch)
                .collect(),
            stretch,
        };
    }
    // The first and the last dash share what whole repeats leave over.
    let end_dash = (length - count * period + dash) / 2.0;
    let count = count as usize;
    let mut array = Vec::with_capacity(count * parts.len() + 2);
    for index in 0..count {
        array.push(if index == 0 { end_dash } else { dash });
        array.extend(parts[1..].iter().map(|part| part.abs()));
    }
    array.push(end_dash);
    // Nothing follows the last dash, but an odd list would be repeated.
    array.push(period);
    Dashes {
        array,
        offset: 0.0,
        repeats: (0..count)
            .map(|index| end_dash - dash + index as f64 * period)
            .collect(),
        stretch: 1.0,
    }
}

/// Fits a pattern to a closed curve: as many whole repeats as come closest.
pub(super) fn around(pattern: &[f64], length: f64) -> Dashes {
    let Some(parts) = alternating(pattern) else {
        return Dashes::solid();
    };
    let period: f64 = parts.iter().map(|part| part.abs()).sum();
    if period < SHORTEST_PATTERN || !period.is_finite() || length <= period {
        return Dashes::solid();
    }
    let count = (length / period).round().max(1.0);
    let stretch = length / (count * period);
    Dashes {
        array: parts.iter().map(|part| part.abs() * stretch).collect(),
        offset: 0.0,
        repeats: (0..count as usize)
            .map(|index| index as f64 * period * stretch)
            .collect(),
        stretch,
    }
}

/// The patterns of the line types in AutoCAD's `acad.lin`, for a drawing
/// that names one without defining it. In inches, as that file has them.
pub(super) fn standard_pattern(name: &str) -> Option<Vec<f64>> {
    let (base, scale) = if let Some(base) = name.strip_suffix("X2") {
        (base, 2.0)
    } else if let Some(base) = name.strip_suffix('2') {
        (base, 0.5)
    } else {
        (name, 1.0)
    };
    let pattern: &[f64] = match base {
        "BORDER" => &[0.5, -0.25, 0.5, -0.25, 0.0, -0.25],
        "CENTER" => &[1.25, -0.25, 0.25, -0.25],
        "DASHDOT" => &[0.5, -0.25, 0.0, -0.25],
        "DASHED" => &[0.5, -0.25],
        "DIVIDE" => &[0.5, -0.25, 0.0, -0.25, 0.0, -0.25],
        "DOT" => &[0.0, -0.25],
        "HIDDEN" => &[0.25, -0.125],
        "PHANTOM" => &[1.25, -0.25, 0.25, -0.25, 0.25, -0.25],
        // Names other programs use, by what they contain.
        _ if base.contains("PHANTOM") || base.contains("DIVIDE") => {
            &[1.25, -0.25, 0.25, -0.25, 0.25, -0.25]
        }
        _ if base.contains("CENTER") => &[1.25, -0.25, 0.25, -0.25],
        _ if base.contains("DASH") && base.contains("DOT") => &[0.5, -0.25, 0.0, -0.25],
        _ if base.contains("DASH") => &[0.5, -0.25],
        _ if base.contains("HIDDEN") => &[0.25, -0.125],
        _ if base.contains("DOT") => &[0.0, -0.25],
        _ => return None,
    };
    Some(pattern.iter().map(|part| part * scale).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[f64], b: &[f64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
    }

    #[test]
    fn a_line_begins_and_ends_with_the_dash_autocad_plots() {
        // CENTER on lines of 96 and 86 units in a sheet of AutoCAD 2020:
        // the end dashes measure 38.5 and 33.5 units.
        let center = [31.75, -6.35, 6.35, -6.35];
        for (length, end) in [(96.0, 38.475), (86.0, 33.475)] {
            let dashes = along_line(&center, length);
            assert!(
                close(&dashes.array, &[end, 6.35, 6.35, 6.35, end, 50.8]),
                "{dashes:?}"
            );
        }
        // DASHED on a line that whole patterns fill: half a dash at the ends.
        let dashes = along_line(&[200.0, -100.0], 1800.0);
        assert!((dashes.array[0] - 100.0).abs() < 1e-9);
        assert_eq!(dashes.array.len(), 14);
    }

    #[test]
    fn a_line_shorter_than_the_pattern_is_solid() {
        assert!(
            along_line(&[31.75, -6.35, 6.35, -6.35], 40.0)
                .array
                .is_empty()
        );
        assert!(along_line(&[0.01, -0.01], 40.0).array.is_empty());
        assert!(along_line(&[], 40.0).array.is_empty());
    }

    #[test]
    fn a_circle_closes_with_whole_patterns() {
        // Radius 42 and CENTER at 0.22: AutoCAD plots 24 of them, not 23.6.
        let pattern: Vec<f64> = [31.75, -6.35, 6.35, -6.35]
            .iter()
            .map(|p| p * 0.22)
            .collect();
        let length = 84.0 * std::f64::consts::PI;
        let dashes = around(&pattern, length);
        assert_eq!(dashes.repeats.len(), 24);
        assert!((dashes.array.iter().sum::<f64>() * 24.0 - length).abs() < 1e-9);
    }

    #[test]
    fn a_long_line_keeps_a_short_list_and_even_ends() {
        let dashes = along_line(&[2.0, -1.0], 1000.0);
        assert_eq!(dashes.array.len(), 2);
        assert!((dashes.offset - dashes.array[0] / 2.0).abs() < 1e-9);
    }

    #[test]
    fn patterns_alternate_between_dash_and_gap() {
        assert_eq!(alternating(&[-1.0, 2.0]), Some(vec![2.0, -1.0]));
        assert_eq!(alternating(&[1.0, -2.0, 3.0]), Some(vec![4.0, -2.0]));
        assert_eq!(alternating(&[5.0]), None);
        assert_eq!(alternating(&[0.0, -1.0]), Some(vec![0.0, -1.0]));
    }
}
