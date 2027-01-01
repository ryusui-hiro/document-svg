//! What Excel shows of a cell that its own format does not say: the style of
//! the table it is in, the currency at the left of an accounting format, the
//! fonts of a wrapped text, and the picture of an object of another program.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const NAMESPACES: &str = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// The first page of a workbook with one sheet, and all warnings.
fn convert(styles: &str, sheet: &str, parts: &[(&str, &[u8])]) -> (String, Vec<String>) {
    let mut relationships = String::new();
    for (index, (name, _)) in parts.iter().enumerate() {
        let kind = if name.contains("table") {
            "table"
        } else {
            "image"
        };
        relationships += &format!(
            r#"<Relationship Id="rId{}" Type="{OFFICE}/{kind}" Target="../{}"/>"#,
            index + 1,
            name.trim_start_matches("xl/")
        );
    }
    let texts = [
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
                r#"<styleSheet {NAMESPACES}><numFmts><numFmt numFmtId="170" formatCode="_(&quot;$&quot;* #,##0.00_);_(&quot;$&quot;* \(#,##0.00\);_(&quot;$&quot;* &quot;-&quot;??_)"/><numFmt numFmtId="171" formatCode="&quot;No.&quot;*.0"/></numFmts><fonts><font><sz val="11"/><name val="Calibri"/></font></fonts><fills><fill/><fill><patternFill patternType="solid"><fgColor rgb="FF123456"/></patternFill></fill></fills><borders><border/></borders><cellXfs><xf/><xf fillId="1"/><xf numFmtId="170"/><xf numFmtId="171"/><xf><alignment wrapText="1"/></xf><xf numFmtId="14"/></cellXfs>{styles}</styleSheet>"#
            ),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(r#"<worksheet {NAMESPACES}>{sheet}</worksheet>"#),
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            format!("<Relationships>{relationships}</Relationships>"),
        ),
    ];
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    let texts = texts.iter().map(|(name, text)| (*name, text.as_bytes()));
    for (name, content) in texts.chain(parts.iter().copied()) {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let svg = fs::read_to_string(output.join(&report.pages[0].svg)).unwrap();
    let mut warnings = report.warnings;
    warnings.extend(report.pages.into_iter().flat_map(|page| page.warnings));
    (svg, warnings)
}

/// The element with an id, up to the end of its text.
fn element<'a>(svg: &'a str, id: &str) -> Option<&'a str> {
    let at = svg.find(&format!("id=\"{id}\""))?;
    let end = svg[at..].find('\n').unwrap_or(svg.len() - at);
    Some(&svg[at..at + end])
}

fn fill(svg: &str, row: usize, column: usize) -> Option<&str> {
    let rest = element(svg, &format!("cell-fill-{}-{}", row + 1, column + 1))?;
    rest.split(" fill=\"").nth(1)?.split('"').next()
}

fn table(style: &str, more: &str) -> Vec<u8> {
    format!(
        r#"<table {NAMESPACES} id="1" name="T" displayName="T" ref="A1:B5" totalsRowCount="1"><tableStyleInfo name="{style}" showFirstColumn="0" showLastColumn="0" showRowStripes="1" showColumnStripes="0"/>{more}</table>"#
    )
    .into_bytes()
}

const ROWS: &str = r#"<sheetData><row r="1"><c r="A1" t="str"><v>Name</v></c><c r="B1" t="str"><v>Sum</v></c></row><row r="2"><c r="A2" s="1"/></row><row r="3"/><row r="4"/><row r="5"><c r="A5" t="str"><v>Total</v></c></row></sheetData>"#;

