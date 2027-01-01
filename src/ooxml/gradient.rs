//! How Office blends the colours of a gradient.

use crate::ir::GradientStop;

/// How much of the second colour there is at each sixteenth of the way: the
/// bell-shaped curve of the PDF files that Office writes, which is that of the
/// normal distribution two deviations to each side.
const BLEND: [f64; 17] = [
    0.0, 0.0181, 0.0462, 0.0869, 0.1424, 0.2136, 0.2994, 0.3966, 0.5, 0.6034, 0.7006, 0.7864,
    0.8576, 0.9131, 0.9538, 0.9819, 1.0,
];
const GAMMA: f64 = 2.2;

/// Office blends two colours, and two colours that mirror each other, slowly
/// at the ends and by their light, so that the middle is brighter than in
/// SVG. Gradients of more colours run straight from one to the next, as in
/// SVG. The stops must be in order.
pub(super) fn blended_stops(stops: Vec<GradientStop>) -> Vec<GradientStop> {
    let mirrored = |one: &GradientStop, other: &GradientStop| {
        one.color.eq_ignore_ascii_case(&other.color) && (one.opacity - other.opacity).abs() < 1e-9
    };
    let two_colors = match stops.as_slice() {
        [first, last] => !mirrored(first, last),
        [first, middle, last] => {
            mirrored(first, last)
                && ((first.offset + last.offset) / 2.0 - middle.offset).abs() < 0.005
        }
        _ => false,
    };
    if !two_colors {
        return stops;
    }
    let mut blended = vec![stops[0].clone()];
    for pair in stops.windows(2) {
        let (Some(from), Some(to)) = (channels(&pair[0].color), channels(&pair[1].color)) else {
            return stops;
        };
        for (step, share) in BLEND.iter().enumerate().skip(1) {
            let mix = |from: f64, to: f64| from + (to - from) * share;
            let color = [0, 1, 2].map(|index| {
                let light = mix(from[index].powf(GAMMA), to[index].powf(GAMMA));
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let value = (light.powf(1.0 / GAMMA) * 255.0).round() as u8;
                value
            });
            #[allow(clippy::cast_precision_loss)]
            let way = step as f64 / (BLEND.len() - 1) as f64;
            blended.push(GradientStop {
                offset: pair[0].offset + (pair[1].offset - pair[0].offset) * way,
                color: format!("#{:02X}{:02X}{:02X}", color[0], color[1], color[2]),
                opacity: mix(pair[0].opacity, pair[1].opacity),
            });
        }
    }
    blended
}

fn channels(color: &str) -> Option<[f64; 3]> {
    let digits = color.strip_prefix('#').filter(|digits| digits.len() == 6)?;
    let value = u32::from_str_radix(digits, 16).ok()?;
    Some([value >> 16, value >> 8, value].map(|part| f64::from(part & 0xff) / 255.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(offset: f64, color: &str) -> GradientStop {
        GradientStop {
            offset,
            color: color.into(),
            opacity: 1.0,
        }
    }

    #[test]
    fn two_colors_blend_as_in_the_files_that_office_writes() {
        let stops = blended_stops(vec![stop(0.0, "#000000"), stop(1.0, "#FFFFFF")]);
        let gray = |at: usize| u8::from_str_radix(&stops[at].color[1..3], 16).unwrap();
        // The table in a PDF of PowerPoint 365 for black to white.
        for (at, expected) in [(2, 63), (4, 106), (6, 148), (8, 187), (12, 238), (16, 255)] {
            assert!(gray(at).abs_diff(expected) <= 1, "{at}: {}", gray(at));
        }
        assert_eq!(stops.len(), 17);
    }

    #[test]
    fn mirrored_colors_blend_on_both_sides_and_more_colors_do_not() {
        let mirrored = vec![
            stop(0.0, "#000000"),
            stop(0.5, "#12BFD8"),
            stop(1.0, "#000000"),
        ];
        assert_eq!(blended_stops(mirrored).len(), 33);
        let three = vec![
            stop(0.0, "#12BFD8"),
            stop(0.5, "#FFFFFF"),
            stop(1.0, "#000000"),
        ];
        assert_eq!(blended_stops(three.clone()), three);
    }
}
