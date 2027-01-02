//! What realistic workbooks print that LibreOffice's export showed docsvg
//! getting wrong: Excel 2007 data bars, gradient-filled shapes, shrink to
//! fit, number-format colours, rich-text cells and picture borders.
//!
//! Every workbook here is written by the test itself, apart from the
//! generated fixture `tests/fixtures/xlsx_realistic.xlsx`.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

#[allow(dead_code)]
mod common;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// Convert a one-sheet workbook and return each page's SVG.
fn convert(sheet: &str, parts: &[(&str, String)]) -> Vec<String> {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let mut entries = vec![
        (
            "xl/workbook.xml".to_string(),
            r#"<workbook xmlns:r="r"><sheets><sheet name="Book" sheetId="1" r:id="rId1"/></sheets></workbook>"#.to_string(),
        ),
        (
            "xl/_rels/workbook.xml.rels".to_string(),
            format!(
                r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
            ),
        ),
        ("xl/worksheets/sheet1.xml".to_string(), sheet.to_string()),
    ];
    for (name, xml) in parts {
        entries.push(((*name).to_string(), xml.clone()));
    }
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    for (name, content) in &entries {
        zip.start_file(name.as_str(), SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    (1..=report.page_count)
        .map(|number| read(&output, number))
        .collect()
}

fn read(output: &Path, number: usize) -> String {
    fs::read_to_string(output.join(format!("page-{number:04}.svg"))).unwrap()
}

fn element<'a>(svg: &'a str, id: &str) -> &'a str {
    let marker = format!("id=\"{id}\"");
    let at = svg
        .find(&marker)
        .unwrap_or_else(|| panic!("no element {id}"));
    let start = svg[..at].rfind('<').unwrap();
    let end = at + svg[at..].find('>').unwrap();
    &svg[start..=end]
}

fn attribute<'a>(element: &'a str, name: &str) -> &'a str {
    let marker = format!(" {name}=\"");
    let start = element
        .find(&marker)
        .unwrap_or_else(|| panic!("no {name} in {element}"))
        + marker.len();
    let end = start + element[start..].find('"').unwrap();
    &element[start..end]
}

fn numbers(d: &str) -> Vec<f64> {
    d.split(' ').filter_map(|part| part.parse().ok()).collect()
}

/// The numbers of an element's path data spelled out absolute,
/// `M x y L x y ...`, in order.
fn path_numbers(element: &str) -> Vec<f64> {
    numbers(attribute(&common::absolute(element), "d"))
}

/// The `(left, right)` of a rectangle path `M x y L x y L x y L x y Z`.
fn horizontal_extent(svg: &str, id: &str) -> (f64, f64) {
    let values = path_numbers(element(svg, id));
    (values[0], values[2])
}

/// The two colours of a gradient, which Office blends in sixteen steps.
fn ends(stops: &[String]) -> [&str; 2] {
    assert_eq!(stops.len(), 17, "{stops:?}");
    [&stops[0], &stops[16]]
}

/// The `<stop>` colours of the gradient an element's fill points at.
fn gradient_stops(svg: &str, id: &str) -> Vec<String> {
    let fill = attribute(element(svg, id), "fill");
    let gradient = fill
        .strip_prefix("url(#")
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or_else(|| panic!("{id} is filled with {fill}, not a gradient"));
    let start = svg.find(&format!("id=\"{gradient}\"")).unwrap();
    let end = start + svg[start..].find("Gradient>").unwrap();
    svg[start..end]
        .split("stop-color=\"")
        .skip(1)
        .map(|rest| rest[..rest.find('"').unwrap()].to_string())
        .collect()
}

/// The `<tspan>` elements of a text element.
fn tspans<'a>(svg: &'a str, id: &str) -> Vec<&'a str> {
    let at = svg.find(&format!("id=\"{id}\"")).unwrap();
    let end = at + svg[at..].find("</text>").unwrap();
    svg[at..end]
        .split("<tspan")
        .skip(1)
        .map(|part| &part[..part.find("</tspan>").unwrap()])
        .collect()
}

