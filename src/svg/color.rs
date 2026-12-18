//! SVG and CSS color parsing: one shared reader (`parse_paint_color`) and its conversions.

/// Parsed CSS style declarations relevant for SVG vector shapes and text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ParsedStyle {
    pub stroke: Option<Option<u32>>,
    pub fill: Option<Option<u32>>,
    pub stroke_width: Option<f64>,
    pub font_size: Option<f64>,
}

/// Parses an inline CSS `style` attribute string (e.g. `stroke: #ff0000; stroke-width: 2px`).
pub fn parse_style(s: &str) -> ParsedStyle {
    let mut res = ParsedStyle::default();
    for item in s.split(';') {
        let mut parts = item.splitn(2, ':');
        if let (Some(k), Some(v)) = (parts.next(), parts.next()) {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            match key.as_str() {
                "stroke" => {
                    if let Some(paint) = style_paint(val) {
                        res.stroke = Some(paint);
                    }
                }
                "fill" => {
                    if let Some(paint) = style_paint(val) {
                        res.fill = Some(paint);
                    }
                }
                "stroke-width" => {
                    let stripped = val.trim_end_matches("px").trim_end_matches("pt");
                    if let Ok(w) = stripped.parse::<f64>() {
                        res.stroke_width = Some(w);
                    }
                }
                "font-size" => {
                    let stripped = val.trim_end_matches("px").trim_end_matches("pt");
                    if let Ok(sz) = stripped.parse::<f64>() {
                        res.font_size = Some(sz);
                    }
                }
                _ => {}
            }
        }
    }
    res
}

/// A `stroke` or `fill` declaration: `Some(None)` for `none` and for a colour
/// that cannot be seen (`transparent`, alpha 0), `None` when the value is not
/// a colour and so leaves the paint as it was.
fn style_paint(value: &str) -> Option<Option<u32>> {
    if value.eq_ignore_ascii_case("none") {
        return Some(None);
    }
    parse_paint_color(value).map(|_| parse_color(value))
}

/// The one reader of colour strings: a CSS colour value as an SVG paint, with
/// its alpha.
///
/// Reads CSS Color 3 as `svgtypes` does (`#RGB`, `#RRGGBB`, `rgb()` and
/// `rgba()` with numbers or percentages, `hsl()` and `hsla()`, the colour
/// names in any case, `transparent` as black with alpha 0), and from CSS
/// Color 4 the forms SVG 2 files carry: `#RGBA`, `#RRGGBBAA`, space-separated
/// channels with `/ alpha`, an alpha written as a percentage, and
/// `rebeccapurple`. Surrounding white space is ignored.
///
/// `None` for `none`, `currentColor`, `inherit`, paint servers (`url(#…)`),
/// an empty string and anything else that is not one colour, including a
/// colour followed by other text.
///
/// Every other colour reader in the crate (`parse_color` and `parse_rrggbb`
/// here, the motion, layered-asset and reverse-conversion code, draw.io,
/// OOXML and the visual spec theme) is a conversion of this result, so that a value matches in one
/// if it matches in the others.
pub(crate) fn parse_paint_color(value: &str) -> Option<svgtypes::Color> {
    let value = value.trim();
    if let Ok(color) = value.parse::<svgtypes::Color>() {
        return Some(color);
    }
    if value.eq_ignore_ascii_case("rebeccapurple") {
        return Some(svgtypes::Color::new_rgb(0x66, 0x33, 0x99));
    }
    with_number_alpha(value)?.parse::<svgtypes::Color>().ok()
}

/// `rgb(1 2 3 / 50%)` or `rgba(1, 2, 3, 50%)` rewritten with the alpha as a
/// number, the only form `svgtypes` reads. `None` when the value has no
/// percentage in the alpha position.
fn with_number_alpha(value: &str) -> Option<String> {
    let body = value.strip_suffix(')')?;
    let open = body.find('(')?;
    let arguments = &body[open + 1..];
    let split = match arguments.rfind('/') {
        Some(slash) => slash,
        None if arguments.matches(',').count() == 3 => arguments.rfind(',')?,
        None => return None,
    };
    let percent = arguments[split + 1..].trim().strip_suffix('%')?;
    let alpha = percent.trim_end().parse::<f64>().ok()? / 100.0;
    if !alpha.is_finite() {
        return None;
    }
    Some(format!(
        "{}{} {alpha})",
        &body[..open + 1],
        &arguments[..split + 1]
    ))
}

/// A colour as upper-case `#RRGGBB`, the form the page model, draw.io, OOXML
/// and the visual spec theme keep colours in. The alpha is not written.
pub(crate) fn hex_rgb(color: svgtypes::Color) -> String {
    format!("#{:02X}{:02X}{:02X}", color.red, color.green, color.blue)
}

