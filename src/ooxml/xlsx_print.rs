//! How large Excel makes columns and rows on paper.
//!
//! The sizes in a workbook are those of the screen: a column is counted in
//! digits of the normal font, a row in points that were rounded to pixels.
//! For the printer Excel measures the normal font again, at 600 dots to the
//! inch, and gives a column its digits and a row its share of a line of that
//! font. Rows mostly come out lower and columns a little wider or narrower,
//! while the letters keep their size.
//!
//! The rules were read off the cell borders in PDFs that Excel 2010, 2019
//! and Microsoft 365 wrote from workbooks in ＭＳ 明朝 9, ＭＳ Ｐゴシック 11,
//! メイリオ 9, Meiryo UI 11, Calibri 11 and Arial 10. Other
//! fonts, 游ゴシック among them, keep the row heights of the file.

use crate::ooxml::font_metrics::{FontMetrics, plain_name};

/// A dot of the printer, in points.
pub(crate) const PRINTER_DOT: f64 = 72.0 / 600.0;

/// The usual height of a line on the screen, against the font size.
const SCREEN_LINE: f64 = 1.3;

/// The size in dots that Excel prints text in, where the sheet has a print
/// scale: the scaled size in whole twentieths of a point first.
pub(crate) fn printed_size(size: f64, scale: f64) -> f64 {
    ((size * scale * 20.0 + 1e-6).round() / 20.0 / PRINTER_DOT + 1e-6).round()
}

/// Whether a font is ＭＳ 明朝 or ＭＳ ゴシック, all of whose characters are a
/// whole or half as wide as high.
pub(crate) fn is_fixed_ms_font(family: &str) -> bool {
    matches!(
        plain_name(first_name(family)).as_str(),
        "msゴシック" | "ms明朝" | "msgothic" | "msmincho"
    )
}

/// How high a line of a font is on the screen and on paper.
#[derive(Clone, Copy, PartialEq)]
enum Line {
    /// The MS fonts: as high as their size, three pixels apart.
    Ms,
    /// `height` times the size, and `gap` pixels apart; on paper, `dots`.
    Of {
        height: f64,
        gap: f64,
        dots: f64,
    },
    Unknown,
}

impl Line {
    fn of(family: &str) -> Self {
        let name = plain_name(first_name(family));
        let is_ms = ["msg", "msm", "msp", "msu", "msゴ", "ms明", "mspゴ", "hg"]
            .iter()
            .any(|start| name.starts_with(start));
        match name.as_str() {
            _ if is_ms => Self::Ms,
            "meiryo" | "メイリオ" => Self::Of {
                height: 1.546,
                gap: 1.0,
                dots: 10.0,
            },
            "meiryoui" => Self::Of {
                height: 1.165,
                gap: 1.8,
                dots: 10.0,
            },
            "calibri" | "carlito" => Self::Of {
                height: 1.2,
                gap: 2.0,
                dots: 11.0,
            },
            "arial" => Self::Of {
                height: 1.149,
                gap: 2.0,
                dots: 8.0,
            },
            _ => Self::Unknown,
        }
    }

    /// In pixels, on a screen with `resolution` of them to the inch.
    fn on_screen(self, size: f64, resolution: f64) -> Option<f64> {
        let pixels = (size * resolution / 72.0).round();
        match self {
            Self::Ms => Some(pixels + (3.0 * resolution / 96.0).floor()),
            Self::Of { height, gap, .. } => {
                let gap = if gap.fract() == 0.0 {
                    (gap * resolution / 96.0).floor()
                } else {
                    gap * resolution / 96.0
                };
                Some((height * pixels).round() + gap)
            }
            Self::Unknown => None,
        }
    }

    /// In dots of the printer.
    fn on_paper(self, size: f64) -> Option<f64> {
        let dots = (size / PRINTER_DOT).round();
        match self {
            Self::Ms => Some(dots + 10.0),
            Self::Of {
                height, dots: gap, ..
            } => Some((height * dots).round() + gap),
            Self::Unknown => None,
        }
    }
}

fn first_name(family: &str) -> &str {
    let name = family.split(',').next().unwrap_or_default();
    name.trim().trim_matches(['\'', '"'])
}

/// From one line of wrapped text to the next on the screen, against the
/// font size.
pub(super) fn screen_line(family: &str, size: f64) -> f64 {
    let points = Line::of(family).on_screen(size, 96.0).map(|px| px * 0.75);
    points.map_or(SCREEN_LINE, |points| points / size.max(1.0))
}

/// Whether the height of a line of this font in Excel was measured.
pub(super) fn is_line_known(family: &str) -> bool {
    Line::of(family) != Line::Unknown
}