fn styles(number_formats: &str, cell_formats: &[&str]) -> (&'static str, String) {
    (
        "xl/styles.xml",
        format!(
            r#"<styleSheet><numFmts>{number_formats}</numFmts><fonts><font><sz val="11"/><name val="Calibri"/></font></fonts><fills><fill><patternFill patternType="none"/></fill></fills><borders><border/></borders><cellXfs><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>{}</cellXfs></styleSheet>"#,
            cell_formats.concat()
        ),
    )
}

fn bar_sheet(values: &[i32], extension: &str) -> String {
    let rows = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            format!(
                r#"<row r="{0}"><c r="A{0}"><v>{value}</v></c></row>"#,
                index + 1
            )
        })
        .collect::<String>();
    let rule_extension = if extension.is_empty() {
        String::new()
    } else {
        r#"<extLst><ext uri="{B025F937-C7B1-47D3-B67F-A62EFF666E3E}"><x14:id>{BAR-1}</x14:id></ext></extLst>"#.to_string()
    };
    format!(
        r#"<worksheet xmlns:x14="x14"><cols><col min="1" max="1" width="20" customWidth="1"/></cols><sheetData>{rows}</sheetData><conditionalFormatting sqref="A1:A{}"><cfRule type="dataBar" priority="1"><dataBar><cfvo type="min"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar>{rule_extension}</cfRule></conditionalFormatting>{extension}</worksheet>"#,
        values.len()
    )
}

#[test]
fn excel_2007_data_bars_grow_from_the_left_with_a_gradient_even_below_zero() {
    let svg = &convert(&bar_sheet(&[-50, 0, 50], ""), &[])[0];
    let lowest = horizontal_extent(svg, "cell-data-bar-1-1");
    let middle = horizontal_extent(svg, "cell-data-bar-2-1");
    let highest = horizontal_extent(svg, "cell-data-bar-3-1");
    // Every bar starts at the cell's left edge; the lowest value gets the
    // 10% minimum and the highest the 90% maximum, as Excel draws them.
    assert_eq!(lowest.0, middle.0);
    assert_eq!(lowest.0, highest.0);
    let length = |extent: (f64, f64)| extent.1 - extent.0;
    assert!((length(highest) / length(lowest) - 9.0).abs() < 1e-6);
    assert!((length(middle) / length(lowest) - 5.0).abs() < 1e-6);
    assert_eq!(
        gradient_stops(svg, "cell-data-bar-1-1"),
        ["#638EC6", "#FFFFFF"]
    );
    assert!(!svg.contains("cell-data-bar-axis"));
}

#[test]
fn excel_2010_data_bars_put_negative_values_left_of_an_axis() {
    let extension = r#"<extLst><ext uri="{78C0D931-6437-407d-A8EE-F0AAD7539E65}"><x14:conditionalFormattings><x14:conditionalFormatting><x14:cfRule type="dataBar" id="{BAR-1}"><x14:dataBar minLength="0" maxLength="100" gradient="0" axisPosition="automatic"><x14:cfvo type="autoMin"/><x14:cfvo type="autoMax"/><x14:negativeFillColor rgb="FFFF0000"/><x14:axisColor rgb="FF000000"/></x14:dataBar></x14:cfRule></x14:conditionalFormatting></x14:conditionalFormattings></ext></extLst>"#;
    let svg = &convert(&bar_sheet(&[-50, 0, 50], extension), &[])[0];
    let negative = element(svg, "cell-data-bar-1-1");
    let positive = element(svg, "cell-data-bar-3-1");
    assert_eq!(attribute(negative, "fill"), "#FF0000");
    assert_eq!(attribute(positive, "fill"), "#638EC6");
    let (negative_left, negative_right) = horizontal_extent(svg, "cell-data-bar-1-1");
    let (positive_left, positive_right) = horizontal_extent(svg, "cell-data-bar-3-1");
    // Both meet at the axis in the middle of the cell.
    assert!((negative_right - positive_left).abs() < 1e-6);
    assert!(((negative_right - negative_left) - (positive_right - positive_left)).abs() < 1e-6);
    let axis = path_numbers(element(svg, "cell-data-bar-axis-1-1"));
    assert!((axis[0] - positive_left).abs() < 1e-6);
}

