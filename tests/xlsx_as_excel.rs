//! What Excel's own PDFs show and this converter once drew otherwise: the
//! sizes of cells on paper, the lines around merged cells, gridlines, and
//! shapes.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

#[allow(dead_code)]
mod common;

const NAMESPACES: &str = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

/// The pages of a workbook with one sheet, whose normal font is `font`.
fn convert(font: &str, sheet: &str, drawing: &str) -> (Vec<String>, Vec<String>) {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    let reference = if drawing.is_empty() {
        ""
    } else {
        r#"<drawing r:id="rId1"/>"#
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
                r#"<styleSheet {NAMESPACES}><fonts>{font}</fonts><fills><fill/></fills><borders><border/><border><left style="thin"/><top style="thin"/><bottom style="thin"/></border><border><right style="thin"/><top style="thin"/><bottom style="thin"/></border></borders><cellXfs><xf/><xf borderId="1"/><xf borderId="2"/><xf><alignment wrapText="1" vertical="top"/></xf></cellXfs></styleSheet>"#
            ),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(r#"<worksheet {NAMESPACES}>{sheet}{reference}</worksheet>"#),
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#.to_owned(),
        ),
        (
            "xl/drawings/drawing1.xml",
            format!(
                r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main">{drawing}</xdr:wsDr>"#
            ),
        ),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let pages = report
        .pages
        .iter()
        .map(|page| common::absolute(&fs::read_to_string(output.join(&page.svg)).unwrap()))
        .collect();
    (pages, report.warnings)
}

const MINCHO: &str = r#"<font><sz val="9"/><name val="ＭＳ 明朝"/></font>"#;
const CALIBRI: &str = r#"<font><sz val="11"/><name val="Calibri"/></font>"#;
const PAPER: &str = r#"<pageSetup paperSize="9"/>"#;

fn attribute<'a>(svg: &'a str, id: &str, name: &str) -> &'a str {
    let at = svg
        .find(&format!("id=\"{id}\""))
        .unwrap_or_else(|| panic!("no {id} in {svg}"));
    let rest = &svg[at..at + svg[at..].find('>').unwrap()];
    let marker = format!(" {name}=\"");
    let start = rest
        .find(&marker)
        .unwrap_or_else(|| panic!("no {name}: {rest}"))
        + marker.len();
    rest[start..].split('"').next().unwrap()
}

fn numbers(text: &str) -> Vec<f64> {
    text.split_whitespace()
        .filter_map(|part| part.parse().ok())
        .collect()
}

fn shape(preset: &str, properties: &str) -> String {
    format!(
        r#"<xdr:twoCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>2</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Shape"/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="{preset}"><a:avLst/></a:prstGeom>{properties}</xdr:spPr></xdr:sp></xdr:twoCellAnchor>"#
    )
}

/// 38 dots of 0.12 points to a digit of ＭＳ 明朝 at 9 points, and 90 to a row
/// of 12 points, as measured in PDFs that Excel wrote.
#[test]
fn columns_and_rows_are_as_wide_and_high_as_excel_prints_them() {
    let cells = r#"<sheetFormatPr defaultRowHeight="12"/><cols><col min="1" max="2" width="5" customWidth="1"/></cols><sheetData><row r="1" ht="12"><c r="A1"><v>1</v></c></row><row r="2" ht="24"><c r="B2"><v>2</v></c></row></sheetData>"#;
    let (pages, _) = convert(MINCHO, &format!("{cells}{PAPER}"), "");
    let grid = attribute(&pages[0], "sheet-grid-1", "d");
    assert!(
        grid.starts_with("M 0 0 L 0 32.52 M 22.8 0 L 22.8 32.52 M 45.6 0"),
        "{grid}"
    );
    assert!(grid.contains("M 0 10.8 L 45.6 10.8"), "{grid}");
    // A sheet without a page setup has the sizes of the screen: pixels.
    let (pages, _) = convert(MINCHO, cells, "");
    let grid = attribute(&pages[0], "sheet-grid-1", "d");
    assert!(grid.starts_with("M 0 0 L 0 36 M 22.5 0"), "{grid}");
}

#[test]
fn a_sheet_that_fits_a_page_is_scaled_in_whole_per_cent() {
    let sheet = r#"<sheetPr><pageSetUpPr fitToPage="1"/></sheetPr><cols><col min="1" max="1" width="150" customWidth="1"/></cols><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75"/><pageSetup paperSize="9" fitToHeight="0"/>"#;
    let (pages, _) = convert(CALIBRI, sheet, "");
    // 494.5 points of paper for 846.
    let transform = attribute(&pages[0], "sheet-region-1", "transform");
    assert!(transform.starts_with("matrix(.58 0 0 .58 "), "{transform}");
}