/// The same on paper.
pub(super) fn paper_line(family: &str, size: f64) -> f64 {
    let points = Line::of(family)
        .on_paper(size)
        .map(|dots| dots * PRINTER_DOT);
    points.map_or(SCREEN_LINE, |points| points / size.max(1.0))
}

/// Whether columns of these widths, in digits, are whole pixels where a digit
/// has `digit` of them. Excel cuts the quotient to 1/256. Widths without a
/// fraction say nothing.
fn whole_columns(widths: impl Iterator<Item = f64>, digit: f64) -> bool {
    let (mut whole, mut all) = (0usize, 0usize);
    for width in widths.filter(|width| width.fract() > 0.0).take(1_000) {
        let pixels = (width * digit).round();
        let written = (pixels / digit * 256.0).floor() / 256.0;
        all += 1;
        whole += usize::from((written - width).abs() < 0.001);
    }
    all > 0 && whole * 10 >= all * 9
}

/// The pixels to the inch of the screen a sheet with this normal font was
/// made on: the one whose default row is that of the sheet, or else the one
/// that has whole pixels for its columns, or the first that has them for its
/// row heights, as Excel gives them.
fn screen_resolution(
    family: &str,
    size: f64,
    default_row: f64,
    heights: impl Iterator<Item = f64> + Clone,
    widths: impl Iterator<Item = f64> + Clone,
) -> f64 {
    let line = Line::of(family);
    const RESOLUTIONS: [f64; 3] = [96.0, 144.0, 120.0];
    let shown = |resolution: f64| {
        let height = line.on_screen(size, resolution)? * 72.0 / resolution;
        let off = (height - default_row).abs();
        (off < 0.26).then_some((off, resolution))
    };
    if let Some((_, resolution)) = RESOLUTIONS
        .into_iter()
        .filter_map(shown)
        .min_by(|a, b| a.0.total_cmp(&b.0))
    {
        return resolution;
    }
    let columns = |resolution: &f64| {
        let digit = screen_digit(family, size * resolution / 96.0);
        whole_columns(widths.clone(), digit)
    };
    if let Some(resolution) = RESOLUTIONS.into_iter().find(columns) {
        return resolution;
    }
    let whole = |height: f64, resolution: f64| {
        let pixels = height * resolution / 72.0;
        (pixels.round() - pixels).abs() < 0.03
    };
    RESOLUTIONS
        .into_iter()
        .filter(|resolution| whole(default_row, *resolution))
        .find(|resolution| heights.clone().all(|height| whole(height, *resolution)))
        .or_else(|| {
            let mut fitting = RESOLUTIONS.into_iter();
            fitting.find(|resolution| whole(default_row, *resolution))
        })
        .unwrap_or(96.0)
}

/// The width in pixels, at 96 to the inch, of a digit in a font: 7 for
/// Calibri at 11 points, 8 for the MS and Yu Gothic Japanese Excel starts
/// with.
pub(crate) fn screen_digit(family: &str, size: f64) -> f64 {
    // The first name; the rest are what a viewer without it falls back to.
    let family = family.split(',').next().unwrap_or_default();
    let family = family.trim().trim_matches(['\'', '"']).to_lowercase();
    let named = |names: &[&str]| names.iter().any(|name| family.contains(name));
    let pixels = size * 96.0 / 72.0;
    let width = if named(&["ms pgothic", "ms gothic", "ms ui gothic", "ms mincho"])
        || named(&["ms pmincho", "ｍｓ"])
    {
        // These have a bitmap for every whole size, half as wide as high.
        (pixels.round() * 0.5).round()
    } else if named(&["yu gothic", "yu mincho", "游"]) {
        (pixels * 0.55).round()
    } else if named(&["meiryo", "メイリオ"]) {
        (pixels * 0.6).round()
    } else if named(&["arial", "helvetica"]) {
        (pixels * 0.556).round()
    } else {
        (pixels * 0.507).round()
    };
    width.clamp(1.0, 100.0)
}

/// How the columns and rows of a sheet are printed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PrintMeasure {
    /// The width of a digit, in points.
    pub digit: f64,
    /// The height of rows on paper against the stored one, where the normal
    /// font is one that was measured.
    pub rows: Option<f64>,
    /// The pixels of a digit on the screen that the columns are whole on.
    pixels: Option<f64>,
}

impl PrintMeasure {
    /// The width in points of a column this many digits wide. Excel writes
    /// that number cut to 1/256, and prints with what it was before.
    pub fn column(&self, digits: f64) -> f64 {
        let whole = self.pixels.and_then(|digit| {
            let pixels = (digits * digit).round();
            (((pixels / digit * 256.0).floor() / 256.0 - digits).abs() < 0.001)
                .then_some(pixels / digit)
        });
        whole.unwrap_or(digits) * self.digit
    }
}

