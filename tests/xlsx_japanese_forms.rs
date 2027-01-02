//! What Japanese forms made with Excel rely on: number formats for weekdays,
//! postal codes, 様 and 漢数字, dotted, double and diagonal borders, hatched
//! and gradient fills, and lines that do not start with 。.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// The first page of a sheet of these cells. `styles` holds the number
/// formats, fills, borders, cell formats and differential formats.
fn sheet(rows: &str, after: &str, strings: &[&str], styles: [&str; 5]) -> String {
    let [formats, fills, borders, cells, differential] = styles;
    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let styles = format!(
        r#"<styleSheet><numFmts>{formats}</numFmts><fonts><font><name val="ＭＳ ゴシック"/><sz val="10"/></font></fonts><fills><fill/><fill/>{fills}</fills><borders><border/>{borders}</borders><cellXfs><xf/>{cells}</cellXfs><dxfs>{differential}</dxfs></styleSheet>"#
    );
    let strings = strings
        .iter()
        .map(|text| format!("<si><t>{text}</t></si>"))
        .collect::<String>();
    let entries = [
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns:r="{office}"><sheets><sheet name="s" sheetId="1" r:id="rId1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(
                r#"<Relationships><Relationship Id="rId1" Type="{office}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{office}/styles" Target="styles.xml"/><Relationship Id="rId3" Type="{office}/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#
            ),
        ),
        ("xl/styles.xml", styles),
        ("xl/sharedStrings.xml", format!("<sst>{strings}</sst>")),
        (
            "xl/worksheets/sheet1.xml",
            format!(
                r#"<worksheet><cols><col min="1" max="3" width="20" customWidth="1"/></cols><sheetData>{rows}</sheetData>{after}</worksheet>"#
            ),
        ),
    ];
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    for (name, content) in entries {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    fs::read_to_string(output.join("page-0001.svg")).unwrap()
}

/// The start tags of the elements whose id starts with `id`.
fn elements<'a>(svg: &'a str, id: &str) -> Vec<&'a str> {
    svg.split('<')
        .filter(|tag| tag.contains(&format!("id=\"{id}")))
        .collect()
}