#[test]
fn wrapped_lines_are_as_far_apart_as_those_of_their_font() {
    let sheet = |setup: &str| {
        format!(
            "<sheetData><row r=\"1\" ht=\"60\" customHeight=\"1\"><c r=\"A1\" s=\"3\" t=\"inlineStr\"><is><t>一\n二</t></is></c></row></sheetData>{setup}"
        )
    };
    let pitch = |font: &str, setup: &str| {
        let (pages, _) = convert(font, &sheet(setup), "");
        let y = |id| attribute(&pages[0], id, "y").parse::<f64>().unwrap();
        y("cell-text-1-1-2") - y("cell-text-1-1")
    };
    assert!((pitch(MINCHO, PAPER) - 10.2).abs() < 0.01);
    let meiryo = r#"<font><sz val="9"/><name val="メイリオ"/></font>"#;
    assert!((pitch(meiryo, PAPER) - 15.12).abs() < 0.1);
    assert!((pitch(CALIBRI, "") - 15.0).abs() < 0.01);
}

#[test]
fn gridlines_are_printed_only_when_the_sheet_asks_for_them() {
    let sheet = |setup: &str| {
        let cells = r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData>"#;
        convert(CALIBRI, &format!("{cells}{setup}"), "").0.remove(0)
    };
    let kind = |svg: &str| attribute(svg, "sheet-grid-1", "data-content-kind").to_owned();
    assert_eq!(kind(&sheet("")), "grid");
    assert_eq!(kind(&sheet(PAPER)), "hidden-grid");
    let asked = format!(r#"<printOptions gridLines="1"/>{PAPER}"#);
    assert_eq!(kind(&sheet(&asked)), "grid");
}

/// Excel keeps a line of merged cells with the cell it is on.
#[test]
fn merged_cells_have_the_lines_of_every_cell_on_their_edge() {
    let sheet = |cells: &str| {
        format!(
            r#"<sheetData><row r="1">{cells}</row></sheetData><mergeCells><mergeCell ref="A1:C1"/></mergeCells>{PAPER}"#
        )
    };
    let (pages, _) = convert(
        CALIBRI,
        &sheet(r#"<c r="A1" s="1"><v>1</v></c><c r="B1"/><c r="C1" s="2"/>"#),
        "",
    );
    let svg = &pages[0];
    // Excel prints lines half a point beyond the edges of the cells. The right
    // side is that of C1; B1 has no line above or below.
    assert_eq!(numbers(attribute(svg, "cell-border-1-1-1", "d"))[0], 155.3);
    assert_eq!(
        attribute(svg, "cell-border-1-1-2", "d"),
        "M 0.5 0.5 L 52.1 0.5"
    );
    assert_eq!(
        attribute(svg, "cell-border-1-3-2", "d"),
        "M 103.7 0.5 L 155.3 0.5"
    );
    // A file with the first cell alone has its lines all around.
    let (pages, _) = convert(CALIBRI, &sheet(r#"<c r="A1" s="1"><v>1</v></c>"#), "");
    assert_eq!(
        attribute(&pages[0], "cell-border-1-1-2", "d"),
        "M 0.5 0.5 L 155.3 0.5"
    );
}

/// Office writes the fill and line a shape does not show beside `noFill`.
#[test]
fn a_fill_the_shape_does_not_show_is_not_drawn() {
    let hidden = r#"<a:noFill/><a:ln><a:noFill/></a:ln><a:extLst><a:ext><a14:hiddenFill><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></a14:hiddenFill></a:ext><a:ext><a14:hiddenLine w="9525"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a14:hiddenLine></a:ext></a:extLst>"#;
    let sheet = format!("<sheetData/>{PAPER}");
    let (pages, _) = convert(CALIBRI, &sheet, &shape("rect", hidden));
    assert!(!pages[0].contains("drawing-shape"), "{}", pages[0]);
}

#[test]
fn shapes_and_connectors_have_their_own_outlines() {
    let sheet = format!("<sheetData/>{PAPER}");
    let outline = |preset: &str, line: &str| {
        let (pages, warnings) = convert(CALIBRI, &sheet, &shape(preset, line));
        (pages[0].clone(), warnings)
    };
    let filled = r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#;
    let points = |preset: &str| {
        let (svg, warnings) = outline(preset, filled);
        assert!(warnings.is_empty(), "{warnings:?}");
        numbers(attribute(&svg, "drawing-shape-1-1", "d")).len()
    };
    assert!(points("chevron") > 8);
    assert!(points("flowChartMagneticDisk") > 8);
    let (svg, _) = outline(
        "bentConnector3",
        r#"<a:ln w="9525"><a:solidFill><a:srgbClr val="000000"/></a:solidFill><a:tailEnd type="arrow"/></a:ln>"#,
    );
    // Across, down and across again, with an open arrowhead six points long:
    // Excel draws the ends of thin lines as if they were two points wide.
    let line = attribute(&svg, "drawing-shape-1-1", "d");
    assert!(
        line.contains("51.6 0") && line.contains("51.6 29.04"),
        "{line}"
    );
    let head = attribute(&svg, "drawing-shape-1-1-arrowhead-1", "d");
    assert_eq!(head, "M 96.456 32.54 L 102.456 29.04 L 96.456 25.54");
    let (_, warnings) = outline("notAShape", filled);
    assert!(
        warnings.iter().any(|text| text
            .contains("preset geometry Shape (notAShape) is approximated by its bounding box")),
        "{warnings:?}"
    );
}

/// The cells of an anchor are those a turned shape covers, so its own width is
/// their height.
#[test]
fn a_shape_turned_on_its_side_covers_the_cells_of_its_anchor() {
    let sheet = format!("<sheetData/>{PAPER}");
    let line = r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#;
    let turned = shape("homePlate", line).replace(
        "<a:prstGeom",
        r#"<a:xfrm rot="5400000"><a:off x="0" y="0"/><a:ext cx="365760" cy="1310640"/></a:xfrm><a:prstGeom"#,
    );
    let (pages, _) = convert(CALIBRI, &sheet, &turned);
    let svg = &pages[0];
    // 103.2 by 29.04 points of cells, turned about their middle.
    let points = numbers(attribute(svg, "drawing-shape-1-1", "d"));
    let (left, right) = points
        .iter()
        .step_by(2)
        .fold((f64::MAX, f64::MIN), |(low, high), x| {
            (low.min(*x), high.max(*x))
        });
    assert!(
        (left - 37.08).abs() < 0.01 && (right - 66.12).abs() < 0.01,
        "{points:?}"
    );
    let transform = attribute(svg, "drawing-shape-1-1", "transform");
    assert!(
        transform.starts_with("matrix(0 1 -1 0 66.12 "),
        "{transform}"
    );
}

/// Shapes take the theme's fills, vertical text and shadows, as on a slide,
/// and a shadow is not cut off at the size of the paper.
#[test]
fn shapes_are_drawn_as_on_a_slide() {
    let wide = r#"<sheetPr><pageSetUpPr fitToPage="1"/></sheetPr><cols><col min="1" max="2" width="200" customWidth="1"/></cols><sheetData/>"#;
    let sheet = format!(r#"{wide}<pageSetup paperSize="9" fitToHeight="0"/>"#);
    let look = r#"<a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="FFFFFF"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst><a:lin ang="5400000"/></a:gradFill><a:effectLst><a:outerShdw blurRad="40000" dist="20000" dir="5400000"><a:srgbClr val="000000"><a:alpha val="38000"/></a:srgbClr></a:outerShdw></a:effectLst>"#;
    let text = r#"</xdr:spPr><xdr:txBody><a:bodyPr vert="eaVert"/><a:p><a:r><a:rPr sz="1100"/><a:t>縦書き</a:t></a:r></a:p></xdr:txBody></xdr:sp>"#;
    let drawing = shape("rect", look).replace("</xdr:spPr></xdr:sp>", text);
    let (pages, warnings) = convert(CALIBRI, &sheet, &drawing);
    assert!(warnings.is_empty(), "{warnings:?}");
    let svg = &pages[0];
    assert!(svg.contains("<linearGradient"), "{svg}");
    let filter = &svg[svg.find("<filter").unwrap()..];
    let width = filter.split(" width=\"").nth(1).unwrap();
    let width = width.split('"').next().unwrap().parse::<f64>().unwrap();
    assert!(width > 2256.0, "{width}");
    // One character below the other.
    assert!(!svg.contains(">縦書き<"), "{svg}");
    for character in ["縦", "書", "き"] {
        assert!(svg.contains(character), "{svg}");
    }
}

#[test]
fn shapes_take_the_fill_of_their_group() {
    let shape = r#"<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Head"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="635000" cy="635000"/></a:xfrm><a:prstGeom prst="ellipse"/><a:grpFill/></xdr:spPr></xdr:sp>"#;
    let group = |fill: &str| {
        let drawing = format!(
            r#"<xdr:twoCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="1" name="Person"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="635000" cy="635000"/><a:chOff x="0" y="0"/><a:chExt cx="635000" cy="635000"/></a:xfrm>{fill}</xdr:grpSpPr>{shape}</xdr:grpSp><xdr:clientData/></xdr:twoCellAnchor>"#
        );
        convert(CALIBRI, &format!("<sheetData/>{PAPER}"), &drawing)
            .0
            .remove(0)
    };
    let orange = group(r#"<a:solidFill><a:srgbClr val="EE7700"/></a:solidFill>"#);
    assert_eq!(attribute(&orange, "drawing-shape-1-1", "fill"), "#EE7700");
    for plain in [group("<a:noFill/>"), group("")] {
        assert!(!plain.contains("#EE7700") && !plain.contains("fill=\"#4472C4\""));
    }
}
