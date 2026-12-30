//! Layout of worksheets that generators such as openpyxl write: charts that
//! carry only cell references, sheets fitted to a page width, drawings that
//! run past the last cell, and wrapped text in rows with no stored height.
//!
//! Every workbook here is written by the test itself.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

#[allow(dead_code)]
mod common;

use document_svg::{ConversionReport, ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const WORKSHEET: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet";
const DRAWING: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing";
const CHART: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart";

struct Converted {
    report: ConversionReport,
    pages: Vec<String>,
}

/// Convert a workbook whose sheets are given as `(name, worksheet XML)`,
/// plus any other parts.
fn convert(sheets: &[(&str, &str)], parts: &[(&str, &str)]) -> Converted {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let workbook = format!(
        r#"<workbook xmlns:r="r"><sheets>{}</sheets></workbook>"#,
        sheets
            .iter()
            .enumerate()
            .map(|(index, (name, _))| format!(
                r#"<sheet name="{name}" sheetId="{}" r:id="rId{}"/>"#,
                index + 1,
                index + 1
            ))
            .collect::<String>()
    );
    let relationships = format!(
        "<Relationships>{}</Relationships>",
        (1..=sheets.len())
            .map(|index| format!(
                r#"<Relationship Id="rId{index}" Type="{WORKSHEET}" Target="worksheets/sheet{index}.xml"/>"#
            ))
            .collect::<String>()
    );
    let mut entries = vec![
        ("xl/workbook.xml".to_string(), workbook),
        ("xl/_rels/workbook.xml.rels".to_string(), relationships),
    ];
    for (index, (_, xml)) in sheets.iter().enumerate() {
        entries.push((
            format!("xl/worksheets/sheet{}.xml", index + 1),
            (*xml).into(),
        ));
    }
    for (name, xml) in parts {
        entries.push(((*name).into(), (*xml).into()));
    }
    make_zip(&input, &entries);
    let output = temporary.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let pages = (1..=report.page_count)
        .map(|number| fs::read_to_string(output.join(format!("page-{number:04}.svg"))).unwrap())
        .collect();
    Converted { report, pages }
}

fn make_zip(path: &Path, entries: &[(String, String)]) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    for (name, content) in entries {
        zip.start_file(name.as_str(), SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

/// The opening tag of the element with this id.
fn element<'a>(svg: &'a str, id: &str) -> &'a str {
    let marker = format!("id=\"{id}\"");
    let at = svg
        .find(&marker)
        .unwrap_or_else(|| panic!("no element {id}"));
    let start = svg[..at].rfind('<').unwrap();
    let end = at + svg[at..].find('>').unwrap();
    &svg[start..=end]
}

fn number(element: &str, name: &str) -> f64 {
    let marker = format!(" {name}=\"");
    let start = element.find(&marker).unwrap() + marker.len();
    let end = start + element[start..].find('"').unwrap();
    element[start..end].parse().unwrap()
}

/// The text of every `<tspan>` in an element's subtree, joined.
fn text_of(svg: &str, id: &str) -> String {
    let marker = format!("id=\"{id}\"");
    let at = svg.find(&marker).unwrap();
    let end = at + svg[at..].find("</text>").unwrap();
    let mut text = String::new();
    let mut rest = &svg[at..end];
    while let Some(start) = rest.find("<tspan") {
        let open = start + rest[start..].find('>').unwrap() + 1;
        let close = open + rest[open..].find("</tspan>").unwrap();
        text.push_str(&rest[open..close]);
        rest = &rest[close..];
    }
    text
}

fn drawing_relationships(chart: bool) -> String {
    let target = if chart {
        format!(r#"<Relationship Id="rId1" Type="{CHART}" Target="../charts/chart1.xml"/>"#)
    } else {
        String::new()
    };
    format!("<Relationships>{target}</Relationships>")
}

fn chart_anchor(from_row: usize, to_row: usize) -> String {
    format!(
        r#"<xdr:wsDr xmlns:xdr="xdr" xmlns:a="a" xmlns:r="r" xmlns:c="c"><xdr:twoCellAnchor><xdr:from><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{from_row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>9</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{to_row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Sales"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic><a:graphicData uri="c"><c:chart r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#
    )
}

/// A column chart as openpyxl writes it: formulas, no cached values.
fn uncached_chart(sheet: &str) -> String {
    format!(
        r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/><c:ser><c:idx val="0"/><c:order val="0"/><c:tx><c:strRef><c:f>'{sheet}'!B1</c:f></c:strRef></c:tx><c:cat><c:numRef><c:f>'{sheet}'!$A$2:$A$5</c:f></c:numRef></c:cat><c:val><c:numRef><c:f>'{sheet}'!$B$2:$B$5</c:f></c:numRef></c:val></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:delete val="0"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:delete val="0"/><c:crossAx val="1"/></c:valAx></c:plotArea><c:legend><c:legendPos val="r"/></c:legend><c:plotVisOnly val="1"/></c:chart></c:chartSpace>"#
    )
}

const SALES_ROWS: &str = r#"<row r="1"><c r="A1" t="inlineStr"><is><t>Region</t></is></c><c r="B1" t="inlineStr"><is><t>Revenue</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>North</t></is></c><c r="B2"><v>40</v></c></row><row r="3" hidden="1"><c r="A3" t="inlineStr"><is><t>Retired</t></is></c><c r="B3"><v>999</v></c></row><row r="4"><c r="A4" t="inlineStr"><is><t>South</t></is></c><c r="B4"><v>20</v></c></row><row r="5"><c r="A5" t="inlineStr"><is><t>East</t></is></c><c r="B5"><v>10</v></c></row>"#;

#[test]
fn reads_a_chart_without_cached_values_from_its_cells() {
    let sheet = format!(
        r#"<worksheet xmlns:r="r"><sheetData>{SALES_ROWS}</sheetData><drawing r:id="rId1"/></worksheet>"#
    );
    let converted = convert(
        &[("Data", &sheet)],
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                &format!(
                    r#"<Relationships><Relationship Id="rId1" Type="{DRAWING}" Target="../drawings/drawing1.xml"/></Relationships>"#
                ),
            ),
            ("xl/drawings/drawing1.xml", &chart_anchor(1, 15)),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                &drawing_relationships(true),
            ),
            ("xl/charts/chart1.xml", &uncached_chart("Data")),
        ],
    );
    let svg = &converted.pages[0];
    // Row 3 is hidden and the chart plots visible cells only, so it has three
    // bars, not four, and the 999 does not set the scale.
    assert!(svg.contains("id=\"drawing-chart-1-1-bar-0-2\""));
    assert!(!svg.contains("id=\"drawing-chart-1-1-bar-0-3\""));
    assert_eq!(text_of(svg, "drawing-chart-1-1-category-0"), "North");
    assert_eq!(text_of(svg, "drawing-chart-1-1-category-1"), "South");
    assert_eq!(text_of(svg, "drawing-chart-1-1-legend-label-0"), "Revenue");
    let bar = |index: usize| {
        let tag = common::absolute(element(svg, &format!("drawing-chart-1-1-bar-0-{index}")));
        let d = tag
            .split(" d=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        // "M x top L x2 top L x2 bottom L x bottom Z": the bar's height is
        // between the two ys.
        let numbers = d
            .split_whitespace()
            .filter_map(|part| part.parse::<f64>().ok())
            .collect::<Vec<_>>();
        assert_eq!(numbers.len(), 8, "{d}");
        let (top, bottom) = (numbers[1], numbers[5]);
        (bottom - top).abs()
    };
    let (north, south) = (bar(0), bar(1));
    assert!(
        (north / south - 2.0).abs() < 0.01,
        "North (40) should be twice South (20): {north} vs {south}"
    );
}