/// The channels of exactly six hex digits, with or without `#`: the colours
/// the crate writes itself and the `RRGGBB` values of OOXML. No short form,
/// alpha digits, names or functions.
pub(crate) fn parse_rrggbb(value: &str) -> Option<[u8; 3]> {
    let digits = value.strip_prefix('#').unwrap_or(value);
    if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let color = parse_paint_color(&format!("#{digits}"))?;
    Some([color.red, color.green, color.blue])
}

/// Parses a color string into `0x00RRGGBB` integer.
///
/// Reads what [`parse_paint_color`] reads (`#RGB`, `#RRGGBB`, `rgb()` with
/// numbers or percentages, `hsl()`, every CSS colour name). The integer has no
/// alpha, so a fully transparent colour (`transparent`, `#0000`,
/// `rgba(…, 0)`) is `None` like `none`, and any other alpha is dropped.
pub fn parse_color(s: &str) -> Option<u32> {
    let color = parse_paint_color(s)?;
    if color.alpha == 0 {
        return None;
    }
    Some(u32::from(color.red) << 16 | u32::from(color.green) << 8 | u32::from(color.blue))
}

/// Parses a color hex string (`#RRGGBB` or `#RGB`) into `0x00RRGGBB` integer.
///
/// Only these two forms: no alpha digits, names or functions.
pub fn parse_color_hex(s: &str) -> Option<u32> {
    let s = s.trim();
    let digits = s.strip_prefix('#')?;
    if !matches!(digits.len(), 3 | 6) || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    parse_color(s)
}

#[cfg(test)]
mod paint_tests {
    use super::{
        hex_rgb, parse_color, parse_color_hex, parse_paint_color, parse_rrggbb, parse_style,
    };

    fn rgba(value: &str) -> Option<(u8, u8, u8, u8)> {
        parse_paint_color(value).map(|color| (color.red, color.green, color.blue, color.alpha))
    }

    #[test]
    fn paint_colours_read_css_values_and_refuse_paint_keywords() {
        let red = parse_paint_color(" #f00 ").unwrap();
        assert_eq!((red.red, red.green, red.blue, red.alpha), (255, 0, 0, 255));
        let half = parse_paint_color("rgb(50%, 0%, 0%)").unwrap();
        assert_eq!(half.red, 128);
        assert_eq!(parse_paint_color("transparent").unwrap().alpha, 0);
        assert!(parse_paint_color("none").is_none());
        assert!(parse_paint_color("").is_none());
        assert!(parse_paint_color("url(#gradient)").is_none());
    }

    #[test]
    fn hex_colours_have_three_four_six_or_eight_digits() {
        assert_eq!(rgba("#f00"), Some((255, 0, 0, 255)));
        assert_eq!(rgba("#F00"), Some((255, 0, 0, 255)));
        assert_eq!(rgba("#1a2B3c"), Some((0x1a, 0x2b, 0x3c, 255)));
        assert_eq!(rgba("#abc"), Some((0xaa, 0xbb, 0xcc, 255)));
        assert_eq!(rgba("#f008"), Some((255, 0, 0, 0x88)));
        assert_eq!(rgba("#ff000080"), Some((255, 0, 0, 0x80)));
        assert_eq!(rgba("#0000"), Some((0, 0, 0, 0)));
        for bad in [
            "#",
            "#f",
            "#ff",
            "#fffff",
            "#fffffff",
            "#fffffffff",
            "#ggg",
            "#+12345",
            "#ｆｆｆ",
            "ff0000",
            "0xff0000",
        ] {
            assert_eq!(rgba(bad), None, "{bad}");
        }
    }

