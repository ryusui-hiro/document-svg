//! What a worksheet's cells show of their values: conditional formats, theme
//! colours, rounding, and numbers wider than their column.
//!
//! Every workbook here is written by the test itself.

use std::fs::{self, File};
use std::io::Write;

#[allow(dead_code)]
mod common;

use document_svg::{ConversionReport, ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

struct Converted {
    report: ConversionReport,
    page: String,
}

impl Converted {
    /// The fill colour of a cell, or `""` without one.
    fn fill(&self, row: usize, column: usize) -> &str {
        self.attribute(&format!("cell-fill-{row}-{column}"), "fill")
    }

    /// The first run of a cell's text.
    fn run(&self, row: usize, column: usize) -> &str {
        let at = self.position(&format!("cell-text-{row}-{column}")).unwrap();
        let start = at + self.page[at..].find("<tspan").unwrap();
        &self.page[start..start + self.page[start..].find("</tspan>").unwrap()]
    }

    fn text(&self, row: usize, column: usize) -> &str {
        self.run(row, column).split_once('>').unwrap().1
    }

    fn position(&self, id: &str) -> Option<usize> {
        self.page.find(&format!("id=\"{id}\""))
    }

    fn attribute(&self, id: &str, name: &str) -> &str {
        let Some(at) = self.position(id) else {
            return "";
        };
        let start = self.page[..at].rfind('<').unwrap();
        let element = &self.page[start..at + self.page[at..].find('>').unwrap()];
        let marker = format!(" {name}=\"");
        element.find(&marker).map_or("", |at| {
            element[at + marker.len()..].split('"').next().unwrap()
        })
    }
}

fn convert(styles: &str, sheet: &str) -> Converted {
    const TYPE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let theme = r#"<a:theme xmlns:a="a"><a:themeElements><a:clrScheme name="Office"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2><a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2></a:clrScheme></a:themeElements></a:theme>"#;
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    let relationships = format!(
        r#"<Relationships><Relationship Id="rId1" Type="{TYPE}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{TYPE}/theme" Target="theme/theme1.xml"/></Relationships>"#
    );
    for (name, content) in [
        (
            "xl/workbook.xml",
            r#"<workbook xmlns:r="r"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
        ),
        ("xl/_rels/workbook.xml.rels", relationships.as_str()),
        ("xl/theme/theme1.xml", theme),
        ("xl/styles.xml", styles),
        ("xl/worksheets/sheet1.xml", sheet),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let page = fs::read_to_string(output.join("page-0001.svg")).unwrap();
    Converted { report, page }
}

/// Styles with these cell formats and differential formats. Fill 2 is the
/// theme's first accent at 60% lighter, font 1 its white text.
fn styles(formats: &[&str], differential: &str) -> String {
    let codes = formats
        .iter()
        .enumerate()
        .map(|(index, code)| {
            let code = code.replace('"', "&quot;");
            format!(
                r#"<numFmt numFmtId="{}" formatCode="{code}"/>"#,
                170 + index
            )
        })
        .collect::<String>();
    let cells = (0..formats.len())
        .map(|index| {
            format!(
                r#"<xf numFmtId="{}" fontId="0" fillId="0" borderId="0"/>"#,
                170 + index
            )
        })
        .collect::<String>();
    format!(
        r#"<styleSheet><numFmts>{codes}</numFmts><fonts><font><sz val="11"/><name val="Calibri"/></font><font><color theme="0"/><sz val="11"/><name val="Calibri"/></font></fonts><fills><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor theme="4" tint="0.6"/><bgColor indexed="64"/></patternFill></fill><fill><patternFill patternType="solid"><fgColor indexed="10"/></patternFill></fill></fills><borders><border/><border><bottom style="thin"><color theme="5"/></bottom></border></borders><cellXfs><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>{cells}<xf numFmtId="0" fontId="1" fillId="2" borderId="1"/><xf numFmtId="0" fontId="0" fillId="3" borderId="0"/></cellXfs><dxfs>{differential}</dxfs></styleSheet>"#
    )
}

const RED: &str = r#"<dxf><font><b/><color rgb="FF9C0006"/></font><fill><patternFill><bgColor rgb="FFFFC7CE"/></patternFill></fill></dxf>"#;
const GREEN: &str = r#"<dxf><fill><patternFill patternType="solid"><fgColor rgb="FF123456"/><bgColor theme="4" tint="0.8"/></patternFill></fill></dxf>"#;

fn text_cell(reference: &str, text: &str) -> String {
    format!(r#"<c r="{reference}" t="inlineStr"><is><t>{text}</t></is></c>"#)
}

fn task_sheet(rules: &str) -> String {
    let rows = [("完了", 80), ("作業中", 40), ("完了", 95), ("未着手", 0)]
        .iter()
        .enumerate()
        .map(|(index, (status, score))| {
            let row = index + 1;
            format!(
                r#"<row r="{row}">{}<c r="B{row}"><v>{score}</v></c></row>"#,
                text_cell(&format!("A{row}"), status)
            )
        })
        .collect::<String>();
    format!(
        "<worksheet><sheetData>{rows}<row r=\"6\"><c r=\"C6\"><v>1</v></c></row></sheetData>{rules}</worksheet>"
    )
}

#[test]
fn a_highlight_rule_fills_with_the_colour_excel_writes_as_background() {
    let page = convert(
        &styles(&[], &format!("{RED}{GREEN}")),
        &task_sheet(
            r#"<conditionalFormatting sqref="B1:B4"><cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThan"><formula>50</formula></cfRule><cfRule type="cellIs" dxfId="1" priority="2" operator="greaterThan"><formula>30</formula></cfRule></conditionalFormatting>"#,
        ),
    );
    assert_eq!(page.fill(1, 2), "#FFC7CE");
    // The rule of higher priority keeps the cell; the next one gets the rest.
    assert_eq!(page.fill(2, 2), "#DAE3F3");
    assert_eq!(page.fill(3, 2), "#FFC7CE");
    assert_eq!(page.fill(4, 2), "");
    assert!(page.run(1, 2).contains("fill=\"#9C0006\""));
    assert!(page.run(1, 2).contains("font-weight=\"700\""));
    assert!(!page.run(4, 2).contains("font-weight=\"700\""));
}

#[test]
fn a_formula_rule_is_worked_out_for_each_cell_of_its_range() {
    // `$A1` keeps its column and moves down with the row.
    let page = convert(
        &styles(&[], RED),
        &task_sheet(
            r#"<conditionalFormatting sqref="A1:C4"><cfRule type="expression" dxfId="0" priority="1"><formula>$A1="完了"</formula></cfRule></conditionalFormatting>"#,
        ),
    );
    for column in 1..=3 {
        // Column C holds nothing in these rows and is coloured all the same.
        assert_eq!(page.fill(1, column), "#FFC7CE", "row 1 column {column}");
        assert_eq!(page.fill(2, column), "", "row 2 column {column}");
        assert_eq!(page.fill(3, column), "#FFC7CE", "row 3 column {column}");
    }
}

#[test]
fn rules_that_stripe_rows_or_compare_text_are_applied() {
    let page = convert(
        &styles(&[], &format!("{RED}{GREEN}")),
        &task_sheet(
            r#"<conditionalFormatting sqref="B1:B4"><cfRule type="expression" dxfId="0" priority="1"><formula>MOD(ROW(),2)=0</formula></cfRule></conditionalFormatting><conditionalFormatting sqref="A1:A4"><cfRule type="cellIs" dxfId="1" priority="2" operator="equal"><formula>"未着手"</formula></cfRule></conditionalFormatting>"#,
        ),
    );
    let stripes = (1..=4).map(|row| page.fill(row, 2)).collect::<Vec<_>>();
    assert_eq!(stripes, ["", "#FFC7CE", "", "#FFC7CE"]);
    let status = (1..=4).map(|row| page.fill(row, 1)).collect::<Vec<_>>();
    assert_eq!(status, ["", "", "", "#DAE3F3"]);
}

#[test]
fn duplicate_top_and_average_rules_are_applied() {
    let filled = |rule: &str, column: usize| {
        let page = convert(
            &styles(&[], RED),
            &task_sheet(&format!(
                r#"<conditionalFormatting sqref="A1:A4 B1:B4">{rule}</conditionalFormatting>"#
            )),
        );
        (1..=4)
            .filter(|row| !page.fill(*row, column).is_empty())
            .collect::<Vec<_>>()
    };
    let duplicates = r#"<cfRule type="duplicateValues" dxfId="0" priority="1"/>"#;
    assert_eq!(filled(duplicates, 1), [1, 3]);
    let top = r#"<cfRule type="top10" dxfId="0" priority="1" rank="1"/>"#;
    assert_eq!(filled(top, 2), [3]);
    let bottom = r#"<cfRule type="top10" dxfId="0" priority="1" rank="2" bottom="1"/>"#;
    assert_eq!(filled(bottom, 2), [2, 4]);
    let below = r#"<cfRule type="aboveAverage" dxfId="0" priority="1" aboveAverage="0"/>"#;
    assert_eq!(filled(below, 2), [2, 4]);
}

#[test]
fn a_rule_that_cannot_be_worked_out_is_named() {
    let page = convert(
        &styles(&[], RED),
        &task_sheet(
            r#"<conditionalFormatting sqref="B1:B4"><cfRule type="expression" dxfId="0" priority="1"><formula>B1&lt;TODAY()</formula></cfRule></conditionalFormatting>"#,
        ),
    );
    assert!(
        page.report.warnings.iter().any(|warning| warning
            .contains("conditional-format formulas could not be worked out for B1:B4")),
        "{:?}",
        page.report.warnings
    );
}

#[test]
fn theme_and_palette_colours_reach_cells() {
    let page = convert(
        &styles(&[], ""),
        r#"<worksheet><sheetData><row r="1"><c r="A1" s="1"><v>1</v></c><c r="B1" s="2"><v>2</v></c></row></sheetData></worksheet>"#,
    );
    assert_eq!(page.fill(1, 1), "#B4C7E7");
    assert!(page.run(1, 1).contains("fill=\"#FFFFFF\""));
    assert_eq!(page.fill(1, 2), "#FF0000");
    assert!(page.page.contains("stroke=\"#ED7D31\""));
}

#[test]
fn halves_round_away_from_zero_on_the_digits_excel_keeps() {
    let cases = [
        ("0", "2.5", "3"),
        ("0", "-2.5", "-3"),
        ("0", "0.5", "1"),
        ("#,##0", "1234.5", "1,235"),
        ("0.00", "1.005", "1.01"),
        ("0.0", "0.25", "0.3"),
        ("0.00", "99.995", "100.00"),
        ("0%", "0.125", "13%"),
        ("0.0%", "0.10249999999999999", "10.3%"),
        ("0", "0.4999999999999999", "1"),
        ("0", "0.49999999999999", "0"),
    ];
    let formats = cases.iter().map(|case| case.0).collect::<Vec<_>>();
    let rows = cases
        .iter()
        .enumerate()
        .map(|(index, (_, value, _))| {
            let row = index + 1;
            format!(r#"<row r="{row}"><c r="A{row}" s="{row}"><v>{value}</v></c></row>"#)
        })
        .collect::<String>();
    let page = convert(
        &styles(&formats, ""),
        &format!("<worksheet><sheetData>{rows}</sheetData></worksheet>"),
    );
    for (index, (format, value, expected)) in cases.iter().enumerate() {
        assert_eq!(page.text(index + 1, 1), *expected, "{value} as {format}");
    }
}

#[test]
fn a_number_wider_than_its_column_is_never_cut() {
    // A column of about five digits.
    let page = convert(
        &styles(&["#,##0", "yyyy/m/d"], ""),
        r#"<worksheet><cols><col min="1" max="1" width="5.7109375"/><col min="2" max="2" width="20"/></cols><sheetData><row r="1"><c r="A1" s="1"><v>1234567</v></c><c r="B1" s="1"><v>1234567</v></c></row><row r="2"><c r="A2" s="2"><v>45000</v></c></row><row r="3"><c r="A3"><v>3.14159265358979</v></c><c r="B3"><v>3.14159265358979</v></c></row><row r="4"><c r="A4"><v>12345678</v></c></row><row r="5"><c r="A5" s="1"><v>1234</v></c></row></sheetData></worksheet>"#,
    );
    let hashes = page.text(1, 1);
    assert!(
        hashes.len() >= 3 && hashes.bytes().all(|byte| byte == b'#'),
        "{hashes}"
    );
    // The value stays readable to a program and to a screen reader.
    assert!(page.page.contains("aria-label=\"1,234,567\""));
    assert_eq!(page.text(1, 2), "1,234,567");
    assert!(page.text(2, 1).starts_with("##"));
    // General drops decimals until the number fits, then counts in powers.
    assert_eq!(page.text(3, 1), "3.142");
    assert_eq!(page.text(3, 2), "3.141592654");
    assert_eq!(page.text(4, 1), "1E+07");
    assert_eq!(page.text(5, 1), "1,234");
    assert!(
        page.report.warnings.iter().any(|warning| warning
            .contains("2 number(s) are wider than their column")
            && warning.contains("A1 (1,234,567), A2 (2023/3/15)")),
        "{:?}",
        page.report.warnings
    );
}

#[test]
fn a_japanese_workbook_has_the_columns_and_rows_of_its_own_font() {
    let width = |font: &str| {
        let styles = styles(&[], "").replace(
            "<name val=\"Calibri\"/>",
            &format!("<name val=\"{font}\"/>"),
        );
        let page = convert(
            &styles,
            r#"<worksheet><sheetFormatPr defaultRowHeight="18.75"/><cols><col min="1" max="1" width="9"/></cols><sheetData><row r="1"><c r="A1" s="2"><v>1</v></c><c r="B1" s="2"><v>1</v></c></row></sheetData></worksheet>"#,
        );
        // "M left top L right top L right bottom L left bottom Z"
        let size = |column: usize| {
            let d = page.attribute(&format!("cell-fill-1-{column}"), "d");
            let path = common::absolute(&format!(" d=\"{d}\""));
            let numbers = path
                .split([' ', '"'])
                .filter_map(|part| part.parse::<f64>().ok())
                .collect::<Vec<_>>();
            (numbers[2] - numbers[0], numbers[5] - numbers[1])
        };
        (size(1).0, size(2).0, size(1).1)
    };
    // Seven and eight pixels to a digit.
    assert_eq!(width("Calibri"), (47.25, 48.0, 18.75));
    for font in ["游ゴシック", "Yu Gothic", "ＭＳ Ｐゴシック"] {
        assert_eq!(width(font), (54.0, 54.0, 18.75), "{font}");
    }
}

/// Formats a file names by number only follow the language of Excel. One of
/// these, 38, is the comma button's.
#[test]
fn a_japanese_workbook_shows_built_in_formats_as_japanese_excel_does() {
    let sheet = r#"<worksheet><cols><col min="1" max="9" width="20"/></cols><sheetData><row r="1"><c r="A1" s="1"><v>43336</v></c><c r="B1" s="2"><v>-1234567</v></c><c r="C1" s="3"><v>1200</v></c></row></sheetData></worksheet>"#;
    let texts = |font: &str| {
        let styles = format!(
            r#"<styleSheet><fonts><font><sz val="11"/>{font}</font></fonts><fills><fill/></fills><borders><border/></borders><cellXfs><xf/><xf numFmtId="14"/><xf numFmtId="38"/><xf numFmtId="6"/></cellXfs></styleSheet>"#
        );
        let page = convert(&styles, sheet);
        assert!(page.run(1, 2).contains("fill=\"#FF0000\""));
        [1, 2, 3].map(|column| page.text(1, column).to_owned())
    };
    assert_eq!(
        texts(r#"<name val="Calibri"/>"#),
        ["8/24/18", "(1,234,567)", "$1,200"]
    );
    for font in [
        r#"<name val="游ゴシック"/>"#,
        r#"<name val="Arial"/><charset val="128"/>"#,
    ] {
        assert_eq!(texts(font), ["2018/8/24", "-1,234,567", "¥1,200"]);
    }
}

/// Excel stores every row height that is not the default, so a row without
/// one is not made taller to fit its text; a file of another program is.
#[test]
fn rows_of_a_sheet_excel_wrote_keep_the_default_height() {
    let height = |mark: &str| {
        let page = convert(
            &styles(&[], "").replace(
                "<sz val=\"11\"/><name val=\"Calibri\"/></font><font>",
                "<sz val=\"9\"/><name val=\"Calibri\"/></font><font>",
            ),
            &format!(
                r#"<worksheet xmlns:x14ac="x14ac"><sheetFormatPr defaultRowHeight="13.5"{mark}/><sheetData><row r="1"><c r="A1" s="1"><v>1</v></c></row></sheetData></worksheet>"#
            ),
        );
        let d = page.attribute("cell-fill-1-1", "d").to_owned();
        let path = common::absolute(&format!(" d=\"{d}\""));
        let numbers = path
            .split([' ', '"'])
            .filter_map(|part| part.parse::<f64>().ok())
            .collect::<Vec<_>>();
        numbers[5] - numbers[1]
    };
    assert_eq!(height(" x14ac:dyDescent=\"0.15\""), 13.5);
    assert!(height("") > 13.5);
}

fn rows(cells: &[String]) -> String {
    cells
        .iter()
        .enumerate()
        .map(|(index, cells)| format!(r#"<row r="{}">{cells}</row>"#, index + 1))
        .collect()
}

#[test]
fn a_rule_without_a_value_at_one_cell_still_colours_the_others() {
    // `A2*2` has no value: A2 is a text.
    let sheet = rows(&[
        r#"<c r="A1"><v>5</v></c>"#.into(),
        text_cell("A2", "n/a"),
        r#"<c r="A3"><v>9</v></c>"#.into(),
        r#"<c r="A4"><v>1</v></c>"#.into(),
    ]);
    let page = convert(
        &styles(&[], RED),
        &format!(
            r#"<worksheet><sheetData>{sheet}</sheetData><conditionalFormatting sqref="A1:A4"><cfRule type="expression" dxfId="0" priority="1"><formula>A1*2&gt;8</formula></cfRule></conditionalFormatting></worksheet>"#
        ),
    );
    let filled = (1..=4)
        .filter(|row| page.fill(*row, 1) == "#FFC7CE")
        .collect::<Vec<_>>();
    assert_eq!(filled, [1, 3], "{:?}", page.report.warnings);
    assert!(
        page.report.warnings.is_empty(),
        "{:?}",
        page.report.warnings
    );
}

#[test]
fn a_rule_reads_a_text_without_what_its_format_adds() {
    let sheet = rows(&[
        r#"<c r="A1" t="inlineStr" s="1"><is><t>山田</t></is></c><c r="B1" t="str" s="1"><f>A1&amp;"!"</f></c>"#.into(),
        r#"<c r="A2" t="inlineStr" s="1"><is><t>佐藤</t></is></c>"#.into(),
    ]);
    let page = convert(
        &styles(&["@\"様\""], RED),
        &format!(
            r#"<worksheet><sheetData>{sheet}</sheetData><conditionalFormatting sqref="A1:A2"><cfRule type="cellIs" operator="equal" dxfId="0" priority="1"><formula>"山田"</formula></cfRule></conditionalFormatting></worksheet>"#
        ),
    );
    assert_eq!(page.fill(1, 1), "#FFC7CE");
    assert_eq!(page.fill(2, 1), "");
    assert_eq!(page.text(1, 1), "山田様");
    assert_eq!(page.text(2, 1), "佐藤様");
}

#[test]
fn signs_follow_the_section_a_test_selects() {
    let cases = [
        ("[<0]▲#,##0;#,##0", "-1234", "▲1,234"),
        ("[<1000]0;#,##0", "-5", "-5"),
        ("[=-5]0;0", "-5", "5"),
        ("[>=0]0;0", "-5", "5"),
        ("[>100]0;0", "-5", "-5"),
        ("[>100]0;(0);0", "-5", "(5)"),
    ];
    let formats = cases.map(|(format, ..)| format);
    let cells = cases
        .iter()
        .enumerate()
        .map(|(index, (_, value, _))| {
            format!(
                r#"<c r="A{}" s="{}"><v>{value}</v></c>"#,
                index + 1,
                index + 1
            )
        })
        .collect::<Vec<_>>();
    let page = convert(
        &styles(&formats, "")
            .replace("[<", "[&lt;")
            .replace("[>", "[&gt;"),
        &format!(
            "<worksheet><sheetData>{}</sheetData></worksheet>",
            rows(&cells)
        ),
    );
    for (index, (format, value, expected)) in cases.iter().enumerate() {
        assert_eq!(page.text(index + 1, 1), *expected, "{value} as {format}");
    }
}

#[test]
fn a_font_without_a_size_or_an_indent_without_room_is_drawn() {
    let sheet = r#"<worksheet><cols><col min="1" max="1" width="2" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" s="1"><v>123456789</v></c></row></sheetData></worksheet>"#;
    for size in ["0", "-3", "11"] {
        let styles = styles(&["#,##0"], "")
            .replacen(r#"<sz val="11"/>"#, &format!(r#"<sz val="{size}"/>"#), 1)
            .replacen(
                r#"<xf numFmtId="170" fontId="0" fillId="0" borderId="0"/>"#,
                r#"<xf numFmtId="170" fontId="0" fillId="0" borderId="0" applyAlignment="1"><alignment horizontal="right" indent="15"/></xf>"#,
                1,
            );
        let page = convert(&styles, sheet);
        assert!(
            page.text(1, 1).starts_with('#'),
            "{size}: {}",
            page.text(1, 1)
        );
    }
}

#[test]
fn dates_before_march_1900_are_the_ones_excel_shows() {
    let cells = [0, 1, 31, 32, 59, 60, 61]
        .iter()
        .enumerate()
        .map(|(index, serial)| {
            let row = index + 1;
            format!(
                r#"<c r="A{row}"><v>{serial}</v></c><c r="B{row}"><f>YEAR(A{row})*10000+MONTH(A{row})*100+DAY(A{row})</f></c>"#
            )
        })
        .collect::<Vec<_>>();
    let page = convert(
        &styles(&[], ""),
        &format!(
            "<worksheet><sheetData>{}</sheetData></worksheet>",
            rows(&cells)
        ),
    );
    let dates = (1..=7).map(|row| page.text(row, 2)).collect::<Vec<_>>();
    assert_eq!(
        dates,
        [
            "19000100", "19000101", "19000131", "19000201", "19000228", "19000229", "19000301"
        ]
    );
}

#[test]
fn duplicates_are_found_among_cells_that_share_a_text() {
    let long = "a".repeat(30_000);
    let cells = [&*long, "b", &long.to_uppercase(), "c", "c"]
        .iter()
        .enumerate()
        .map(|(index, text)| text_cell(&format!("A{}", index + 1), text))
        .collect::<Vec<_>>();
    let page = convert(
        &styles(&[], RED),
        &format!(
            r#"<worksheet><sheetData>{}</sheetData><conditionalFormatting sqref="A1:A5"><cfRule type="duplicateValues" dxfId="0" priority="1"/></conditionalFormatting></worksheet>"#,
            rows(&cells)
        ),
    );
    let filled = (1..=5)
        .filter(|row| page.fill(*row, 1) == "#FFC7CE")
        .collect::<Vec<_>>();
    assert_eq!(filled, [1, 3, 4, 5]);
}