/// The measure of a sheet with these row heights beside the default one and
/// these column widths in digits, in a workbook whose normal font is `family` at `size` points.
pub(crate) fn measure(
    family: &str,
    size: f64,
    default_row: f64,
    heights: impl Iterator<Item = f64> + Clone,
    widths: impl Iterator<Item = f64> + Clone,
) -> PrintMeasure {
    let dots = (size / PRINTER_DOT).round();
    let digit = (FontMetrics::of(first_name(family)).advance('0') * dots).round();
    let line = Line::of(family);
    let resolution = screen_resolution(family, size, default_row, heights, widths.clone());
    let pixels = screen_digit(family, size * resolution / 96.0);
    let screen = line.on_screen(size, resolution);
    let rows = line
        .on_paper(size)
        .zip(screen)
        .map(|(paper, screen)| paper * PRINTER_DOT / (screen * 72.0 / resolution));
    PrintMeasure {
        digit: digit.max(1.0) * PRINTER_DOT,
        rows,
        pixels: whole_columns(widths, pixels).then_some(pixels),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dots(points: f64) -> f64 {
        points / PRINTER_DOT
    }

    #[test]
    fn columns_and_rows_have_the_dots_excel_printed_them_with() {
        // ＭＳ 明朝 9: a column of 5 is 22.8 points, two rows of 12 are 21.72.
        let mincho = measure("ＭＳ 明朝", 9.0, 12.0, [24.0].into_iter(), [].into_iter());
        assert!((dots(5.0 * mincho.digit) - 190.0).abs() < 0.01);
        assert!((dots(24.0) * mincho.rows.unwrap() - 181.0).abs() < 0.5);
        // ＭＳ Ｐゴシック 11 at 98%: a column of 25.625 is 138.6 points and a
        // row of 24 is 21.24.
        let gothic = measure(
            "ＭＳ Ｐゴシック",
            11.0,
            13.5,
            [24.0].into_iter(),
            [].into_iter(),
        );
        assert!((0.98 * dots(25.625 * gothic.digit) - 1155.0).abs() < 1.0);
        assert!((0.98 * dots(24.0) * gothic.rows.unwrap() - 177.0).abs() < 0.8);
        // メイリオ 9 on a screen with 144 pixels to the inch: a row of 58 is
        // 60.5 points.
        let meiryo = measure(
            "メイリオ",
            9.0,
            14.5,
            [29.0, 8.25].into_iter(),
            [].into_iter(),
        );
        assert!((58.0 * meiryo.rows.unwrap() - 60.5).abs() < 0.1);
        // Arial 10 where the screen has 120 pixels to the inch: a row of 13.2
        // is 103 dots.
        let arial = measure("Arial", 10.0, 13.2, [].into_iter(), [].into_iter());
        assert!((dots(13.2) * arial.rows.unwrap() - 103.0).abs() < 0.1);
        // Only the widths say that this sheet was made on such a screen; its
        // rows of 31.5 are 264 dots.
        let widths = [3.88671875, 4.109375];
        let calibri = measure(
            "Calibri",
            11.0,
            15.9,
            [31.5].into_iter(),
            widths.into_iter(),
        );
        assert_eq!((dots(31.5) * calibri.rows.unwrap()).floor(), 264.0);
        // Calibri 11: a row of 66 on a screen with 96 is 532 dots, and one of
        // 14.5 on the same as above about 14.5 points.
        let calibri = measure("Calibri", 11.0, 15.0, [66.0].into_iter(), [].into_iter());
        assert_eq!((dots(66.0) * calibri.rows.unwrap()).floor(), 532.0);
        let calibri = measure("Calibri", 11.0, 14.5, [].into_iter(), [].into_iter());
        assert!((14.5 * calibri.rows.unwrap() - 14.5).abs() < 0.05);
    }

    #[test]
    fn a_font_that_was_not_measured_keeps_its_rows() {
        assert_eq!(
            measure("Impact", 11.0, 15.0, [].into_iter(), [].into_iter()).rows,
            None
        );
    }

    #[test]
    fn lines_of_wrapped_text_stand_as_far_apart_as_in_excel() {
        assert!((paper_line("ＭＳ Ｐ明朝", 9.0) - 1.133).abs() < 0.001);
        assert!((paper_line("メイリオ", 9.0) - 1.685).abs() < 0.01);
        assert!((screen_line("Calibri", 11.0) * 11.0 - 15.0).abs() < 0.01);
    }
}