    #[test]
    fn rgb_functions_take_numbers_percentages_and_an_alpha() {
        assert_eq!(rgba("rgb(255,0,0)"), Some((255, 0, 0, 255)));
        assert_eq!(rgba("rgb( 255 , 0 , 0 )"), Some((255, 0, 0, 255)));
        assert_eq!(rgba("RGB(255,0,0)"), Some((255, 0, 0, 255)));
        assert_eq!(rgba("rgb(255 0 0)"), Some((255, 0, 0, 255)));
        assert_eq!(rgba("rgb(50%,0%,100%)"), Some((128, 0, 255, 255)));
        assert_eq!(rgba("rgb(50% 0% 100%)"), Some((128, 0, 255, 255)));
        // Fractions round to the nearest step and out-of-range values clamp.
        assert_eq!(rgba("rgb(1.6,2.4,3)"), Some((2, 2, 3, 255)));
        assert_eq!(rgba("rgb(300,-5,0)"), Some((255, 0, 0, 255)));
        assert_eq!(rgba("rgba(255,0,0,0.5)"), Some((255, 0, 0, 128)));
        assert_eq!(rgba("rgba(255,0,0,0)"), Some((255, 0, 0, 0)));
        assert_eq!(rgba("rgb(10,20,30,0.5)"), Some((10, 20, 30, 128)));
        assert_eq!(rgba("rgba(1,2,3)"), Some((1, 2, 3, 255)));
        assert_eq!(rgba("rgb(255 0 0 / 0.5)"), Some((255, 0, 0, 128)));
        for bad in [
            "rgb(1,2)",
            "rgb(1,2,3",
            "rgb(1,2,3) junk",
            "rgb(a,2,3)",
            "rgb()",
            "rgb",
        ] {
            assert_eq!(rgba(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_alpha_may_be_a_percentage() {
        assert_eq!(rgba("rgba(255,0,0,50%)"), Some((255, 0, 0, 128)));
        assert_eq!(rgba("rgba(255, 0, 0, 0%)"), Some((255, 0, 0, 0)));
        assert_eq!(rgba("rgb(255 0 0 / 50%)"), Some((255, 0, 0, 128)));
        assert_eq!(rgba("rgb(255 0 0 / 100% )"), Some((255, 0, 0, 255)));
        assert_eq!(rgba("rgb(50%, 0%, 0%, 25%)"), Some((128, 0, 0, 64)));
        assert_eq!(rgba("hsla(120,100%,50%,50%)"), Some((0, 255, 0, 128)));
        // A percentage in a colour channel's place is not an alpha.
        assert_eq!(rgba("rgb(1,2,3%)"), None);
        assert_eq!(rgba("rgba(1,2,3,x%)"), None);
        assert_eq!(rgba("rgba(1,2,3,50%) junk"), None);
        assert_eq!(rgba("(1,2,3,50%)"), None);
    }

    #[test]
    fn hsl_functions_are_read() {
        assert_eq!(rgba("hsl(120,100%,50%)"), Some((0, 255, 0, 255)));
        assert_eq!(rgba("hsl(120deg 100% 50%)"), Some((0, 255, 0, 255)));
        assert_eq!(rgba("hsl(0,0%,50%)"), Some((128, 128, 128, 255)));
        assert_eq!(rgba("hsla(120,100%,50%,0.5)"), Some((0, 255, 0, 128)));
    }

    #[test]
    fn colour_names_are_read_in_any_case() {
        assert_eq!(rgba("red"), Some((255, 0, 0, 255)));
        assert_eq!(rgba("RED"), Some((255, 0, 0, 255)));
        assert_eq!(rgba("\tRed\n"), Some((255, 0, 0, 255)));
        assert_eq!(rgba("green"), Some((0, 128, 0, 255)));
        assert_eq!(rgba("grey"), rgba("gray"));
        assert_eq!(rgba("darkslategray"), Some((47, 79, 79, 255)));
        assert_eq!(rgba("rebeccapurple"), Some((0x66, 0x33, 0x99, 255)));
        assert_eq!(rgba("RebeccaPurple"), Some((0x66, 0x33, 0x99, 255)));
        assert_eq!(rgba("transparent"), Some((0, 0, 0, 0)));
        assert_eq!(rgba("TRANSPARENT"), Some((0, 0, 0, 0)));
        assert_eq!(rgba("notacolor"), None);
        assert_eq!(rgba("windowtext"), None);
    }

    #[test]
    fn values_that_are_not_one_colour_are_refused() {
        for bad in [
            "",
            "  ",
            "none",
            "NONE",
            "currentColor",
            "inherit",
            "url(#g)",
            "url(#g) red",
            "red blue",
            "red;",
            "#f00 icc-color(x)",
        ] {
            assert_eq!(rgba(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_integer_reader_matches_the_shared_reader() {
        assert_eq!(parse_color("#f00"), Some(0xff0000));
        assert_eq!(parse_color(" #1A2b3C "), Some(0x1a2b3c));
        assert_eq!(parse_color("rgb(255, 128, 0)"), Some(0xff8000));
        assert_eq!(parse_color("rgb(255 128 0)"), Some(0xff8000));
        // Percentages are of 255, not channel values.
        assert_eq!(parse_color("rgb(50%, 0%, 100%)"), Some(0x8000ff));
        assert_eq!(parse_color("hsl(120, 100%, 50%)"), Some(0x00ff00));
        // The names the old table had keep their values; the rest are new.
        for (name, value) in [
            ("black", 0x000000),
            ("white", 0xffffff),
            ("red", 0xff0000),
            ("green", 0x008000),
            ("lime", 0x00ff00),
            ("blue", 0x0000ff),
            ("yellow", 0xffff00),
            ("cyan", 0x00ffff),
            ("aqua", 0x00ffff),
            ("magenta", 0xff00ff),
            ("fuchsia", 0xff00ff),
            ("gray", 0x808080),
            ("grey", 0x808080),
            ("silver", 0xc0c0c0),
            ("maroon", 0x800000),
            ("olive", 0x808000),
            ("navy", 0x000080),
            ("purple", 0x800080),
            ("teal", 0x008080),
            ("orange", 0xffa500),
            ("brown", 0xa52a2a),
            ("gold", 0xffd700),
            ("pink", 0xffc0cb),
            ("Navy", 0x000080),
            ("steelblue", 0x4682b4),
            ("rebeccapurple", 0x663399),
        ] {
            assert_eq!(parse_color(name), Some(value), "{name}");
        }
    }

    #[test]
    fn the_integer_reader_drops_alpha_and_refuses_what_cannot_be_seen() {
        assert_eq!(parse_color("#f008"), Some(0xff0000));
        assert_eq!(parse_color("#ff000080"), Some(0xff0000));
        assert_eq!(parse_color("rgba(255, 0, 0, 0.5)"), Some(0xff0000));
        for invisible in [
            "none",
            "None",
            "transparent",
            "Transparent",
            "#0000",
            "#ff000000",
            "rgba(255, 0, 0, 0)",
            "rgb(255 0 0 / 0%)",
        ] {
            assert_eq!(parse_color(invisible), None, "{invisible}");
        }
        for bad in [
            "",
            "url(#g)",
            "currentColor",
            "rgb(1,2)",
            "rgb(1,2,3) junk",
            "#ff",
        ] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_hex_reader_takes_three_or_six_digits_only() {
        assert_eq!(parse_color_hex("#f00"), Some(0xff0000));
        assert_eq!(parse_color_hex(" #1A2b3C "), Some(0x1a2b3c));
        assert_eq!(parse_color_hex("#000"), Some(0));
        for bad in [
            "f00",
            "#f008",
            "#ff000080",
            "#ff",
            "#ggg",
            "#+12345",
            "#ｆｆｆ",
            "red",
            "rgb(1,2,3)",
            "",
        ] {
            assert_eq!(parse_color_hex(bad), None, "{bad}");
        }
    }

    #[test]
    fn styles_read_their_colours_with_the_shared_reader() {
        let style = parse_style("stroke: rgb(50%, 0%, 0%); fill: steelblue");
        assert_eq!(style.stroke, Some(Some(0x800000)));
        assert_eq!(style.fill, Some(Some(0x4682b4)));
        let style = parse_style("stroke: none; fill: NONE");
        assert_eq!(style.stroke, Some(None));
        assert_eq!(style.fill, Some(None));
        // A colour that cannot be seen is no paint, as on the attribute.
        let style = parse_style("stroke: transparent; fill: rgba(0, 0, 0, 0)");
        assert_eq!(style.stroke, Some(None));
        assert_eq!(style.fill, Some(None));
        // A value that is no colour leaves the attribute's own value alone.
        let style = parse_style("stroke: url(#g); fill: nonsense");
        assert_eq!(style.stroke, None);
        assert_eq!(style.fill, None);
    }

    #[test]
    fn six_hex_digits_are_read_with_or_without_the_hash() {
        assert_eq!(parse_rrggbb("#1a2B3c"), Some([0x1a, 0x2b, 0x3c]));
        assert_eq!(parse_rrggbb("1A2B3C"), Some([0x1a, 0x2b, 0x3c]));
        assert_eq!(parse_rrggbb("000000"), Some([0, 0, 0]));
        for bad in [
            "",
            "#",
            "abc",
            "#abc",
            "#1a2b3c80",
            "1a2b3",
            "+12345",
            "#+12345",
            "##1a2b3c",
            " #1a2b3c",
            "1a2b3g",
            "ああ",
            "#ａｂｃｄｅｆ",
            "auto",
            "red",
        ] {
            assert_eq!(parse_rrggbb(bad), None, "{bad}");
        }
    }

    #[test]
    fn colours_are_written_as_upper_case_hex_without_alpha() {
        assert_eq!(hex_rgb(parse_paint_color("#abc").unwrap()), "#AABBCC");
        assert_eq!(hex_rgb(parse_paint_color("steelblue").unwrap()), "#4682B4");
        assert_eq!(
            hex_rgb(parse_paint_color("rgba(1, 2, 3, 0.5)").unwrap()),
            "#010203"
        );
    }
}
