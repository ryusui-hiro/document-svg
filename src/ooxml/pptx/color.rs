//! DrawingML colours: preset colour names, the colour transforms (`tint`,
//! `shade`, `lumMod`, `alphaMod` and the like) and where a colour lands on a
//! shape or a run.

use std::cell::RefCell;

use super::text::Run;
use super::{PaintTarget, Shape};
use crate::ir::Paint;

/// The colour of a `<a:prstClr>`. The names are the CSS ones, with `dark`,
/// `light` and `medium` also written `dk`, `lt` and `med`.
pub(in crate::ooxml) fn drawingml_preset_color(name: &str) -> String {
    let css = [("dk", "dark"), ("lt", "light"), ("med", "medium")]
        .into_iter()
        .find_map(|(short, long)| {
            let rest = name.strip_prefix(short)?;
            rest.starts_with(|first: char| first.is_ascii_uppercase())
                .then(|| format!("{long}{rest}"))
        })
        .unwrap_or_else(|| name.to_owned());
    crate::svg::color::parse_paint_color(&css.to_ascii_lowercase())
        .map_or_else(|| "#000000".into(), crate::svg::color::hex_rgb)
}

pub(super) fn paint_target(stack: &[String]) -> PaintTarget {
    let outline = stack.iter().any(|item| item == "ln");
    if stack
        .iter()
        .any(|item| matches!(item.as_str(), "rPr" | "defRPr" | "endParaRPr" | "buClr"))
    {
        if outline {
            PaintTarget::TextOutline
        } else {
            PaintTarget::Text
        }
    } else if outline {
        PaintTarget::ShapeStroke
    } else {
        PaintTarget::ShapeFill
    }
}

pub(super) fn apply_color(
    shape: Option<&mut Shape>,
    run: Option<&mut Run>,
    target: PaintTarget,
    color: String,
) {
    match target {
        PaintTarget::Text => {
            if let Some(run) = run {
                run.fill = Paint::solid(color);
            }
        }
        PaintTarget::TextOutline => {}
        PaintTarget::ShapeStroke => {
            if let Some(shape) = shape {
                shape.stroke.paint = Paint::solid(color);
            }
        }
        PaintTarget::ShapeFill => {
            if let Some(shape) = shape {
                shape.fill = Paint::solid(color);
            }
        }
    }
}

pub(super) fn apply_paint_opacity(
    shape: Option<&mut Shape>,
    run: Option<&mut Run>,
    target: PaintTarget,
    opacity: f64,
) {
    let opacity = opacity.clamp(0.0, 1.0);
    let paint = match target {
        PaintTarget::Text => run.map(|run| &mut run.fill),
        PaintTarget::TextOutline => None,
        PaintTarget::ShapeStroke => shape.map(|shape| &mut shape.stroke.paint),
        PaintTarget::ShapeFill => shape.map(|shape| &mut shape.fill),
    };
    let Some(paint) = paint else {
        return;
    };
    set_paint_opacity(paint, opacity);
}

pub(super) fn set_paint_opacity(paint: &mut Paint, opacity: f64) {
    let opacity = opacity.clamp(0.0, 1.0);
    match paint {
        Paint::Solid {
            opacity: current, ..
        } => *current = opacity,
        Paint::LinearGradient(gradient) => {
            for stop in &mut gradient.stops {
                stop.opacity = opacity;
            }
        }
        Paint::RadialGradient(gradient) => {
            for stop in &mut gradient.stops {
                stop.opacity = opacity;
            }
        }
        Paint::PatternRef {
            opacity: current, ..
        } => *current = opacity,
        Paint::None => {}
    }
}

pub(super) fn apply_drawingml_color_transform(
    shape: Option<&mut Shape>,
    run: Option<&mut Run>,
    target: PaintTarget,
    operation: &str,
    raw_value: f64,
    in_gradient: bool,
) {
    if in_gradient {
        let gradient = super::active_gradient(shape, run, target);
        if let Some(stop) = gradient.and_then(|gradient| gradient.stops.last_mut()) {
            if matches!(operation, "alphaOff" | "alphaMod") {
                stop.opacity = transformed_alpha(stop.opacity, operation, raw_value);
            } else {
                stop.color = transformed_drawingml_color(&stop.color, operation, raw_value);
            }
        }
        return;
    }
    let paint = match target {
        PaintTarget::Text => run.map(|run| &mut run.fill),
        PaintTarget::TextOutline => None,
        PaintTarget::ShapeStroke => shape.map(|shape| &mut shape.stroke.paint),
        PaintTarget::ShapeFill => shape.map(|shape| &mut shape.fill),
    };
    let Some(paint) = paint else {
        return;
    };
    match paint {
        Paint::Solid { color, opacity } => {
            if matches!(operation, "alphaOff" | "alphaMod") {
                *opacity = transformed_alpha(*opacity, operation, raw_value);
            } else {
                *color = transformed_drawingml_color(color, operation, raw_value);
            }
        }
        Paint::LinearGradient(gradient) => {
            for stop in &mut gradient.stops {
                if matches!(operation, "alphaOff" | "alphaMod") {
                    stop.opacity = transformed_alpha(stop.opacity, operation, raw_value);
                } else {
                    stop.color = transformed_drawingml_color(&stop.color, operation, raw_value);
                }
            }
        }
        Paint::RadialGradient(gradient) => {
            for stop in &mut gradient.stops {
                if matches!(operation, "alphaOff" | "alphaMod") {
                    stop.opacity = transformed_alpha(stop.opacity, operation, raw_value);
                } else {
                    stop.color = transformed_drawingml_color(&stop.color, operation, raw_value);
                }
            }
        }
        Paint::PatternRef { opacity, .. } if matches!(operation, "alphaOff" | "alphaMod") => {
            *opacity = transformed_alpha(*opacity, operation, raw_value);
        }
        Paint::PatternRef { .. } | Paint::None => {}
    }
}

