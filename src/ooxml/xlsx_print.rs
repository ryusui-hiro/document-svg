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
//! メイリオ 9, Meiryo UI 11 and Calibri 11. Other
//! fonts, 游ゴシック among them, keep the row heights of the file.

use crate::ooxml::font_metrics::{FontMetrics, plain_name};

/// A dot of the printer, in points.
pub(super) const PRINTER_DOT: f64 = 72.0 / 600.0;

/// The usual height of a line on the screen, against the font size.
const SCREEN_LINE: f64 = 1.3;

/// How high a line of a font is on the screen and on paper.
#[derive(Clone, Copy)]
enum Line {
    /// The MS fonts: as high as their size, three pixels apart.
    Ms,
    /// `height` times the size, and `gap` pixels apart.
    Of {
        height: f64,
        gap: f64,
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
            },
            "meiryoui" => Self::Of {
                height: 1.165,
                gap: 1.8,
            },
            "calibri" | "carlito" => Self::Of {
                height: 1.2,
                gap: 2.0,
            },
            _ => Self::Unknown,
        }
    }

    /// In pixels, on a screen with `resolution` of them to the inch.
    fn on_screen(self, size: f64, resolution: f64) -> Option<f64> {
        let pixels = (size * resolution / 72.0).round();
        match self {
            Self::Ms => Some(pixels + (3.0 * resolution / 96.0).floor()),
            Self::Of { height, gap } => Some((height * pixels).round() + gap),
            Self::Unknown => None,
        }
    }

    /// In dots of the printer.
    fn on_paper(self, size: f64) -> Option<f64> {
        let dots = (size / PRINTER_DOT).round();
        match self {
            Self::Ms => Some(dots + 10.0),
            Self::Of { height, .. } => Some((height * dots).round() + 10.0),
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

/// The same on paper.
pub(super) fn paper_line(family: &str, size: f64) -> f64 {
    let points = Line::of(family)
        .on_paper(size)
        .map(|dots| dots * PRINTER_DOT);
    points.map_or(SCREEN_LINE, |points| points / size.max(1.0))
}

/// The pixels to the inch of the screen a sheet was made on. Excel rounds row
/// heights to whole pixels, the default one first of all.
fn screen_resolution(default_row: f64, heights: impl Iterator<Item = f64> + Clone) -> f64 {
    let whole = |height: f64, step: f64| ((height / step).round() * step - height).abs() < 0.02;
    let mut steps = vec![(96.0, 0.75), (144.0, 0.5), (120.0, 0.6)];
    if steps.iter().any(|(_, step)| whole(default_row, *step)) {
        steps.retain(|(_, step)| whole(default_row, *step));
    }
    let rows = |step: f64| {
        heights
            .clone()
            .filter(|height| whole(*height, step))
            .count()
    };
    let mut best = steps[0];
    for step in &steps[1..] {
        if rows(step.1) > rows(best.1) {
            best = *step;
        }
    }
    best.0
}

/// How the columns and rows of a sheet are printed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PrintMeasure {
    /// The width of a digit, in points.
    pub digit: f64,
    /// The height of rows on paper against the stored one, where the normal
    /// font is one that was measured.
    pub rows: Option<f64>,
}

/// The measure of a sheet with these row heights beside the default one, in a
/// workbook whose normal font is `family` at `size` points.
pub(super) fn measure(
    family: &str,
    size: f64,
    default_row: f64,
    heights: impl Iterator<Item = f64> + Clone,
) -> PrintMeasure {
    let dots = (size / PRINTER_DOT).round();
    let digit = (FontMetrics::of(first_name(family)).advance('0') * dots).round();
    let line = Line::of(family);
    let resolution = screen_resolution(default_row, heights);
    let screen = line.on_screen(size, resolution);
    let rows = line
        .on_paper(size)
        .zip(screen)
        .map(|(paper, screen)| paper * PRINTER_DOT / (screen * 72.0 / resolution));
    PrintMeasure {
        digit: digit.max(1.0) * PRINTER_DOT,
        rows,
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
        let mincho = measure("ＭＳ 明朝", 9.0, 12.0, [24.0].into_iter());
        assert!((dots(5.0 * mincho.digit) - 190.0).abs() < 0.01);
        assert!((dots(24.0) * mincho.rows.unwrap() - 181.0).abs() < 0.5);
        // ＭＳ Ｐゴシック 11 at 98%: a column of 25.625 is 138.6 points and a
        // row of 24 is 21.24.
        let gothic = measure("ＭＳ Ｐゴシック", 11.0, 13.5, [24.0].into_iter());
        assert!((0.98 * dots(25.625 * gothic.digit) - 1155.0).abs() < 1.0);
        assert!((0.98 * dots(24.0) * gothic.rows.unwrap() - 177.0).abs() < 0.6);
        // メイリオ 9 on a screen with 144 pixels to the inch: a row of 58 is
        // 60.5 points.
        let meiryo = measure("メイリオ", 9.0, 14.5, [29.0, 8.25].into_iter());
        assert!((58.0 * meiryo.rows.unwrap() - 60.5).abs() < 0.1);
        // Calibri 11 on the same: a row of 14.5 is 14.4 points.
        let calibri = measure("Calibri", 11.0, 14.5, [].into_iter());
        assert!((14.5 * calibri.rows.unwrap() - 14.4).abs() < 0.05);
    }

    #[test]
    fn a_font_that_was_not_measured_keeps_its_rows() {
        assert_eq!(measure("Impact", 11.0, 15.0, [].into_iter()).rows, None);
    }

    #[test]
    fn lines_of_wrapped_text_stand_as_far_apart_as_in_excel() {
        assert!((paper_line("ＭＳ Ｐ明朝", 9.0) - 1.133).abs() < 0.001);
        assert!((paper_line("メイリオ", 9.0) - 1.685).abs() < 0.01);
        assert!((screen_line("Calibri", 11.0) * 11.0 - 15.0).abs() < 0.01);
    }
}