#[test]
fn reads_a_chart_sheet_series_from_another_sheet() {
    let data = format!(r#"<worksheet><sheetData>{SALES_ROWS}</sheetData></worksheet>"#);
    let chart_sheet = r#"<worksheet xmlns:r="r"><sheetData/><drawing r:id="rId1"/></worksheet>"#;
    let converted = convert(
        &[("Data", &data), ("Summary", chart_sheet)],
        &[
            (
                "xl/worksheets/_rels/sheet2.xml.rels",
                &format!(
                    r#"<Relationships><Relationship Id="rId1" Type="{DRAWING}" Target="../drawings/drawing1.xml"/></Relationships>"#
                ),
            ),
            ("xl/drawings/drawing1.xml", &chart_anchor(0, 14)),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                &drawing_relationships(true),
            ),
            ("xl/charts/chart1.xml", &uncached_chart("Data")),
        ],
    );
    let svg = &converted.pages[1];
    // Hidden rows of another sheet are not known here, so all four rows show.
    assert!(svg.contains("id=\"drawing-chart-2-1-bar-0-3\""));
    assert_eq!(text_of(svg, "drawing-chart-2-1-category-3"), "East");
    assert_eq!(text_of(svg, "drawing-chart-2-1-legend-label-0"), "Revenue");
}