#[test]
fn number_formats_of_japanese_forms() {
    let formats = [
        r#"m"月"d"日"(aaa)"#,
        r#"@"様""#,
        "[&lt;=999]000;[&lt;=9999]000-00;000-0000",
        r#"[DBNum1][$-411]ggge"年"m"月"d"日""#,
        ";;;",
    ];
    let formats: String = formats
        .iter()
        .enumerate()
        .map(|(id, code)| {
            format!(
                r#"<numFmt numFmtId="{}" formatCode="{}"/>"#,
                200 + id,
                code.replace('"', "&quot;")
            )
        })
        .collect();
    let cells: String = (200..205)
        .map(|id| format!(r#"<xf numFmtId="{id}"/>"#))
        .collect();
    let rows = r#"<row r="1"><c r="A1" s="1"><v>45651</v></c></row><row r="2"><c r="A2" s="2" t="s"><v>0</v></c></row><row r="3"><c r="A3" s="3"><v>1000001</v></c></row><row r="4"><c r="A4" s="4"><v>43459</v></c></row><row r="5"><c r="A5" s="5" t="s"><v>1</v></c></row><row r="6"><c r="A6" t="s"><v>2</v></c></row>"#;
    let svg = sheet(
        rows,
        "",
        &["山田", "見せない文字", "一行目_x000D_\n二行目"],
        [&formats, "", "", &cells, ""],
    );
    for expected in [
        "12月25日(水)",
        "山田様",
        "100-0001",
        "平成三十年十二月二十五日",
    ] {
        assert!(svg.contains(expected), "no {expected}: {svg}");
    }
    assert!(!svg.contains("見せない文字"), "{svg}");
    assert!(!svg.contains("x000D"), "{svg}");
}

#[test]
fn borders_keep_their_style() {
    let borders = r#"<border><top style="dotted"/><bottom style="double"><color rgb="FF112233"/></bottom></border><border diagonalUp="1"><diagonal style="thin"/></border>"#;
    let cells = r#"<xf borderId="1"/><xf borderId="2"/>"#;
    let rows = r#"<row r="1"><c r="A1" s="1"/></row><row r="2"><c r="B2" s="2"/></row>"#;
    let svg = sheet(rows, "", &[], ["", "", borders, cells, ""]);
    let lines = elements(&svg, "cell-border-1-1-");
    assert_eq!(lines.len(), 2, "{svg}");
    assert!(lines[0].contains("stroke-dasharray=\"1.5"), "{svg}");
    // A double line is two.
    let double = lines[1].split(" d=\"").nth(1).unwrap();
    let path = double.split('"').next().unwrap();
    assert_eq!(path.matches('M').count(), 2, "{svg}");
    assert!(
        double.contains("#112233") && !double.contains("dasharray"),
        "{svg}"
    );
    let diagonal = elements(&svg, "cell-border-2-2-");
    assert_eq!(diagonal.len(), 1, "{svg}");
}

#[test]
fn hatched_and_gradient_fills_are_drawn() {
    let fills = r#"<fill><patternFill patternType="lightUp"><fgColor rgb="FF446688"/></patternFill></fill><fill><gradientFill degree="90"><stop position="0"><color rgb="FFABCDEF"/></stop><stop position="1"><color rgb="FF123456"/></stop></gradientFill></fill>"#;
    let cells = r#"<xf fillId="2"/><xf fillId="3"/>"#;
    let rows = r#"<row r="1"><c r="A1" s="1"/><c r="B1" s="2"/></row>"#;
    let svg = sheet(rows, "", &[], ["", fills, "", cells, ""]);
    let upper = svg.to_uppercase();
    assert!(
        svg.contains("<pattern ") && upper.contains("#446688"),
        "{svg}"
    );
    assert!(
        svg.contains("<linearGradient ") && upper.contains("#ABCDEF") && upper.contains("#123456"),
        "{svg}"
    );
    assert!(
        elements(&svg, "cell-fill-1-1")[0].contains("fill=\"url(#"),
        "{svg}"
    );
}

#[test]
fn a_conditional_format_draws_its_borders() {
    let differential =
        r#"<dxf><border><bottom style="thin"><color rgb="FFCC0011"/></bottom></border></dxf>"#;
    let rows = r#"<row r="1"><c r="A1"><v>5</v></c></row><row r="2"><c r="A2"><v>1</v></c></row>"#;
    let after = r#"<conditionalFormatting sqref="A1:A2"><cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThan"><formula>3</formula></cfRule></conditionalFormatting>"#;
    let svg = sheet(rows, after, &[], ["", "", "", "", differential]);
    assert_eq!(elements(&svg, "cell-border-1-1-").len(), 1, "{svg}");
    assert_eq!(elements(&svg, "cell-border-2-1-").len(), 0, "{svg}");
}

#[test]
fn a_wrapped_line_does_not_start_with_a_closing_mark() {
    // Twenty digits wide: ten full-width characters to a line.
    let text = "一二三四五六七八九十。続きの文章があります。";
    let cells = r#"<xf><alignment wrapText="1"/></xf>"#;
    let rows = r#"<row r="1" ht="60" customHeight="1"><c r="A1" s="1" t="s"><v>0</v></c></row>"#;
    let svg = sheet(rows, "", &[text], ["", "", "", cells, ""]);
    let lines: Vec<&str> = svg
        .split("</tspan>")
        .filter_map(|part| part.rsplit('>').next())
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert!(lines.len() > 1, "{svg}");
    assert_eq!(lines.concat(), text, "{svg}");
    assert!(
        lines.iter().all(|line| !line.starts_with('。')),
        "{lines:?}"
    );
}

#[test]
fn a_wrapped_line_may_end_with_the_hyphen_of_a_word() {
    let lines = |text: &str| {
        let cells = r#"<xf><alignment wrapText="1"/></xf>"#;
        let rows =
            r#"<row r="1" ht="60" customHeight="1"><c r="A1" s="1" t="s"><v>0</v></c></row>"#;
        let svg = sheet(rows, "", &[text], ["", "", "", cells, ""]);
        svg.split("</tspan>")
            .filter_map(|part| part.rsplit('>').next())
            .filter(|line| !line.trim().is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    // As in Excel's own PDF files: 「C1-|03-03 and To-|Be.
    assert_eq!(
        lines("一二三四五六七八C1-03-03の結果"),
        ["一二三四五六七八C1-", "03-03の結果"]
    );
    // The minus of a number stays with it.
    assert_eq!(
        lines("一二三四五六七八九 -1234の値"),
        ["一二三四五六七八九", "-1234の値"]
    );
}
