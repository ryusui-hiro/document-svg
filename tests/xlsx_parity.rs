//! What a worksheet shows beyond its cell values: icon sets, sparklines,
//! rotated and stacked text, and the drawings on a chart sheet.
//!
//! Every workbook here is written by the test itself.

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

/// A sheet of the test workbook: a worksheet or a chart sheet.
enum Part<'a> {
    Worksheet(&'a str, &'a str),
    ChartSheet(&'a str, &'a str),
}

/// Convert a workbook made of these sheets plus any other parts, and return
/// each page's SVG.
fn convert(sheets: &[Part], parts: &[(&str, String)]) -> Vec<String> {
    convert_with_warnings(sheets, parts).0
}

fn convert_with_warnings(sheets: &[Part], parts: &[(&str, String)]) -> (Vec<String>, Vec<String>) {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let mut listed = String::new();
    let mut relationships = String::new();
    let mut entries = Vec::new();
    for (index, sheet) in sheets.iter().enumerate() {
        let number = index + 1;
        let (name, kind, part, xml) = match sheet {
            Part::Worksheet(name, xml) => (name, "worksheet", "worksheets", xml),
            Part::ChartSheet(name, xml) => (name, "chartsheet", "chartsheets", xml),
        };
        listed.push_str(&format!(
            r#"<sheet name="{name}" sheetId="{number}" r:id="rId{number}"/>"#
        ));
        relationships.push_str(&format!(
            r#"<Relationship Id="rId{number}" Type="{RELATIONSHIPS}/{kind}" Target="{part}/sheet{number}.xml"/>"#
        ));
        entries.push((format!("xl/{part}/sheet{number}.xml"), (*xml).to_string()));
    }
    entries.push((
        "xl/workbook.xml".into(),
        format!(r#"<workbook xmlns:r="r"><sheets>{listed}</sheets></workbook>"#),
    ));
    entries.push((
        "xl/_rels/workbook.xml.rels".into(),
        format!("<Relationships>{relationships}</Relationships>"),
    ));
    for (name, xml) in parts {
        entries.push(((*name).into(), xml.clone()));
    }
    make_zip(&input, &entries);
    let output = temporary.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let pages = (1..=report.page_count)
        .map(|number| fs::read_to_string(output.join(format!("page-{number:04}.svg"))).unwrap())
        .collect();
    (pages, report.warnings)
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

fn attribute<'a>(element: &'a str, name: &str) -> &'a str {
    let marker = format!(" {name}=\"");
    let start = element
        .find(&marker)
        .unwrap_or_else(|| panic!("no {name} in {element}"))
        + marker.len();
    let end = start + element[start..].find('"').unwrap();
    &element[start..end]
}

fn number(element: &str, name: &str) -> f64 {
    attribute(element, name).parse().unwrap()
}

/// The text of every `<tspan>` in an element's subtree, joined.
/// The numbers of an element's path data spelled out absolute,
/// `M x y L x y ... Z`, in order.
fn path_numbers(element: &str) -> Vec<f64> {
    attribute(&common::absolute(element), "d")
        .split(' ')
        .filter_map(|part| part.parse().ok())
        .collect()
}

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

fn numbers_in_column(column: char, values: &[f64]) -> String {
    values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let row = index + 1;
            format!(r#"<row r="{row}"><c r="{column}{row}"><v>{value}</v></c></row>"#)
        })
        .collect()
}