fn long_sheet(page_setup: &str) -> String {
    let rows = (1..=200)
        .map(|row| {
            format!(r#"<row r="{row}"><c r="A{row}" t="inlineStr"><is><t>row {row}</t></is></c><c r="L{row}"><v>{row}</v></c></row>"#)
        })
        .collect::<String>();
    format!(
        r#"<worksheet><sheetPr><pageSetUpPr fitToPage="1"/></sheetPr><cols><col min="1" max="12" width="20" customWidth="1"/></cols><sheetData>{rows}</sheetData><pageMargins left="0.5" right="0.5" top="0.5" bottom="0.5" header="0.3" footer="0.3"/>{page_setup}</worksheet>"#
    )
}

fn region_scale(svg: &str) -> f64 {
    let tag = element(svg, "sheet-region-1")
        .replace("sheet-region-1", "")
        .to_string();
    // The writer spells an unscaled region `translate(x y)` rather than
    // `matrix(1 0 0 1 x y)`.
    match tag.split("matrix(").nth(1) {
        Some(matrix) => matrix.split_whitespace().next().unwrap().parse().unwrap(),
        None => {
            assert!(tag.contains(" transform=\"translate("), "{tag}");
            1.0
        }
    }
}

#[test]
fn fits_a_sheet_to_one_page_wide_and_as_many_tall_as_it_needs() {
    let converted = convert(
        &[(
            "Long",
            &long_sheet(
                r#"<pageSetup paperSize="9" orientation="portrait" fitToWidth="1" fitToHeight="0"/>"#,
            ),
        )],
        &[],
    );
    // Twelve 20-character columns are 1354 points wide on paper; A4 portrait
    // has 523 points between the margins, so the sheet prints at 38 %.
    // 200 rows are about 1100 points tall at that scale, so they need two
    // pages of 770 points, not one page cut off at the bottom.
    assert_eq!(
        converted.report.page_count, 2,
        "{:?}",
        converted.report.warnings
    );
    let first = &converted.pages[0];
    let scale = region_scale(first);
    assert!((0.38..0.39).contains(&scale), "scale {scale}");
    assert!(first.contains(">row 1</tspan>"));
    assert!(!first.contains(">row 200</tspan>"));
    assert!(converted.pages[1].contains(">row 200</tspan>"));
    // Both pages are drawn at the same scale.
    let second_scale = {
        let svg = &converted.pages[1];
        let tag = element(svg, "sheet-region-2");
        let matrix = tag.split("matrix(").nth(1).unwrap();
        matrix
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<f64>()
            .unwrap()
    };
    assert!((scale - second_scale).abs() < 1e-9);
}

#[test]
fn fit_to_page_without_page_counts_means_one_page() {
    let converted = convert(
        &[(
            "Long",
            &long_sheet(r#"<pageSetup paperSize="9" orientation="portrait"/>"#),
        )],
        &[],
    );
    assert_eq!(converted.report.page_count, 1);
}

#[test]
fn page_counts_are_ignored_when_fit_to_page_is_turned_off() {
    // LibreOffice saves every sheet with `fitToWidth="1" fitToHeight="1"`
    // next to `fitToPage="false"`; Excel prints such a sheet at 100 %.
    let sheet = long_sheet(
        r#"<pageSetup paperSize="9" orientation="portrait" scale="100" fitToWidth="1" fitToHeight="1"/>"#,
    )
    .replace(r#"fitToPage="1""#, r#"fitToPage="false""#);
    let converted = convert(&[("Long", &sheet)], &[]);
    assert!(
        converted.report.page_count > 1,
        "{:?}",
        converted.report.warnings
    );
    assert_eq!(region_scale(&converted.pages[0]), 1.0);
}

#[test]
fn fitting_to_a_page_never_enlarges_a_small_sheet() {
    let sheet = r#"<worksheet><sheetPr><pageSetUpPr fitToPage="1"/></sheetPr><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Small</t></is></c></row></sheetData><pageMargins left="0.5" right="0.5" top="0.5" bottom="0.5" header="0.3" footer="0.3"/><pageSetup paperSize="9" fitToWidth="1" fitToHeight="1"/></worksheet>"#;
    let converted = convert(&[("Small", sheet)], &[]);
    assert_eq!(region_scale(&converted.pages[0]), 1.0);
}

#[test]
fn a_one_cell_anchored_shape_below_the_data_extends_the_page_and_is_clipped_at_breaks() {
    // A 2 x 4 inch box anchored at row 30 by its top-left corner only. The
    // page must reach its bottom edge, around row 49, even though no cell goes
    // past row 1.
    let sheet = r#"<worksheet xmlns:r="r"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Top</t></is></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#;
    let drawing = r#"<xdr:wsDr xmlns:xdr="xdr" xmlns:a="a" xmlns:r="r"><xdr:oneCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>29</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1828800" cy="3657600"/><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Tall"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="4472C4"/></a:solidFill></xdr:spPr></xdr:sp><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#;
    let converted = convert(
        &[("Pictures", sheet)],
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                &format!(
                    r#"<Relationships><Relationship Id="rId1" Type="{DRAWING}" Target="../drawings/drawing1.xml"/></Relationships>"#
                ),
            ),
            ("xl/drawings/drawing1.xml", drawing),
        ],
    );
    let svg = &converted.pages[0];
    // 29 rows of 15 points above the picture, then 288 points of picture.
    let height = svg
        .split("height=\"")
        .nth(1)
        .unwrap()
        .split("pt\"")
        .next()
        .unwrap()
        .parse::<f64>()
        .unwrap();
    assert!(height >= 29.0 * 15.0 + 288.0, "page height {height}");
    // Drawings sit in one group clipped to the page's cells; the clip is on
    // the group itself.
    assert!(
        element(svg, "sheet-drawings-group-1").contains(" clip-path=\"url(#sheet-drawings-1)\""),
        "a clipped drawing group"
    );
}

#[test]
fn wraps_text_and_grows_rows_that_store_no_height() {
    let styles = r#"<styleSheet><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills><borders count="1"><border/></borders><cellXfs count="3"><xf fontId="0" fillId="0" borderId="0"/><xf fontId="0" fillId="0" borderId="0" applyAlignment="1"><alignment wrapText="1"/></xf><xf fontId="0" fillId="0" borderId="0" applyAlignment="1"><alignment wrapText="1" vertical="top"/></xf></cellXfs></styleSheet>"#;
    let sheet = r#"<worksheet><cols><col min="1" max="1" width="20" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" s="1" t="inlineStr"><is><t>Office supplies and printer toner for the north office</t></is></c><c r="B1" t="inlineStr"><is><t>Ops</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Next</t></is></c></row><row r="3" ht="60" customHeight="1"><c r="A3" s="2" t="inlineStr"><is><t>Pinned to the top of a tall row</t></is></c></row></sheetData></worksheet>"#;
    let converted = convert(&[("Ledger", sheet)], &[("xl/styles.xml", styles)]);
    let svg = &converted.pages[0];
    // The 20-character column holds the description on three lines.
    let lines = [
        text_of(svg, "cell-text-1-1"),
        text_of(svg, "cell-text-1-1-2"),
        text_of(svg, "cell-text-1-1-3"),
    ];
    assert_eq!(
        lines.join(" "),
        "Office supplies and printer toner for the north office"
    );
    assert!(!svg.contains("id=\"cell-text-1-1-4\""));
    let first = number(element(svg, "cell-text-1-1"), "y");
    let second = number(element(svg, "cell-text-1-1-2"), "y");
    // Excel's lines of Calibri 11 are 20 pixels apart.
    assert!((second - first - 15.0).abs() < 0.01);
    // Row 1 grew to three lines, so row 2 starts below them rather than at
    // 15 points.
    let next = number(element(svg, "cell-text-2-1"), "y");
    assert!(next > 3.0 * 11.0 * 1.3, "row 2 text at {next}");
    // A cell beside the wrapped one sits at the bottom of the grown row, as
    // Excel's default vertical alignment puts it.
    let ops = number(element(svg, "cell-text-1-2"), "y");
    assert!((ops - number(element(svg, "cell-text-1-1-3"), "y")).abs() < 0.01);
    // A top-aligned cell in a 60-point row starts at the top.
    let pinned = number(element(svg, "cell-text-3-1"), "y");
    let row_top = next + 15.0 - (11.0 * 1.3 + 11.0 * 0.72) / 2.0 - (15.0 - 11.0 * 1.3);
    assert!(
        pinned - row_top < 15.0,
        "top-aligned text at {pinned}, row at {row_top}"
    );
}

#[test]
fn an_explicit_empty_string_is_a_cached_formula_result() {
    // The stored result wins even if re-evaluation could produce a value.
    // B1 reads A1 before the evaluator has seen the rest of the row.
    let sheet = r#"<worksheet><sheetData><row r="1">
        <c r="A1" t="str"><f>1+2</f><v/></c>
        <c r="B1"><f>IF(A1="",7,8)</f></c>
        <c r="C1" t="str"><f>UNKNOWN(1)</f><v></v></c>
        <c r="D1" t="str"><f>UNKNOWN(1)</f><v/></c>
        <c r="E1" t="str"><f>UNKNOWN(1)</f><v>saved</v></c>
        <c r="F1" t="e"><f>UNKNOWN(1)</f><v>#NAME?</v></c>
        <c r="G1"><f>1+2</f><v>0</v></c>
    </row></sheetData></worksheet>"#;
    let converted = convert(&[("Form", sheet)], &[]);
    assert!(
        converted.report.warnings.is_empty(),
        "{:?}",
        converted.report.warnings
    );
    let svg = &converted.pages[0];
    for col in [1, 3, 4] {
        assert!(!svg.contains(&format!("id=\"cell-text-1-{col}\"")));
    }
    assert_eq!(text_of(svg, "cell-text-1-2"), "7");
    assert_eq!(text_of(svg, "cell-text-1-5"), "saved");
    assert_eq!(text_of(svg, "cell-text-1-6"), "#NAME?");
    assert_eq!(text_of(svg, "cell-text-1-7"), "0");
}

#[test]
fn absent_string_results_and_empty_numeric_placeholders_still_use_the_evaluator() {
    let sheet = r#"<worksheet><sheetData><row r="1">
        <c r="A1" t="str"><f>1+2</f></c>
        <c r="B1"><f>2+3</f><v/></c>
        <c r="C1" t="n"><f>3+4</f><v></v></c>
        <c r="D1" t="str"><f>UNKNOWN(1)</f></c>
        <c r="E1"><f>UNKNOWN(1)</f><v/></c>
    </row></sheetData></worksheet>"#;
    let converted = convert(&[("Form", sheet)], &[]);
    let svg = &converted.pages[0];
    assert_eq!(text_of(svg, "cell-text-1-1"), "3");
    assert_eq!(text_of(svg, "cell-text-1-2"), "5");
    assert_eq!(text_of(svg, "cell-text-1-3"), "7");
    assert!(
        converted
            .report
            .warnings
            .iter()
            .any(|s| s.contains("without cached values") && s.ends_with("D1, E1")),
        "{:?}",
        converted.report.warnings
    );
}

#[test]
fn right_to_left_views_warn_once_per_affected_page_without_reversing_text() {
    let worksheet = |views: &str| {
        format!(
            r#"<worksheet><sheetViews>{views}</sheetViews>
            <cols><col min="1" max="1" width="16"/><col min="2" max="2" width="24"/></cols>
            <sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>אבג</t></is></c>
            <c r="B1" t="inlineStr"><is><t>USD 12</t></is></c></row></sheetData>
            <mergeCells count="1"><mergeCell ref="B1:C1"/></mergeCells></worksheet>"#
        )
    };
    let nested = worksheet(
        r#"<sheetView workbookViewId="0" showGridLines="0" rightToLeft="true"><selection activeCell="A1"/></sheetView>"#,
    );
    let repeated = worksheet(
        r#"<sheetView workbookViewId="0" rightToLeft="1"/><sheetView workbookViewId="1" rightToLeft="1"/>"#,
    );
    let ltr = worksheet(r#"<sheetView workbookViewId="0" rightToLeft="0"/>"#);
    let default = worksheet(r#"<sheetView workbookViewId="0"/>"#);
    let converted = convert(
        &[
            ("Nested", &nested),
            ("LTR", &ltr),
            ("Repeated", &repeated),
            ("Default", &default),
        ],
        &[],
    );
    assert_eq!(converted.report.page_count, 4);
    for (index, page) in converted.report.pages.iter().enumerate() {
        assert_eq!(
            page.warnings
                .iter()
                .filter(|s| s.contains("sheetView rightToLeft"))
                .count(),
            usize::from(index == 0 || index == 2),
            "{page:?}"
        );
        assert_eq!(text_of(&converted.pages[index], "cell-text-1-1"), "אבג");
        assert_eq!(text_of(&converted.pages[index], "cell-text-1-2"), "USD 12");
    }
}