#[test]
fn a_table_has_the_look_of_its_style() {
    // An extension at the end of the part has an element of the same name.
    let part = table(
        "TableStyleMedium2",
        r#"<extLst><ext><x14:table xmlns:x14="x14" altText="t"/></ext></extLst>"#,
    );
    let (svg, _) = convert("", ROWS, &[("xl/tables/table1.xml", &part)]);
    let header = fill(&svg, 0, 0).expect("a filled header");
    let stripe = fill(&svg, 1, 1).expect("a filled first row, though the file leaves the cell out");
    assert_eq!(fill(&svg, 0, 1), Some(header));
    assert_ne!(stripe, header);
    // A cell keeps a fill of its own.
    assert_eq!(fill(&svg, 1, 0), Some("#123456"));
    assert_eq!(fill(&svg, 2, 0), None);
    assert_eq!(fill(&svg, 3, 0), Some(stripe));
    assert_eq!(fill(&svg, 4, 0), None);
    let name = element(&svg, "cell-text-1-1").unwrap();
    assert!(name.contains(r#"font-weight="700""#), "{name}");
    assert!(name.contains(r##"fill="#FFFFFF""##), "{name}");
    let total = element(&svg, "cell-text-5-1").unwrap();
    assert!(total.contains(r#"font-weight="700""#), "{total}");
}

#[test]
fn a_table_can_have_a_style_of_the_workbook() {
    let styles = r#"<dxfs><dxf><fill><patternFill><bgColor rgb="FFAA0000"/></patternFill></fill></dxf><dxf><fill><patternFill><bgColor rgb="FF00AA00"/></patternFill></fill></dxf></dxfs><tableStyles><tableStyle name="Mine"><tableStyleElement type="headerRow" dxfId="0"/><tableStyleElement type="firstRowStripe" size="2" dxfId="1"/></tableStyle></tableStyles>"#;
    let part = table("Mine", "");
    let (svg, _) = convert(styles, ROWS, &[("xl/tables/table1.xml", &part)]);
    let column = (0..5).map(|row| fill(&svg, row, 1)).collect::<Vec<_>>();
    let green = Some("#00AA00");
    assert_eq!(column, [Some("#AA0000"), green, green, None, None]);
}

#[test]
fn an_accounting_format_has_its_currency_at_the_left_of_the_cell() {
    let sheet = r#"<cols><col min="1" max="1" width="20" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" s="2"><v>1234.5</v></c></row><row r="2"><c r="A2" s="2"><v>0</v></c></row><row r="3"><c r="A3" s="3"><v>7</v></c></row></sheetData>"#;
    let (svg, _) = convert("", sheet, &[]);
    let lead = element(&svg, "cell-lead-1-1").unwrap();
    assert!(
        lead.contains(" $<") && !lead.contains("text-anchor"),
        "{lead}"
    );
    let number = element(&svg, "cell-text-1-1").unwrap();
    assert!(number.contains(">1,234.50 <"), "{number}");
    assert!(number.contains(r#"text-anchor="end""#), "{number}");
    assert!(element(&svg, "cell-text-2-1").unwrap().contains(">-"));
    // Each has the width of its own text.
    let width = |text: &str| -> f64 {
        let (_, rest) = text.split_once("textLength=\"").unwrap_or(("", "0\""));
        rest.split('"').next().unwrap().parse().unwrap()
    };
    assert!(
        width(&lead) < width(&number).max(1.0) / 3.0,
        "{lead} {number}"
    );
    // Any other character is repeated.
    let lead = element(&svg, "cell-lead-3-1").unwrap();
    assert!(lead.contains("No......"), "{lead}");
}

#[test]
fn a_wrapped_cell_keeps_the_fonts_of_its_text() {
    let sheet = r#"<sheetData><row r="1"><c r="A1" s="4" t="inlineStr"><is><r><rPr><b/></rPr><t xml:space="preserve">Bold words </t></r><r><rPr><sz val="11"/></rPr><t>and then some plain ones</t></r></is></c></row></sheetData>"#;
    let (svg, _) = convert("", sheet, &[]);
    let first = element(&svg, "cell-text-1-1").unwrap();
    assert!(first.contains(r#"font-weight="700""#), "{first}");
    let last = svg.rfind("id=\"cell-text-1-1-").unwrap();
    let last = &svg[last..last + svg[last..].find('\n').unwrap()];
    assert!(
        last.contains("ones") && !last.contains("font-weight"),
        "{last}"
    );
}

#[test]
fn a_short_date_has_a_year_of_four_digits() {
    let sheet = r#"<sheetData><row r="1"><c r="A1" s="5"><v>44935</v></c></row></sheetData>"#;
    let (svg, _) = convert("", sheet, &[]);
    assert!(svg.contains(">1/9/2023<"), "{svg}");
}

#[test]
fn an_object_of_another_program_shows_its_picture() {
    let mut png = Vec::new();
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let object = |properties: &str| {
        format!(
            r#"<mc:AlternateContent><mc:Choice Requires="x14"><oleObject progId="Drawing.1" shapeId="1025" r:id="rId9"><objectPr {properties}><anchor><from><xdr:col xmlns:xdr="x">1</xdr:col><xdr:colOff xmlns:xdr="x">12700</xdr:colOff><xdr:row xmlns:xdr="x">1</xdr:row><xdr:rowOff xmlns:xdr="x">0</xdr:rowOff></from><to><xdr:col xmlns:xdr="x">3</xdr:col><xdr:colOff xmlns:xdr="x">0</xdr:colOff><xdr:row xmlns:xdr="x">4</xdr:row><xdr:rowOff xmlns:xdr="x">0</xdr:rowOff></to></anchor></objectPr></oleObject></mc:Choice><mc:Fallback><oleObject progId="Drawing.1" shapeId="1025" r:id="rId9"/></mc:Fallback></mc:AlternateContent>"#
        )
    };
    let sheet = |properties: &str| {
        format!(
            r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><oleObjects>{}</oleObjects>"#,
            object(properties)
        )
    };
    let part: &[(&str, &[u8])] = &[("xl/media/image1.png", &png)];
    let (svg, warnings) = convert("", &sheet(r#"r:id="rId1""#), part);
    assert_eq!(svg.matches("<image ").count(), 1, "{svg}");
    assert!(warnings.is_empty(), "{warnings:?}");
    let (svg, warnings) = convert("", &sheet(""), part);
    assert_eq!(svg.matches("<image ").count(), 0);
    assert!(
        warnings.iter().any(|warning| warning.contains("Drawing.1")),
        "{warnings:?}"
    );
    let (_, warnings) = convert("", &sheet(r#"print="0""#), part);
    assert!(warnings.is_empty(), "{warnings:?}");
}