#[test]
fn draws_icon_sets_by_band_and_hides_the_value_when_asked() {
    let rows = (1..=9)
        .map(|row| {
            format!(r#"<row r="{row}"><c r="A{row}"><v>{row}</v></c><c r="B{row}"><v>{row}</v></c></row>"#)
        })
        .collect::<String>();
    let percent = r#"<cfvo type="percent" val="0"/><cfvo type="percent" val="33"/><cfvo type="percent" val="67"/>"#;
    let sheet = format!(
        r#"<worksheet><sheetData>{rows}</sheetData><conditionalFormatting sqref="A1:A9"><cfRule type="iconSet" priority="1"><iconSet iconSet="3Arrows">{percent}</iconSet></cfRule></conditionalFormatting><conditionalFormatting sqref="B1:B9"><cfRule type="iconSet" priority="2"><iconSet iconSet="3TrafficLights1" showValue="0">{percent}</iconSet></cfRule></conditionalFormatting></worksheet>"#
    );
    let pages = convert(&[Part::Worksheet("Scores", &sheet)], &[]);
    let svg = &pages[0];
    // The lowest third gets the red down arrow, the top third the green up
    // arrow, and the values stay beside them.
    let low = element(svg, "cell-icon-1-1-arrow");
    let high = element(svg, "cell-icon-9-1-arrow");
    assert_eq!(attribute(low, "fill"), "#D6403A");
    assert_eq!(attribute(high, "fill"), "#2E9E4F");
    assert_eq!(
        attribute(element(svg, "cell-icon-5-1-arrow"), "fill"),
        "#F2B90F"
    );
    assert_eq!(text_of(svg, "cell-text-1-1"), "1");
    // Traffic lights with showValue="0" draw the light and not the number.
    assert_eq!(
        attribute(element(svg, "cell-icon-9-2-circle"), "fill"),
        "#2E9E4F"
    );
    assert!(!svg.contains("id=\"cell-text-9-2\""));
    assert!(
        !svg.contains("does not draw iconSet"),
        "icon set was warned about"
    );
}

const SPARKLINE_EXTENSION: &str = "{05C60535-1F16-4fd2-B633-F4F36F0B64E0}";

#[test]
fn draws_line_and_column_sparklines_from_this_sheet_and_another() {
    let data = format!(
        "<worksheet><sheetData>{}</sheetData></worksheet>",
        numbers_in_column('A', &[3.0, -2.0, 5.0, 1.0])
    );
    let trend = format!(
        r#"<worksheet><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1"><v>4</v></c><c r="C1"><v>2</v></c><c r="D1"><v>6</v></c></row></sheetData><extLst><ext uri="{SPARKLINE_EXTENSION}"><x14:sparklineGroups xmlns:x14="x14" xmlns:xm="xm"><x14:sparklineGroup markers="1" high="1"><x14:colorSeries rgb="FF376092"/><x14:colorMarkers rgb="FF000000"/><x14:colorHigh rgb="FF00B050"/><x14:sparklines><x14:sparkline><xm:f>Trend!A1:D1</xm:f><xm:sqref>E1</xm:sqref></x14:sparkline></x14:sparklines></x14:sparklineGroup><x14:sparklineGroup type="column" negative="1"><x14:colorSeries rgb="FF376092"/><x14:colorNegative rgb="FFD00000"/><x14:sparklines><x14:sparkline><xm:f>Data!A1:A4</xm:f><xm:sqref>E2</xm:sqref></x14:sparkline></x14:sparklines></x14:sparklineGroup></x14:sparklineGroups></ext></extLst></worksheet>"#
    );
    let pages = convert(
        &[
            Part::Worksheet("Trend", &trend),
            Part::Worksheet("Data", &data),
        ],
        &[],
    );
    let svg = &pages[0];
    // The line runs through four points, and the highest one is picked out
    // in the high-point colour over the markers' black.
    let line = common::absolute(element(svg, "sparkline-1-1-1-line"));
    let line = attribute(&line, "d");
    assert_eq!(line.matches(" L ").count(), 3, "{line}");
    assert_eq!(
        attribute(element(svg, "sparkline-1-1-1-marker-3"), "fill"),
        "#00B050"
    );
    assert_eq!(
        attribute(element(svg, "sparkline-1-1-1-marker-0"), "fill"),
        "#000000"
    );
    // The column sparkline reads its values from the Data sheet; the negative
    // one is red and hangs below the zero line the positive ones stand on.
    let positive = path_numbers(element(svg, "sparkline-1-2-1-bar-0"));
    let negative_bar = element(svg, "sparkline-1-2-1-bar-1");
    assert_eq!(attribute(negative_bar, "fill"), "#D00000");
    assert_eq!(
        attribute(element(svg, "sparkline-1-2-1-bar-2"), "fill"),
        "#376092"
    );
    // "M x top L right top L right bottom L x bottom Z".
    let bottom = |d: &[f64]| d[5];
    let top = |d: &[f64]| d[1];
    let negative = path_numbers(negative_bar);
    assert!(
        (bottom(&positive) - top(&negative)).abs() < 0.01,
        "{positive:?} / {negative:?}"
    );
    // Both sparklines sit in column E: past the four data columns.
    // `line` is spelled out absolute: "M x y L ...".
    let x = |d: &str| -> f64 { d.split(' ').nth(1).unwrap().parse().unwrap() };
    assert!(x(line) > 4.0 * 40.0, "{line}");
}

#[test]
fn rotates_and_stacks_cell_text_and_grows_the_row_to_hold_it() {
    let styles = r#"<styleSheet><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills><borders count="1"><border/></borders><cellXfs count="5"><xf fontId="0" fillId="0" borderId="0"/><xf fontId="0" fillId="0" borderId="0" applyAlignment="1"><alignment textRotation="90" horizontal="center" vertical="center"/></xf><xf fontId="0" fillId="0" borderId="0" applyAlignment="1"><alignment textRotation="255" horizontal="center"/></xf><xf fontId="0" fillId="0" borderId="0" applyAlignment="1"><alignment textRotation="45"/></xf><xf fontId="0" fillId="0" borderId="0" applyAlignment="1"><alignment textRotation="180"/></xf></cellXfs></styleSheet>"#;
    let sheet = r#"<worksheet><sheetData><row r="1"><c r="A1" s="1" t="inlineStr"><is><t>Vertical text</t></is></c><c r="B1" s="2" t="inlineStr"><is><t>Tall</t></is></c><c r="C1" s="3" t="inlineStr"><is><t>Slanted</t></is></c><c r="D1" s="4" t="inlineStr"><is><t>Down</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Below</t></is></c></row></sheetData></worksheet>"#;
    let pages = convert(
        &[Part::Worksheet("Layout", sheet)],
        &[("xl/styles.xml", styles.to_string())],
    );
    let svg = &pages[0];
    // 90 turns the text a quarter counter-clockwise, 45 an eighth, and 180
    // (Excel's -90) a quarter clockwise.
    let transform = |id: &str| attribute(element(svg, id), "transform").to_string();
    // The linear part `a b c d` of a `matrix(a b c d e f)`; the writer may
    // leave out a number's leading zero (`.70710678`).
    let rotation = |id: &str| -> Vec<f64> {
        let transform = transform(id);
        transform
            .strip_prefix("matrix(")
            .unwrap_or_else(|| panic!("{id}: {transform}"))
            .split(' ')
            .take(4)
            .map(|value| value.parse().unwrap())
            .collect()
    };
    assert_eq!(
        rotation("cell-text-1-1"),
        [0.0, -1.0, 1.0, 0.0],
        "{}",
        transform("cell-text-1-1")
    );
    // cos 45° and sin 45°, written to eight decimals: 0.70710678.
    let eighth = (std::f64::consts::FRAC_1_SQRT_2 * 1e8).round() / 1e8;
    assert_eq!(rotation("cell-text-1-3"), [eighth, -eighth, eighth, eighth]);
    assert_eq!(rotation("cell-text-1-4"), [0.0, 1.0, -1.0, 0.0]);
    assert_eq!(text_of(svg, "cell-text-1-1"), "Vertical text");
    // 255 stacks the letters one above another, unrotated.
    let letters = [
        "cell-text-1-2",
        "cell-text-1-2-2",
        "cell-text-1-2-3",
        "cell-text-1-2-4",
    ]
    .map(|id| text_of(svg, id));
    assert_eq!(letters.concat(), "Tall");
    assert!(!svg.contains("id=\"cell-text-1-2-5\""));
    // Unrotated: the identity transform is not written, and the text sits
    // directly on the page, under no transformed group.
    assert!(!element(svg, "cell-text-1-2").contains(" transform="));
    let at = svg.find("id=\"cell-text-1-2\"").unwrap();
    assert!(!svg[..at].contains("<g transform") && !svg[..at].contains("<g id=\"sheet-region"));
    let first = number(element(svg, "cell-text-1-2"), "y");
    let last = number(element(svg, "cell-text-1-2-4"), "y");
    assert!(
        last - first > 3.0 * 11.0,
        "stacked letters from {first} to {last}"
    );
    // Row 1 stores no height, so it grows to hold the stacked letters, and
    // row 2 starts below them.
    let below = number(element(svg, "cell-text-2-1"), "y");
    assert!(
        below > last + 11.0,
        "row 2 text at {below}, row 1 ends near {last}"
    );
    // Rotated text is clipped to its own cell.
    let at = svg.find("id=\"cell-text-1-1\"").unwrap();
    let start = svg[..at].rfind('<').unwrap();
    assert!(
        svg[..start]
            .trim_end()
            .ends_with("<g clip-path=\"url(#cell-clip-1-1)\">")
    );
}

/// A column chart that reads its four values from the Data sheet.
fn data_chart() -> String {
    r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/><c:val><c:numRef><c:f>Data!$A$1:$A$4</c:f></c:numRef></c:val></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:crossAx val="1"/></c:valAx></c:plotArea><c:plotVisOnly val="1"/></c:chart></c:chartSpace>"#.into()
}

/// A chart sheet's drawing: the chart in an absolute anchor of the given
/// extent, and a note shape drawn on it.
fn chart_sheet_drawing(chart_extent: (u64, u64), note: [u64; 4]) -> String {
    let (cx, cy) = chart_extent;
    let [x, y, width, height] = note;
    format!(
        r#"<xdr:wsDr xmlns:xdr="xdr" xmlns:a="a" xmlns:r="r" xmlns:c="c"><xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="{cx}" cy="{cy}"/><xdr:graphicFrame><xdr:nvGraphicFramePr><xdr:cNvPr id="1" name="Chart 1"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic><a:graphicData uri="c"><c:chart r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:absoluteAnchor><xdr:absoluteAnchor><xdr:pos x="{x}" y="{y}"/><xdr:ext cx="{width}" cy="{height}"/><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Chart note"/><xdr:cNvSpPr txBox="1"/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="DDEBF7"/></a:solidFill></xdr:spPr><xdr:txBody><a:bodyPr/><a:p><a:r><a:t>Note</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:absoluteAnchor></xdr:wsDr>"#
    )
}

fn chart_sheet_pages(drawing: String) -> Vec<String> {
    let data = format!(
        "<worksheet><sheetData>{}</sheetData></worksheet>",
        numbers_in_column('A', &[2.0, 4.0, 3.0, 5.0])
    );
    let chart_sheet = r#"<chartsheet xmlns:r="r"><drawing r:id="rId1"/></chartsheet>"#;
    convert(
        &[
            Part::Worksheet("Data", &data),
            Part::ChartSheet("Chart", chart_sheet),
        ],
        &[
            (
                "xl/chartsheets/_rels/sheet2.xml.rels",
                format!(
                    r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
                ),
            ),
            ("xl/drawings/drawing1.xml", drawing),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                format!(
                    r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/chart" Target="../charts/chart1.xml"/></Relationships>"#
                ),
            ),
            ("xl/charts/chart1.xml", data_chart()),
        ],
    )
}

