//! Where Excel puts text on paper: in cells, in headers, in shapes, and how
//! wide the columns are that it stands in. The numbers are those of PDFs
//! that Excel for Microsoft 365 and Excel 2010 wrote.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

#[allow(dead_code)]
mod common;

const NAMESPACES: &str = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
const MINCHO: &str = r#"<font><sz val="9"/><name val="ＭＳ 明朝"/><charset val="128"/></font>"#;
/// The theme of a new workbook in Japanese Excel, as far as it is read here.
const THEME: &str = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:fontScheme name="Office"><a:majorFont><a:latin typeface="Cambria"/><a:ea typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:font script="Jpan" typeface="ＭＳ Ｐゴシック"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#;
/// 600 dots to the inch.
const DOT: f64 = 0.12;

/// A workbook of one sheet.
#[derive(Default)]
struct Book<'a> {
    fonts: &'a str,
    /// The cell formats from `s="1"` on.
    formats: &'a str,
    sheet: &'a str,
    /// The shapes of a drawing on it.
    drawing: &'a str,
}

/// The text of a page with where it stands: id, x, y and the whole element.
struct Text {
    id: String,
    x: f64,
    y: f64,
    element: String,
}

impl Book<'_> {
    fn convert(&self) -> (Vec<Text>, Vec<String>) {
        let temporary = TempDir::new().unwrap();
        let input = temporary.path().join("book.xlsx");
        let mut zip = ZipWriter::new(File::create(&input).unwrap());
        let fonts = if self.fonts.is_empty() {
            MINCHO
        } else {
            self.fonts
        };
        let (formats, sheet) = (self.formats, self.sheet);
        let (drawn, drawing) = if self.drawing.is_empty() {
            ("", String::new())
        } else {
            (
                r#"<drawing r:id="rId1"/>"#,
                format!(
                    r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">{}</xdr:wsDr>"#,
                    self.drawing
                ),
            )
        };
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
                    r#"<styleSheet {NAMESPACES}><fonts>{fonts}</fonts><fills><fill/></fills><borders><border/></borders><cellXfs><xf/>{formats}</cellXfs></styleSheet>"#
                ),
            ),
            (
                "xl/worksheets/sheet1.xml",
                format!(r#"<worksheet {NAMESPACES}>{sheet}{drawn}</worksheet>"#),
            ),
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#.to_owned(),
            ),
            ("xl/drawings/drawing1.xml", drawing),
            ("xl/theme/theme1.xml", THEME.to_owned()),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let output = temporary.path().join("out");
        let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
        let svg = fs::read_to_string(output.join(&report.pages[0].svg)).unwrap();
        (texts(&common::absolute(&svg)), report.warnings)
    }

    fn texts(&self) -> Vec<Text> {
        self.convert().0
    }
}

fn texts(svg: &str) -> Vec<Text> {
    svg.split("<text ")
        .skip(1)
        .map(|element| {
            let attribute = |name: &str| {
                let rest = element.split(&format!("{name}=\"")).nth(1)?;
                Some(rest.split('"').next()?.to_owned())
            };
            let number = |name: &str| attribute(name).and_then(|value| value.parse().ok());
            Text {
                id: attribute("id").unwrap_or_default(),
                x: number(" x").unwrap_or(f64::NAN),
                y: number(" y").unwrap_or(f64::NAN),
                element: element.split("</text>").next().unwrap().to_owned(),
            }
        })
        .collect()
}

fn find<'a>(texts: &'a [Text], id: &str) -> &'a Text {
    texts
        .iter()
        .find(|text| text.id == id)
        .unwrap_or_else(|| panic!("no {id}"))
}

#[track_caller]
fn near(value: f64, expected: f64) {
    assert!(
        (value - expected).abs() < 0.03,
        "{value} where {expected} was expected"
    );
}

const FORMATS: &str = r#"<xf><alignment vertical="top"/></xf><xf><alignment vertical="center" horizontal="center"/></xf><xf><alignment horizontal="right"/></xf><xf><alignment vertical="top" wrapText="1"/></xf><xf><alignment vertical="top" horizontal="center" textRotation="255"/></xf>"#;