pub(super) fn transformed_alpha(opacity: f64, operation: &str, raw_value: f64) -> f64 {
    match operation {
        "alphaOff" => (opacity + raw_value / 100_000.0).clamp(0.0, 1.0),
        "alphaMod" => (opacity * raw_value / 100_000.0).clamp(0.0, 1.0),
        _ => opacity,
    }
}

pub(crate) fn transformed_drawingml_color(color: &str, operation: &str, raw_value: f64) -> String {
    let Some(mut rgb) = exact(color).or_else(|| parse_hex_rgb(color)) else {
        return color.into();
    };
    let factor = raw_value / 100_000.0;
    match operation {
        // A 10% tint is 10% of the colour and 90% white (ECMA-376 20.1.2.3.34),
        // so 100% leaves the colour as it is. Office mixes the light, not the
        // sRGB values: a 20% tint of #32A79D is #E8F1F0 in PowerPoint.
        "tint" => {
            for channel in &mut rgb {
                *channel = to_srgb(1.0 - (1.0 - to_linear(*channel)) * factor.clamp(0.0, 1.0));
            }
        }
        "shade" => {
            for channel in &mut rgb {
                *channel = to_srgb(to_linear(*channel) * factor.clamp(0.0, 1.0));
            }
        }
        _ => {
            let (mut hue, mut saturation, mut lightness) = rgb_to_hsl(rgb);
            match operation {
                "hueOff" => hue = (hue + raw_value / 60_000.0).rem_euclid(360.0),
                "hueMod" => hue = (hue * factor).rem_euclid(360.0),
                // More than all of the saturation there is takes the channels
                // past their ends, and each is cut there: a 50% tint of
                // #3E96D2 at 300% is #95D0FF in PowerPoint.
                "satOff" => saturation = (saturation + factor).max(0.0),
                "satMod" => saturation = (saturation * factor).max(0.0),
                "lumOff" => lightness = (lightness + factor).clamp(0.0, 1.0),
                "lumMod" => lightness = (lightness * factor).clamp(0.0, 1.0),
                _ => return color.into(),
            }
            rgb = hsl_to_rgb(hue, saturation, lightness);
        }
    }
    let rgb = rgb.map(|channel| channel.clamp(0.0, 1.0));
    let [red, green, blue] = rgb.map(shown);
    let result = format!("#{red:02X}{green:02X}{blue:02X}");
    EXACT.with_borrow_mut(|known| {
        known.retain(|(shown, _)| *shown != result);
        if known.len() >= 16 {
            known.remove(0);
        }
        known.push((result.clone(), rgb));
    });
    result
}

/// The byte of a channel. A half goes to the even one, but half of white is
/// #7F7F7F in Office.
fn shown(channel: f64) -> u8 {
    let scaled = (channel * 255.0 * 1e6).round() / 1e6;
    #[allow(clippy::float_cmp)]
    if scaled == 127.5 {
        127
    } else {
        scaled.round_ties_even() as u8
    }
}

thread_local! {
    /// What the last transforms gave before it was rounded to a colour that
    /// can be written. Office rounds only after the last transform of a
    /// colour, and the next one of it finds its exact value here.
    static EXACT: RefCell<Vec<(String, [f64; 3])>> = const { RefCell::new(Vec::new()) };
}

/// The exact value of a colour that the last transforms gave.
fn exact(color: &str) -> Option<[f64; 3]> {
    EXACT.with_borrow(|known| {
        let found = known.iter().find(|(shown, _)| shown == color);
        found.map(|(_, rgb)| *rgb)
    })
}

/// A colour after the transforms, each with its value.
pub(crate) fn transformed_color(color: &str, transforms: &[(&str, f64)]) -> String {
    start_color();
    transforms
        .iter()
        .fold(color.to_owned(), |color, (operation, value)| {
            transformed_drawingml_color(&color, operation, *value)
        })
}