/// The `[x, y, width, height]` of the rectangle path of `element`, drawn
/// as `M x y L right y L right bottom L x bottom Z`.
fn path_rectangle(element: &str) -> [f64; 4] {
    let numbers = path_numbers(element);
    assert_eq!(numbers.len(), 8, "{element}");
    let (x, y, right, bottom) = (numbers[0], numbers[1], numbers[2], numbers[5]);
    [x, y, right - x, bottom - y]
}

#[test]
fn a_chart_sheet_chart_with_no_extent_fills_the_page_and_its_shapes_keep_their_size() {
    // openpyxl writes the chart with a zero extent. 50 by 30 points in, 200
    // by 40 points large.
    let pages = chart_sheet_pages(chart_sheet_drawing(
        (0, 0),
        [635_000, 381_000, 2_540_000, 508_000],
    ));
    let svg = &pages[1];
    // A new chart sheet prints landscape on Letter with 0.7 by 0.75 inch
    // margins: the note keeps its own size from the printable corner.
    let note = path_rectangle(element(svg, "chart-sheet-2-2"));
    for (actual, expected) in note.iter().zip([100.4, 84.0, 200.0, 40.0]) {
        assert!((actual - expected).abs() < 0.01, "note at {note:?}");
    }
    // The chart spans the printable width rather than a dot in the corner.
    // The x of the axes' last point: "M x y L x y M x y L right y".
    let axes = path_numbers(element(svg, "chart-sheet-2-1-axes"));
    let right = axes[axes.len() - 2];
    assert!(right > 600.0, "axes end at {right}");
    assert!(svg.contains("id=\"chart-sheet-2-1-bar-0-3\""));
    assert!(!svg.contains("has no chart to draw"));
}