#[test]
fn gradient_filled_shapes_keep_their_stops() {
    let sheet = r#"<worksheet xmlns:r="r"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Shapes</t></is></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#;
    let drawing = r#"<xdr:wsDr xmlns:xdr="xdr" xmlns:a="a"><xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>6</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Sun"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="ellipse"/><a:gradFill><a:gsLst><a:gs pos="100000"><a:srgbClr val="C55A11"/></a:gs><a:gs pos="0"><a:srgbClr val="FFC000"/></a:gs></a:gsLst><a:lin ang="5400000"/></a:gradFill><a:ln><a:solidFill><a:srgbClr val="843C0C"/></a:solidFill></a:ln></xdr:spPr></xdr:sp><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#;
    let svg = &convert(
        sheet,
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                format!(
                    r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
                ),
            ),
            ("xl/drawings/drawing1.xml", drawing.to_string()),
        ],
    )[0];
    // The stops are sorted by position, whatever order the file lists them.
    assert_eq!(
        ends(&gradient_stops(svg, "drawing-shape-1-1")),
        ["#FFC000", "#C55A11"]
    );
    // ang="5400000" runs top to bottom across the shape's box.
    let fill = attribute(element(svg, "drawing-shape-1-1"), "fill");
    let gradient = element(svg, &fill[5..fill.len() - 1]);
    assert_eq!(attribute(gradient, "x1"), attribute(gradient, "x2"));
    assert!(number(gradient, "y1") < number(gradient, "y2"));
}

fn number(element: &str, name: &str) -> f64 {
    attribute(element, name).parse().unwrap()
}

#[test]
fn shrink_to_fit_draws_a_long_line_smaller_inside_its_cell() {
    let sheet = r#"<worksheet><cols><col min="1" max="2" width="10" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" s="1" t="inlineStr"><is><t>A line far too long for its narrow cell</t></is></c></row><row r="2"><c r="A2" s="1" t="inlineStr"><is><t>Short</t></is></c></row></sheetData></worksheet>"#;
    let svg = &convert(
        sheet,
        &[styles(
            "",
            &[
                r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" applyAlignment="1"><alignment shrinkToFit="1"/></xf>"#,
            ],
        )],
    )[0];
    let long = tspans(svg, "cell-text-1-1")[0];
    let short = tspans(svg, "cell-text-2-1")[0];
    let size = |tspan: &str| -> f64 { attribute(tspan, "font-size").parse().unwrap() };
    assert!(size(long) < 6.0, "{long}");
    assert_eq!(size(short), 11.0);
    // A shrunk line stays inside its own cell instead of running on.
    let at = svg.find("id=\"cell-clip-1-1\"").unwrap();
    let clip = &svg[at..at + svg[at..].find("</clipPath>").unwrap()];
    assert!(common::absolute(clip).contains("M 0 0 L 52.5 0 "), "{clip}");
}

#[test]
fn number_formats_colour_negative_values() {
    let sheet = r#"<worksheet><sheetData><row r="1"><c r="A1" s="1"><v>-1200</v></c><c r="B1" s="1"><v>1200</v></c><c r="C1" s="2"><v>-1200</v></c><c r="D1" s="3"><v>0.25</v></c></row></sheetData></worksheet>"#;
    let svg = &convert(
        sheet,
        &[styles(
            r##"<numFmt numFmtId="164" formatCode="#,##0;[Red]\-#,##0"/><numFmt numFmtId="165" formatCode="[Blue]0%"/>"##,
            &[
                r#"<xf numFmtId="164" fontId="0" fillId="0" borderId="0" applyNumberFormat="1"/>"#,
                r#"<xf numFmtId="38" fontId="0" fillId="0" borderId="0" applyNumberFormat="1"/>"#,
                r#"<xf numFmtId="165" fontId="0" fillId="0" borderId="0" applyNumberFormat="1"/>"#,
            ],
        )],
    )[0];
    let fill = |id: &str| attribute(tspans(svg, id)[0], "fill").to_string();
    assert_eq!(fill("cell-text-1-1"), "#FF0000");
    assert!(tspans(svg, "cell-text-1-1")[0].ends_with(">-1,200"));
    assert_eq!(fill("cell-text-1-2"), "#000000");
    // Built-in format 38 is `#,##0;[Red](#,##0)`.
    assert_eq!(fill("cell-text-1-3"), "#FF0000");
    assert!(tspans(svg, "cell-text-1-3")[0].ends_with(">(1,200)"));
    assert_eq!(fill("cell-text-1-4"), "#0000FF");
}