/// A colour with its light multiplied and added to, as Word does it for its
/// own text and pages: with the saturation in steps of 240, and cut, not
/// rounded, to whole bytes. Shapes go by `transformed_color` in Word too.
pub(crate) fn word_color(color: &str, times: f64, plus: f64) -> String {
    let Some(rgb) = parse_hex_rgb(color) else {
        return color.into();
    };
    let (hue, saturation, lightness) = rgb_to_hsl(rgb);
    let saturation = (saturation * 240.0).round() / 240.0;
    let lightness = (lightness * times + plus).clamp(0.0, 1.0);
    let rgb = hsl_to_rgb(hue, saturation, lightness);
    let [red, green, blue] = rgb.map(|channel| (channel.clamp(0.0, 1.0) * 255.0 + 1e-6) as u8);
    format!("#{red:02X}{green:02X}{blue:02X}")
}

/// Forgets the colours before this one, which starts anew: a colour that is
/// written out is exactly that.
pub(crate) fn start_color() {
    EXACT.with_borrow_mut(Vec::clear);
}

fn to_linear(channel: f64) -> f64 {
    if channel <= 0.040_45 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(channel: f64) -> f64 {
    if channel <= 0.003_130_8 {
        channel * 12.92
    } else {
        1.055 * channel.powf(1.0 / 2.4) - 0.055
    }
}

fn parse_hex_rgb(color: &str) -> Option<[f64; 3]> {
    Some(crate::svg::color::parse_rrggbb(color)?.map(|channel| f64::from(channel) / 255.0))
}

fn rgb_to_hsl(rgb: [f64; 3]) -> (f64, f64, f64) {
    let maximum = rgb.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let minimum = rgb.into_iter().fold(f64::INFINITY, f64::min);
    let lightness = (maximum + minimum) * 0.5;
    let delta = maximum - minimum;
    if delta <= 1e-12 {
        return (0.0, 0.0, lightness);
    }
    let saturation = delta / (1.0 - (2.0 * lightness - 1.0).abs()).max(1e-12);
    let hue = if (maximum - rgb[0]).abs() <= 1e-12 {
        60.0 * ((rgb[1] - rgb[2]) / delta).rem_euclid(6.0)
    } else if (maximum - rgb[1]).abs() <= 1e-12 {
        60.0 * ((rgb[2] - rgb[0]) / delta + 2.0)
    } else {
        60.0 * ((rgb[0] - rgb[1]) / delta + 4.0)
    };
    (hue, saturation.clamp(0.0, 1.0), lightness)
}

fn hsl_to_rgb(hue: f64, saturation: f64, lightness: f64) -> [f64; 3] {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let sector = hue.rem_euclid(360.0) / 60.0;
    let x = chroma * (1.0 - (sector.rem_euclid(2.0) - 1.0).abs());
    let rgb = match sector.floor() as usize {
        0 => [chroma, x, 0.0],
        1 => [x, chroma, 0.0],
        2 => [0.0, chroma, x],
        3 => [0.0, x, chroma],
        4 => [x, 0.0, chroma],
        _ => [chroma, 0.0, x],
    };
    let match_value = lightness - chroma * 0.5;
    rgb.map(|channel| channel + match_value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_rounded_once_after_all_transforms() {
        let shown = |color: &str, transforms: &[(&str, f64)]| transformed_color(color, transforms);
        // The line of a theme of Office 2007 around its second accent.
        let line = [("shade", 95_000.0), ("satMod", 105_000.0)];
        assert_eq!(shown("#C0504D", &line), "#BE4B48");
        assert_eq!(shown("#4F81BD", &line), "#4A7EBB");
        let lighter = |share: f64| [("lumMod", 100_000.0 - share), ("lumOff", share)];
        assert_eq!(shown("#1F497D", &lighter(80_000.0)), "#C6D9F1");
        assert_eq!(shown("#000000", &lighter(25_000.0)), "#404040");
        // Halves.
        assert_eq!(shown("#000000", &lighter(50_000.0)), "#7F7F7F");
        assert_eq!(shown("#44546A", &[("lumMod", 75_000.0)]), "#333F50");
        assert_eq!(shown("#16A7BF", &[("lumMod", 75_000.0)]), "#107D8F");
    }

    #[test]
    fn a_colour_that_is_written_out_starts_anew() {
        let once = transformed_color("#C0504D", &[("shade", 95_000.0)]);
        start_color();
        let rounded = transformed_drawingml_color(&once, "satMod", 105_000.0);
        assert_eq!(rounded, "#BF4B48");
    }

    #[test]
    fn word_cuts_the_colours_of_its_text() {
        assert_eq!(word_color("#1F497D", 0.75, 0.0), "#17365D");
        assert_eq!(word_color("#4F81BD", 0.75, 0.0), "#366092");
        assert_eq!(word_color("#1F497D", 0.6, 0.4), "#548DD4");
    }
}