#[test]
fn a_chart_sheet_scales_its_shapes_with_the_charts_frame() {
    // The chart is 400 by 300 points; the note sits at its centre, 40 by 30.
    let pages = chart_sheet_pages(chart_sheet_drawing(
        (5_080_000, 3_810_000),
        [2_540_000, 1_905_000, 508_000, 381_000],
    ));
    let svg = &pages[1];
    let printable = [50.4, 54.0, 792.0 - 100.8, 612.0 - 108.0];
    let (scale_x, scale_y) = (printable[2] / 400.0, printable[3] / 300.0);
    let note = path_rectangle(element(svg, "chart-sheet-2-2"));
    let expected = [
        printable[0] + 200.0 * scale_x,
        printable[1] + 150.0 * scale_y,
        40.0 * scale_x,
        30.0 * scale_y,
    ];
    for (actual, expected) in note.iter().zip(expected) {
        assert!(
            (actual - expected).abs() < 0.01,
            "note at {note:?}, expected {expected}"
        );
    }
}

#[test]
fn sparkline_group_dates_space_points_not_ordinal_categories() {
    let worksheet = r#"<worksheet><sheetData>
        <row r="1"><c r="A1"><v>46000</v></c><c r="B1"><v>46001</v></c><c r="C1"><v>46009</v></c></row>
        <row r="2"><c r="A2"><v>3</v></c><c r="B2"><v>7</v></c><c r="C2"><v>2</v></c></row>
        </sheetData><extLst><ext uri="{05C60535-1F16-4fd2-B633-F4F36F0B64E0}">
        <x14:sparklineGroups xmlns:x14="x14" xmlns:xm="xm">
        <x14:sparklineGroup dateAxis="1" markers="1">
        <xm:f>'Test Dates'!$A$1:$C$1</xm:f><x14:sparklines>
        <x14:sparkline><xm:f>A2:C2</xm:f><xm:sqref>D2</xm:sqref></x14:sparkline>
        </x14:sparklines></x14:sparklineGroup></x14:sparklineGroups>
        </ext></extLst></worksheet>"#;
    let check = |xml: &str, expected: f64, warn: bool| {
        let (pages, warnings) = convert_with_warnings(&[Part::Worksheet("Test Dates", xml)], &[]);
        assert_eq!(
            warnings.iter().any(|w| w.contains("unsupported date axis")),
            warn,
            "{warnings:?}"
        );
        let svg = &pages[0];
        let check_x = |a: f64, b: f64, c: f64| {
            assert!(((b - a) / (c - a) - expected).abs() < 0.0001, "{a} {b} {c}");
        };
        if xml.contains("column") {
            // All bars have equal widths; their left edges have the center spacing.
            let x = |i| path_numbers(element(svg, &format!("sparkline-1-1-1-bar-{i}")))[0];
            check_x(x(0), x(1), x(2));
        } else {
            let xy = path_numbers(element(svg, "sparkline-1-1-1-line"));
            check_x(xy[0], xy[2], xy[4]);
            let x = |i| path_numbers(element(svg, &format!("sparkline-1-1-1-marker-{i}")))[0];
            check_x(x(0), x(1), x(2));
        }
    };
    check(worksheet, 1.0 / 9.0, false);
    check(
        &worksheet.replace("markers", r#"type="column" markers"#),
        1.0 / 9.0,
        false,
    );
    check(&worksheet.replace("46009", "46002"), 0.5, false);
    check(
        &worksheet.replace("dateAxis=\"1\"", "dateAxis=\"0\""),
        0.5,
        false,
    );
    for invalid in [
        worksheet.replace("46001", "46000"),
        worksheet.replace("46001", "45999"),
        worksheet.replace("46001", "46001.5"),
        worksheet.replace("46001", ""),
        worksheet.replace("$C$1", "$B$1"),
        worksheet.replace("'Test Dates'!", "Other!"),
        worksheet.replace("<xm:f>'Test Dates'!$A$1:$C$1</xm:f>", ""),
    ] {
        check(&invalid, 0.5, true);
    }
}