#[test]
fn rich_text_cells_keep_each_runs_font() {
    let sheet = r#"<worksheet><cols><col min="1" max="2" width="30" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" t="s"><v>1</v></c><c r="B1" t="inlineStr"><is><r><t xml:space="preserve">Note: </t></r><r><rPr><i/><sz val="9"/><color rgb="FFC00000"/></rPr><t>over budget</t></r></is></c></row><row r="2"><c r="A2" t="s"><v>0</v></c></row></sheetData></worksheet>"#;
    let shared = r#"<sst><si><t>Plain</t></si><si><r><t xml:space="preserve">Status: </t></r><r><rPr><b/><color rgb="FF00B050"/></rPr><t>paid</t></r></si></sst>"#;
    let svg = &convert(sheet, &[("xl/sharedStrings.xml", shared.to_string())])[0];
    let shared_runs = tspans(svg, "cell-text-1-1");
    assert_eq!(shared_runs.len(), 2);
    assert!(shared_runs[0].ends_with(">Status: "));
    // Regular weight: 400 is the SVG default and is not written, and no
    // ancestor sets another weight.
    assert!(!shared_runs[0].contains(" font-weight="));
    assert!(!element(svg, "cell-text-1-1").contains(" font-weight="));
    assert!(!svg[..svg.find("<text").unwrap()].contains(" font-weight="));
    assert_eq!(attribute(shared_runs[1], "font-weight"), "700");
    assert_eq!(attribute(shared_runs[1], "fill"), "#00B050");
    let inline_runs = tspans(svg, "cell-text-1-2");
    assert_eq!(inline_runs.len(), 2);
    assert_eq!(attribute(inline_runs[1], "font-style"), "italic");
    assert_eq!(attribute(inline_runs[1], "font-size"), "9");
    assert_eq!(attribute(inline_runs[1], "fill"), "#C00000");
    assert_eq!(tspans(svg, "cell-text-2-1").len(), 1);
}

