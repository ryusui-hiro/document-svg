//! Cells of a sheet whose text stands at an angle, the lines that cells
//! share, text that runs past the last column, and the formats of whole rows
//! and columns. The numbers are those of
//! PDFs that Excel for Microsoft 365 wrote.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

#[allow(dead_code)]
mod common;

const NAMESPACES: &str = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
const COLUMNS: &str = r#"<sheetFormatPr defaultRowHeight="15"/><cols><col min="1" max="9" width="10" customWidth="1"/></cols>"#;
const PAPER: &str = r#"<pageSetup paperSize="9"/>"#;
/// The width of a column of 10 digits and the height of a row of 50 points
/// in a workbook in Calibri 11, on paper.
const WIDTH: f64 = 56.4;
const HEIGHT: f64 = 48.36;

/// The pages of a sheet whose cells have the styles `cells`, each the border
/// and the rotation, from `s="1"` on.
fn convert(borders: &str, styles: &[(usize, u16)], sheet: &str) -> Vec<String> {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    let formats = styles
        .iter()
        .map(|(border, rotation)| {
            format!(
                r#"<xf borderId="{border}"><alignment horizontal="center" textRotation="{rotation}"/></xf>"#
            )
        })
        .collect::<String>();
    for (name, text) in [
        (
            "xl/workbook.xml",
            format!(r#"<workbook {NAMESPACES}><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships><Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="styles" Target="styles.xml"/></Relationships>"#.to_owned(),
        ),
        (
            "xl/styles.xml",
            format!(
                r#"<styleSheet {NAMESPACES}><fonts><font><sz val="11"/><name val="Calibri"/></font></fonts><fills><fill/><fill><patternFill patternType="solid"><fgColor rgb="FFF2F2F2"/></patternFill></fill><fill><patternFill patternType="solid"><fgColor rgb="FFFFFFFF"/></patternFill></fill></fills><borders><border/>{borders}</borders><cellXfs><xf/>{formats}<xf fillId="1"/><xf fillId="2"/></cellXfs></styleSheet>"#
            ),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(r#"<worksheet {NAMESPACES}>{COLUMNS}{sheet}{PAPER}</worksheet>"#),
        ),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    report
        .pages
        .iter()
        .map(|page| common::absolute(&fs::read_to_string(output.join(&page.svg)).unwrap()))
        .collect()
}

const THIN: &str = r#"<border><left style="thin"/><right style="thin"/><top style="thin"/><bottom style="thin"/></border>"#;

fn cells(styles: &[usize]) -> String {
    let cells = styles
        .iter()
        .zip('A'..)
        .map(|(style, column)| {
            format!(r#"<c r="{column}1" s="{style}" t="inlineStr"><is><t>ab</t></is></c>"#)
        })
        .collect::<String>();
    format!(r#"<sheetData><row r="1" ht="50" customHeight="1">{cells}</row></sheetData>"#)
}

/// The points of a line, from the edges of the cells: Excel prints it half a
/// point to the right of them and below them.
fn outline(svg: &str, id: &str) -> Option<Vec<f64>> {
    let at = svg.find(&format!("id=\"{id}\""))?;
    let rest = &svg[at..];
    let start = rest.find(" d=\"")? + 4;
    let path = rest[start..].split('"').next()?;
    Some(
        path.split_whitespace()
            .filter_map(|part| part.parse::<f64>().ok())
            .map(|at| at - 0.5)
            .collect(),
    )
}

fn close(found: Option<Vec<f64>>, expected: &[f64]) {
    let found = found.expect("the line is drawn");
    assert!(
        found.len() == expected.len()
            && found.iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.3),
        "{found:?} is not {expected:?}"
    );
}

/// Between two cells the line stands as the text of the one at its right, or
/// else of the one at its left.
#[test]
fn a_cell_with_lines_slants_with_its_text() {
    let pages = convert(THIN, &[(1, 45), (1, 0)], &cells(&[1, 1, 2]));
    let svg = &pages[0];
    close(
        outline(svg, "cell-border-1-1-0"),
        &[HEIGHT, 0.0, 0.0, HEIGHT],
    );
    close(
        outline(svg, "cell-border-1-1-2"),
        &[HEIGHT, 0.0, WIDTH + HEIGHT, 0.0],
    );
    close(
        outline(svg, "cell-border-1-1-3"),
        &[0.0, HEIGHT, WIDTH, HEIGHT],
    );
    close(
        outline(svg, "cell-border-1-2-1"),
        &[2.0 * WIDTH + HEIGHT, 0.0, 2.0 * WIDTH, HEIGHT],
    );
    // An upright cell keeps the sides that nothing slanted crosses.
    close(
        outline(svg, "cell-border-1-3-1"),
        &[3.0 * WIDTH, 0.0, 3.0 * WIDTH, HEIGHT],
    );
}

#[test]
fn an_upright_line_that_a_slanted_one_crosses_is_left_out() {
    // At 20 degrees the line goes over two columns.
    let pages = convert(THIN, &[(1, 20), (1, 0)], &cells(&[1, 2, 2, 2]));
    let svg = &pages[0];
    assert!(outline(svg, "cell-border-1-2-1").is_none());
    assert!(outline(svg, "cell-border-1-4-1").is_some());
}

#[test]
fn merged_cells_and_cells_without_lines_stand_upright() {
    let merged = format!(
        r#"{}<mergeCells><mergeCell ref="A1:B1"/></mergeCells>"#,
        cells(&[1, 1])
    );
    let pages = convert(THIN, &[(1, 45)], &merged);
    close(
        outline(&pages[0], "cell-border-1-1-0"),
        &[0.0, 0.0, 0.0, HEIGHT],
    );
    let pages = convert(THIN, &[(0, 45)], &cells(&[1]));
    assert!(!pages[0].contains("cell-slants"));
}

/// Excel draws the wider of two lines on one edge, or else the darker one,
/// whichever cell it belongs to.
#[test]
fn the_darker_of_two_lines_on_an_edge_is_drawn() {
    let line = |side: &str, color: &str, style: &str| {
        format!(r#"<border><{side} style="{style}"><color rgb="FF{color}"/></{side}></border>"#)
    };
    let drawn = |left: (&str, &str), right: (&str, &str)| {
        let borders = line("right", left.0, left.1) + &line("left", right.0, right.1);
        let pages = convert(&borders, &[(1, 0), (2, 0)], &cells(&[1, 2]));
        outline(&pages[0], "cell-border-1-2-0").is_some()
    };
    assert!(!drawn(("0000FF", "thin"), ("FF0000", "thin")));
    assert!(drawn(("FF0000", "thin"), ("0000FF", "thin")));
    assert!(!drawn(("FF0000", "thin"), ("00A000", "thin")));
    assert!(!drawn(("C0C0C0", "thin"), ("FFFF00", "thin")));
    assert!(!drawn(("FFFF00", "medium"), ("000000", "thin")));
}

#[test]
fn steep_text_that_is_too_long_shows_its_start() {
    let text = "a long heading that no row is high enough for";
    let sheet = |style: usize| cells(&[style]).replace("<t>ab</t>", &format!("<t>{text}</t>"));
    let middle = |rotation: u16| {
        let pages = convert("", &[(0, rotation)], &sheet(1));
        let svg = &pages[0];
        let at = svg.find("id=\"cell-text-1-1\"").unwrap();
        let rest = &svg[at..at + svg[at..].find('>').unwrap()];
        let y = rest.split(" y=\"").nth(1).unwrap().split('"').next();
        y.unwrap().parse::<f64>().unwrap()
    };
    // Read upwards it starts at the foot of the cell, so that its middle is
    // above that; read downwards it starts at the top.
    assert!(middle(90) < 0.0, "{}", middle(90));
    assert!(middle(180) > HEIGHT, "{}", middle(180));
}

/// Without a print area, the columns that text runs into are printed too.
#[test]
fn a_title_wider_than_the_table_is_printed_whole() {
    let title = |attributes: &str| {
        let sheet = format!(
            r#"<sheetData><row r="1"><c r="A1"{attributes} t="inlineStr"><is><t>A title that is a good deal wider than column A</t></is></c></row></sheetData>"#
        );
        let pages = convert("", &[], &sheet);
        let svg = &pages[0];
        outline(svg, "cell-clip-1-1").unwrap_or_else(|| {
            let at = svg.find("cell-clip-1-1").unwrap();
            svg[at..]
                .split('"')
                .find(|part| part.starts_with("M "))
                .unwrap()
                .split_whitespace()
                .filter_map(|part| part.parse().ok())
                .collect()
        })
    };
    let clip = title("");
    assert!(clip[2] >= 4.0 * WIDTH - 1.0, "{clip:?}");
}

/// The file leaves out the empty cells of a row or column that has a format
/// as a whole. A cell that it names without a style has none.
#[test]
fn empty_cells_have_the_format_of_their_row_or_column() {
    let sheet = |style: usize| {
        format!(
            r#"<cols><col min="2" max="2" width="10" style="{style}"/></cols><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="C1"><v>2</v></c></row><row r="2"><c r="B2"/></row><row r="3" s="1" customFormat="1"/><row r="4"><c r="C4"><v>3</v></c></row></sheetData>"#
        )
    };
    let filled = |sheet: &str| {
        let pages = convert("", &[], sheet);
        (1..=4)
            .flat_map(|row| (1..=3).map(move |column| (row, column)))
            .filter(|(row, column)| pages[0].contains(&format!("id=\"cell-fill-{row}-{column}\"")))
            .collect::<Vec<_>>()
    };
    assert_eq!(filled(&sheet(1)), [(1, 2), (3, 1), (3, 2), (3, 3), (4, 2)]);
    // White on white paper is not drawn.
    assert_eq!(filled(&sheet(2)), [(3, 1), (3, 2), (3, 3)]);
}

#[test]
fn the_lines_of_cells_are_as_wide_as_excel_prints_them() {
    for (style, width) in [("thin", "0.96"), ("medium", "1.92"), ("thick", "2.88")] {
        let lines = THIN.replace("thin", style);
        let pages = convert(&lines, &[(1, 0)], &cells(&[1]));
        let (_, line) = pages[0].split_once("id=\"cell-border-1-1-0\"").unwrap();
        let line = &line[..line.find('>').unwrap()];
        assert!(
            line.contains(&format!("stroke-width=\"{width}\"")),
            "{line}"
        );
    }
}
