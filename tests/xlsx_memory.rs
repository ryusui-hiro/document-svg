//! Small workbooks that ask for far more memory than their size: cells share
//! strings in the file, so they have to share them in memory too.
//!
//! Every workbook here is written by the test itself.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConversionReport, ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const LONGEST: usize = 32_767;
const STYLES: &str = r#"<styleSheet><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><cellXfs count="2"><xf fontId="0"/><xf fontId="0" applyAlignment="1"><alignment textRotation="255"/></xf></cellXfs></styleSheet>"#;

struct Converted {
    report: ConversionReport,
    pages: Vec<String>,
}

/// Convert a workbook of `sheets` (their rows) with one shared string item.
/// The file has to stay small, or the test proves nothing.
fn convert(shared: &str, sheets: &[&str]) -> Result<Converted, String> {
    convert_styled(STYLES, shared, sheets)
}

fn convert_styled(styles: &str, shared: &str, sheets: &[&str]) -> Result<Converted, String> {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let kind = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let numbers = 1..=sheets.len();
    let mut entries = vec![
        (
            "xl/workbook.xml".to_string(),
            format!(
                r#"<workbook xmlns:r="r"><sheets>{}</sheets></workbook>"#,
                numbers
                    .clone()
                    .map(|n| format!(r#"<sheet name="S{n}" sheetId="{n}" r:id="r{n}"/>"#))
                    .collect::<String>()
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels".into(),
            format!(
                r#"<Relationships>{}<Relationship Id="s" Type="{kind}/sharedStrings" Target="sharedStrings.xml"/><Relationship Id="t" Type="{kind}/styles" Target="styles.xml"/></Relationships>"#,
                numbers
                    .map(|n| format!(
                        r#"<Relationship Id="r{n}" Type="{kind}/worksheet" Target="worksheets/sheet{n}.xml"/>"#
                    ))
                    .collect::<String>()
            ),
        ),
        ("xl/sharedStrings.xml".into(), format!("<sst>{shared}</sst>")),
        ("xl/styles.xml".into(), styles.into()),
    ];
    for (index, rows) in sheets.iter().enumerate() {
        entries.push((
            format!("xl/worksheets/sheet{}.xml", index + 1),
            format!("<worksheet><sheetData>{rows}</sheetData></worksheet>"),
        ));
    }
    let mut writer = ZipWriter::new(File::create(&input).unwrap());
    for (name, content) in &entries {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(content.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
    assert!(fs::metadata(&input).unwrap().len() < 200_000);

    let output = temporary.path().join("svg");
    let report = convert_path(&input, &output, &ConvertOptions::default())
        .map_err(|error| error.to_string())?;
    let pages = report
        .pages
        .iter()
        .map(|page| fs::read_to_string(output.join(&page.svg)).unwrap())
        .collect();
    Ok(Converted { report, pages })
}

fn plain(length: usize) -> String {
    format!("<si><t>{}</t></si>", "a".repeat(length))
}

/// `count` rows whose cell in column A is the shared string.
fn shared_rows(count: usize, style: usize) -> String {
    (1..=count)
        .map(|row| format!(r#"<row r="{row}"><c r="A{row}" t="s" s="{style}"><v>0</v></c></row>"#))
        .collect()
}

/// `count` rows whose cell in column B is a formula without a saved value.
fn formula_rows(count: usize, formula: impl Fn(usize) -> String) -> String {
    (1..=count)
        .map(|row| {
            format!(
                r#"<row r="{row}"><c r="B{row}"><f>{}</f></c></row>"#,
                formula(row)
            )
        })
        .collect()
}

/// The bytes of memory a conversion adds at its peak cannot be read portably,
/// so these check that a workbook that used to need gigabytes converts.
#[test]
fn a_long_string_shared_by_many_cells_is_drawn_in_each() {
    let converted = convert(&plain(LONGEST), &[&shared_rows(4_000, 0)]).unwrap();
    let drawn = converted
        .pages
        .iter()
        .map(|page| page.matches(">aaaa").count())
        .sum::<usize>();
    assert_eq!(drawn, 4_000);
    assert!(converted.report.warnings.is_empty());
}

#[test]
fn long_strings_read_through_formulas_are_drawn() {
    let each = formula_rows(1_000, |row| format!("S2!A{row}"));
    let converted = convert(&plain(LONGEST), &[&each, &shared_rows(1_000, 0)]).unwrap();
    let drawn = converted
        .pages
        .iter()
        .map(|page| page.matches(">aaaa").count())
        .sum::<usize>();
    assert_eq!(drawn, 2_000);
}

#[test]
fn equal_runs_are_one_and_countless_different_ones_are_joined() {
    let equal = "<r><rPr><b/></rPr><t>a</t></r>".repeat(20_000);
    let converted = convert(&format!("<si>{equal}</si>"), &[&shared_rows(500, 0)]).unwrap();
    assert!(converted.pages[0].contains(&"a".repeat(20_000)));
    assert!(converted.report.warnings.is_empty());

    let different = "<r><rPr><b/></rPr><t>a</t></r><r><t>b</t></r>".repeat(10_000);
    let converted = convert(&format!("<si>{different}</si>"), &[&shared_rows(500, 0)]).unwrap();
    assert!(converted.pages[0].contains(&"ab".repeat(9_000)));
    assert!(
        converted
            .report
            .warnings
            .iter()
            .any(|warning| warning.contains("changes its font more than")),
        "{:?}",
        converted.report.warnings
    );
}

#[test]
fn hidden_lines_of_stacked_text_are_not_an_element_each() {
    let converted = convert(&plain(LONGEST), &[&shared_rows(50, 1)]).unwrap();
    let elements = converted
        .pages
        .iter()
        .map(|page| page.matches("<text").count())
        .sum::<usize>();
    assert!((50..50 * 100).contains(&elements), "{elements}");
    let letters = converted
        .pages
        .iter()
        .map(|page| page.matches("a a a a a").count())
        .sum::<usize>();
    assert!(letters > 50, "the hidden text is kept");
}

#[test]
fn a_formula_that_keeps_doubling_text_ends_in_an_error_value() {
    let rows = formula_rows(40, |row| match row {
        1 => r#""0123456789abcdef""#.into(),
        _ => format!("CONCAT(B{0},B{0})", row - 1),
    });
    let converted = convert("", &[&rows]).unwrap();
    assert!(converted.pages[0].contains("#VALUE!"));
    assert!(converted.pages[0].len() < 1_000_000);
}

#[test]
fn a_formula_may_name_a_range_of_long_texts_many_times() {
    let arguments = vec!["A2:A201"; 400].join(",");
    let rows = format!(
        r#"<row r="1"><c r="B1"><f>COUNTA({arguments})</f></c></row>{}"#,
        shared_rows(201, 0).split_once("</row>").unwrap().1
    );
    let converted = convert(&plain(LONGEST), &[&rows]).unwrap();
    assert!(converted.pages[0].contains(">80000<"));
}

#[test]
fn a_string_longer_than_a_cell_holds_is_cut_and_reported() {
    let converted = convert(&plain(LONGEST + 5), &[&shared_rows(2, 0)]).unwrap();
    assert!(converted.pages[0].contains(&"a".repeat(LONGEST)));
    assert!(!converted.pages[0].contains(&"a".repeat(LONGEST + 1)));
    assert!(
        converted
            .report
            .warnings
            .iter()
            .any(|warning| warning.contains("cut to the 32767 characters")),
        "{:?}",
        converted.report.warnings
    );

    let converted = convert(&plain(LONGEST), &[&shared_rows(2, 0)]).unwrap();
    assert!(converted.pages[0].contains(&"a".repeat(LONGEST)));
    assert!(converted.report.warnings.is_empty());
}

#[test]
fn cells_that_share_a_rich_string_all_keep_its_runs() {
    let shared = "<si><r><t>Status: </t></r><r><rPr><b/></rPr><t>paid</t></r></si>";
    let converted = convert(shared, &[&shared_rows(3, 0)]).unwrap();
    assert_eq!(converted.pages[0].matches(">paid<").count(), 3);
    assert_eq!(converted.pages[0].matches(">Status: <").count(), 3);
}

/// Rules that read the same at each cell, each over the whole sheet, used to
/// keep a list of their cells each.
#[test]
fn many_rules_over_many_cells_end() {
    let rules = (0..300)
        .map(|index| {
            format!(
                r#"<conditionalFormatting sqref="A1:GR1000"><cfRule type="expression" dxfId="0" priority="{index}"><formula>$A$1=1</formula></cfRule></conditionalFormatting>"#
            )
        })
        .collect::<String>();
    let converted = convert(
        "",
        &[&format!(
            r#"<row r="1"><c r="A1"><v>1</v></c></row><row r="1000"><c r="GR1000"><v>1</v></c></row></sheetData>{rules}<sheetData>"#
        )],
    )
    .unwrap();
    assert!(
        converted.report.warnings.is_empty(),
        "{:?}",
        converted.report.warnings
    );
}

#[test]
fn joining_many_short_texts_takes_time_for_each_once() {
    let mut rows = format!(
        "<row r=\"1\">{}</row>",
        (0..200).map(|_| "<c><v>1</v></c>").collect::<String>()
    );
    for row in 2..400 {
        rows.push_str(&format!(
            r#"<row r="{row}"><c><f>CONCAT($A$1:$GR$1,$A$1:$GR$1,$A$1:$GR$1)</f></c></row>"#
        ));
    }
    let converted = convert("", &[&rows]).unwrap();
    assert!(
        converted
            .pages
            .iter()
            .any(|page| page.contains("1111111111"))
    );
}

/// Rules over different ranges, each of which colours every empty cell of
/// its own.
#[test]
fn coloured_empty_cells_are_bounded() {
    let rules = (0..12)
        .map(|index| {
            format!(
                r#"<conditionalFormatting sqref="A{}:CB{}"><cfRule type="expression" dxfId="0" priority="{index}"><formula>TRUE</formula></cfRule></conditionalFormatting>"#,
                index * 2400 + 1,
                index * 2400 + 2400
            )
        })
        .collect::<String>();
    let names = r#"<row r="1"><c r="A1"><v>1</v></c></row><row r="28800"><c r="CB28800"><v>1</v></c></row>"#;
    let result = convert("", &[&format!("{names}</sheetData>{rules}<sheetData>")]);
    match result {
        Ok(converted) => assert!(
            converted
                .report
                .warnings
                .iter()
                .any(|warning| warning.contains("empty cells")),
            "{:?}",
            converted.report.warnings
        ),
        // The pages may come to more than the limit first.
        Err(error) => assert!(error.contains("pages"), "{error}"),
    }
}

/// A format that repeats a text makes a short text long in each cell.
#[test]
fn texts_that_a_format_repeats_are_bounded() {
    let format = "@".repeat(255);
    let styles = STYLES
        .replace(
            "<fonts",
            &format!(r#"<numFmts><numFmt numFmtId="200" formatCode="{format}"/></numFmts><fonts"#),
        )
        .replace(r#"<xf fontId="0"/>"#, r#"<xf fontId="0" numFmtId="200"/>"#);
    // Distinct texts of 129 characters, each shown as 32,767.
    let rows = (1..=3000)
        .map(|row| format!(r#"<row r="{row}"><c t="str"><v>{row:0>129}</v></c></row>"#))
        .collect::<String>();
    let converted = convert_styled(&styles, "", &[&rows]).unwrap();
    assert!(
        converted
            .report
            .warnings
            .iter()
            .any(|warning| warning.contains("show the text itself")),
        "{:?}",
        converted.report.warnings
    );
}

/// Each cell shows one shared text by a format of its own, so none of the
/// results can be shared.
#[test]
fn texts_shown_by_thousands_of_formats_are_bounded() {
    let numbers = 1..=3000;
    let formats = numbers
        .clone()
        .map(|n| format!(r#"<numFmt numFmtId="{}" formatCode="@{n}"/>"#, n + 200))
        .collect::<String>();
    let cells = numbers
        .clone()
        .map(|n| format!(r#"<xf fontId="0" numFmtId="{}"/>"#, n + 200))
        .collect::<String>();
    let styles = STYLES
        .replace("<fonts", &format!("<numFmts>{formats}</numFmts><fonts"))
        .replace("</cellXfs>", &format!("{cells}</cellXfs>"));
    let rows = numbers
        .map(|n| format!(r#"<row r="{n}"><c t="s" s="{}"><v>0</v></c></row>"#, n + 1))
        .collect::<String>();
    let converted = convert_styled(&styles, &plain(LONGEST - 10), &[&rows]).unwrap();
    assert!(
        converted
            .report
            .warnings
            .iter()
            .any(|warning| warning.contains("show the text itself")),
        "{:?}",
        converted.report.warnings
    );
}