#[test]
fn a_picture_draws_its_own_border() {
    let sheet = r#"<worksheet xmlns:r="r"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Logo</t></is></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#;
    let picture = |name: &str, line: &str| {
        format!(
            r#"<xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1270000" cy="635000"/><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="2" name="{name}"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId1"/><a:stretch/></xdr:blipFill><xdr:spPr><a:prstGeom prst="rect"/>{line}</xdr:spPr></xdr:pic><xdr:clientData/></xdr:oneCellAnchor>"#
        )
    };
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="xdr" xmlns:a="a" xmlns:r="r">{}{}</xdr:wsDr>"#,
        picture(
            "Framed",
            r#"<a:ln w="38100"><a:solidFill><a:srgbClr val="1F4E79"/></a:solidFill></a:ln>"#
        ),
        picture("Plain", "<a:ln><a:noFill/></a:ln>")
    );
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("picture.xlsx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    let mut add = |name: &str, bytes: &[u8]| {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    };
    add(
        "xl/workbook.xml",
        br#"<workbook xmlns:r="r"><sheets><sheet name="Book" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
    );
    add(
        "xl/_rels/workbook.xml.rels",
        format!(r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#).as_bytes(),
    );
    add("xl/worksheets/sheet1.xml", sheet.as_bytes());
    add(
        "xl/worksheets/_rels/sheet1.xml.rels",
        format!(r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#).as_bytes(),
    );
    add("xl/drawings/drawing1.xml", drawing.as_bytes());
    add(
        "xl/drawings/_rels/drawing1.xml.rels",
        format!(r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/image" Target="../media/image1.png"/></Relationships>"#).as_bytes(),
    );
    use base64::Engine;
    add(
        "xl/media/image1.png",
        &base64::engine::general_purpose::STANDARD
            .decode(png)
            .unwrap(),
    );
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let svg = read(&output, 1);
    let outline = element(&svg, "drawing-image-1-1-outline");
    assert_eq!(attribute(outline, "stroke"), "#1F4E79");
    assert_eq!(attribute(outline, "stroke-width"), "3");
    assert_eq!(attribute(outline, "fill"), "none");
    // It runs around the picture, and turns its corners round.
    assert_eq!(attribute(outline, "stroke-linejoin"), "round");
    let number = |name| -> f64 {
        attribute(element(&svg, "drawing-image-1-1"), name)
            .parse()
            .unwrap()
    };
    let corner = format!("M{} {}", number("x") - 1.5, number("y") - 1.5);
    assert!(
        attribute(outline, "d").starts_with(&corner),
        "{outline} {corner}"
    );
    assert!(svg.contains("id=\"drawing-image-1-2\""));
    assert!(!svg.contains("drawing-image-1-2-outline"));
}

#[test]
fn the_realistic_fixture_prints_its_invoice_dashboard_terms_and_ledger() {
    let temporary = TempDir::new().unwrap();
    let output = temporary.path().join("out");
    let report = convert_path(
        Path::new("tests/fixtures/xlsx_realistic.xlsx"),
        &output,
        &ConvertOptions::default(),
    )
    .unwrap();
    // Invoice, Dashboard on two pages split at the column break after F,
    // Terms on two pages split at the row break after 18, and Ledger. The
    // hidden Lookup and very hidden Archive are not printed, as in Excel.
    assert_eq!(report.page_count, 6);
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("Lookup is hidden in the workbook and was not printed"))
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("Archive is veryHidden"))
    );
    let pages = (1..=report.page_count)
        .map(|number| read(&output, number))
        .collect::<Vec<_>>();

    // Invoice: the signature picture spans F:H, and hidden G adds nothing:
    // F is 16 characters and H 12, at 5.64 points each on paper.
    let signature = element(&pages[0], "drawing-image-1-3");
    assert_eq!(attribute(signature, "width"), "157.93548");
    assert_eq!(attribute(signature, "height"), "58.32258");

    // Dashboard: Excel 2007 bars start at the cell edge, the lowest score
    // (-40, Team E) included; the ellipse keeps its gradient.
    let dashboard = &pages[1];
    let (left, _) = horizontal_extent(dashboard, "cell-data-bar-6-2");
    let (first_left, _) = horizontal_extent(dashboard, "cell-data-bar-2-2");
    assert_eq!(left, first_left);
    assert_eq!(
        ends(&gradient_stops(&pages[2], "drawing-shape-3-4")),
        ["#FFC000", "#C55A11"]
    );

    // Terms: the shrink-to-fit line is drawn smaller than the 11 pt font.
    let shrunk = tspans(&pages[4], "cell-text-36-1")[0];
    assert!(attribute(shrunk, "font-size").parse::<f64>().unwrap() < 11.0);

    // Ledger: negative balances and changes in red, rich-text notes, and
    // the framed picture's border.
    let ledger = &pages[5];
    assert_eq!(
        attribute(tspans(ledger, "cell-text-7-5")[0], "fill"),
        "#FF0000"
    );
    assert_eq!(
        attribute(tspans(ledger, "cell-text-2-5")[0], "fill"),
        "#000000"
    );
    let note = tspans(ledger, "cell-text-7-7");
    assert_eq!(note.len(), 2);
    assert_eq!(attribute(note[1], "fill"), "#C00000");
    assert_eq!(
        attribute(element(ledger, "drawing-image-6-1-outline"), "stroke"),
        "#1F4E79"
    );
}