fn cell(reference: &str, style: usize, text: &str) -> String {
    format!(r#"<c r="{reference}" s="{style}" t="inlineStr"><is><t>{text}</t></is></c>"#)
}

/// One row, 24 points high, which 181 dots are on paper.
fn row(width: f64, cells: &[String], setup: &str) -> String {
    format!(
        r#"<sheetFormatPr defaultRowHeight="11.25"/><cols><col min="1" max="9" width="{width}" customWidth="1"/></cols><sheetData><row r="1" ht="24" customHeight="1">{}</row></sheetData><pageMargins left="0.5" right="0.5" top="1" bottom="1" header="0.5" footer="0.5"/>{setup}"#,
        cells.concat()
    )
}

const PAPER: &str = r#"<pageSetup paperSize="9"/>"#;

#[test]
fn cell_text_keeps_the_gaps_that_excel_prints() {
    let cells = [
        cell("A1", 1, "上"),
        cell("B1", 2, "中"),
        cell("C1", 3, "下"),
    ];
    let texts = Book {
        formats: FORMATS,
        sheet: &row(10.0, &cells, PAPER),
        ..Book::default()
    }
    .texts();
    let (height, width) = (181.0 * DOT, 380.0 * DOT);
    let (above, below) = (9.0 * 220.0 / 256.0, 9.0 * 36.0 / 256.0);
    let top = find(&texts, "cell-text-1-1");
    near(top.x, 2.35);
    near(top.y, 1.0 + above);
    let middle = find(&texts, "cell-text-1-2");
    near(middle.x, width * 1.5 + 1.0);
    near(middle.y, (height - above - below) / 2.0 + 0.35 + above);
    let bottom = find(&texts, "cell-text-1-3");
    near(bottom.x, width * 3.0 - 1.0);
    near(bottom.y, height - 0.2 - below);
}

#[test]
fn a_wrapped_line_has_the_characters_that_fit_in_whole_dots() {
    // 9 points are 75 dots, and ＭＳ 明朝 makes a character of 75 dots 76
    // wide: ten of them are wider than the 90.8 points that they have.
    let cells = [cell("A1", 4, "一二三四五六七八九十一二")];
    let texts = Book {
        formats: FORMATS,
        sheet: &row(20.6, &cells, PAPER),
        ..Book::default()
    }
    .texts();
    let first = find(&texts, "cell-text-1-1");
    let second = find(&texts, "cell-text-1-1-2");
    assert!(first.element.contains("一二三四五六七八九"));
    assert!(second.element.contains("十一二"));
    near(second.y - first.y, 85.0 * DOT);
}

#[test]
fn stacked_letters_are_a_line_apart() {
    let texts = Book {
        formats: FORMATS,
        sheet: &row(10.0, &[cell("A1", 5, "縦書")], PAPER),
        ..Book::default()
    }
    .texts();
    let first = find(&texts, "cell-text-1-1");
    let second = find(&texts, "cell-text-1-1-2");
    near(first.y, 1.0 + 9.0 * 220.0 / 256.0);
    near(second.y - first.y, 85.0 * DOT);
}

#[test]
fn columns_have_the_width_that_was_cut_when_the_file_was_written() {
    // 29 pixels of 9 to a digit are 3.2222 digits, and the file says 3.21875.
    let texts = Book {
        fonts: r#"<font><sz val="11"/><name val="Meiryo UI"/><charset val="128"/></font>"#,
        formats: FORMATS,
        sheet: &row(3.218_75, &[cell("I1", 1, "x")], PAPER),
        ..Book::default()
    }
    .texts();
    near(find(&texts, "cell-text-1-9").x, 8.0 * 184.0 * DOT + 2.35);
}

#[test]
fn a_header_is_scaled_with_its_sheet() {
    let page = |scales: &str| {
        let setup = format!(
            r#"<pageSetup paperSize="9" scale="50"/><headerFooter{scales}><oddHeader>&amp;L&amp;"ＭＳ 明朝"&amp;10題</oddHeader><oddFooter>&amp;C&amp;"ＭＳ 明朝"&amp;10末</oddFooter></headerFooter>"#
        );
        Book {
            formats: FORMATS,
            sheet: &row(10.0, &[cell("A1", 1, "x")], &setup),
            ..Book::default()
        }
        .texts()
    };
    for (scales, size) in [("", 5.0), (r#" scaleWithDoc="0""#, 10.0)] {
        let texts = page(scales);
        let header = find(&texts, "page-header-1-LH-1-1");
        near(header.y, 36.0 + 1.1 + size * 220.0 / 256.0);
        let footer = find(&texts, "page-footer-1-CF-1-1");
        near(footer.y, 841.89 - 36.0 - 1.9 - size * 36.0 / 256.0);
    }
}

#[test]
fn raised_text_in_a_cell_is_small_and_stands_higher() {
    let run = |align: &str, text: &str| {
        format!(r#"<r><rPr><sz val="9"/><rFont val="ＭＳ 明朝"/>{align}</rPr><t>{text}</t></r>"#)
    };
    let rich = format!(
        r#"<c r="A1" s="1" t="inlineStr"><is>{}{}{}</is></c>"#,
        run("", "10m"),
        run(r#"<vertAlign val="superscript"/>"#, "2"),
        run(r#"<vertAlign val="subscript"/>"#, "3")
    );
    let texts = Book {
        formats: FORMATS,
        sheet: &row(10.0, &[rich], PAPER),
        ..Book::default()
    }
    .texts();
    let text = find(&texts, "cell-text-1-1");
    let spans = text.element.split("<tspan").skip(1).collect::<Vec<_>>();
    assert!(spans[0].contains("10m"), "{}", text.element);
    assert!(spans[1].contains(r#"baseline-shift="4.5""#), "{}", spans[1]);
    assert!(
        spans[2].contains(r#"baseline-shift="-1.26""#),
        "{}",
        spans[2]
    );
    assert!(!spans[0].contains("baseline-shift"), "{}", spans[0]);
    // The line makes room above for what is raised.
    near(text.y, 1.0 + 4.5 + 6.0 * 220.0 / 256.0);
}

/// A text box 100 points wide, with its text in a font of the theme.
fn text_box(height: f64, body: &str, fit: &str) -> String {
    let emu = |points: f64| (points * 12_700.0).round();
    let paragraph = |text: &str| {
        format!(
            r#"<a:p><a:r><a:rPr lang="ja-JP" sz="900"><a:latin typeface="ＭＳ 明朝"/><a:ea typeface="ＭＳ 明朝"/></a:rPr><a:t>{text}</a:t></a:r></a:p>"#
        )
    };
    format!(
        r#"<xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="{0}" cy="{1}"/><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="box"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{0}" cy="{1}"/></a:xfrm><a:prstGeom prst="rect"/></xdr:spPr><xdr:txBody><a:bodyPr {body}>{fit}</a:bodyPr>{2}{3}</xdr:txBody></xdr:sp><xdr:clientData/></xdr:absoluteAnchor>"#,
        emu(100.0),
        emu(height),
        paragraph("一"),
        paragraph("二")
    )
}

#[test]
fn the_lines_of_a_shape_are_as_high_as_their_font_and_drawn_only_whole() {
    let draw = |height: f64, body: &str, fit: &str| {
        Book {
            formats: FORMATS,
            sheet: &row(10.0, &[cell("A1", 1, "x")], PAPER),
            drawing: &text_box(height, body, fit),
            ..Book::default()
        }
        .convert()
    };
    let shapes = |texts: Vec<Text>| {
        texts
            .into_iter()
            .filter(|text| text.element.contains("drawing-text"))
            .map(|text| text.y)
            .collect::<Vec<_>>()
    };
    let (texts, warnings) = draw(60.0, r#"vertOverflow="clip""#, "");
    let lines = shapes(texts);
    near(lines[0], 3.6 + 9.0 * (220.0 / 256.0 + 0.15));
    near(lines[1] - lines[0], 9.0 * 332.0 / 256.0);
    assert!(warnings.is_empty(), "{warnings:?}");
    // Two lines are 23.3 points high, and 30 less the insets are 22.8.
    let (texts, warnings) = draw(30.0, r#"vertOverflow="clip""#, "");
    assert_eq!(shapes(texts).len(), 1);
    assert!(warnings[0].contains("too low for its text"), "{warnings:?}");
    for (body, fit) in [("", ""), (r#"vertOverflow="clip""#, "<a:spAutoFit/>")] {
        assert_eq!(shapes(draw(30.0, body, fit).0).len(), 2);
    }
}

#[test]
fn a_shape_that_names_no_font_has_that_of_the_workbooks_language() {
    let fonts = r#"<a:latin typeface="ＭＳ 明朝"/><a:ea typeface="ＭＳ 明朝"/>"#;
    let drawing = text_box(60.0, "", "").replace(fonts, "");
    let first_line = |fonts: &str| {
        let texts = Book {
            fonts,
            formats: FORMATS,
            sheet: &row(10.0, &[cell("A1", 1, "x")], PAPER),
            drawing: &drawing,
        }
        .texts();
        let text = texts
            .iter()
            .find(|text| text.element.contains("drawing-text"));
        text.unwrap().y
    };
    // The line of ＭＳ Ｐゴシック, and that of Calibri.
    near(first_line(MINCHO), 3.6 + 9.0 * (220.0 / 256.0 + 0.15));
    let calibri = r#"<font><sz val="11"/><name val="Calibri"/></font>"#;
    assert!(first_line(calibri) < 12.5);
}

#[test]
fn a_row_without_a_height_has_room_for_the_font_of_its_cells() {
    // Meiryo at 11 points needs 24 pixels, and the default row has 20.
    let sheet = format!(
        r#"<sheetFormatPr defaultRowHeight="15"/><sheetData><row r="1">{}</row><row r="2">{}</row></sheetData>{PAPER}"#,
        cell("A1", 6, "上"),
        cell("A2", 1, "x")
    );
    let second = |meiryo: &str| {
        let fonts = format!(
            r#"<font><sz val="11"/><name val="Calibri"/></font><font><sz val="11"/><name val="{meiryo}"/></font>"#
        );
        let texts = Book {
            fonts: &fonts,
            formats: &format!(r#"{FORMATS}<xf fontId="1"/>"#),
            sheet: &sheet,
            ..Book::default()
        }
        .texts();
        find(&texts, "cell-text-2-1").y
    };
    // 3 points on the screen are 24.2 dots on paper in Calibri.
    near(second("メイリオ") - second("Calibri"), 24.0 * DOT);
}
