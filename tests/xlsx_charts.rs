//! Charts and printed comments as business workbooks use them: a column
//! chart combined with a line on a secondary axis, axis titles and tick
//! labels, data labels, horizontal bars, smoothed lines, and the comment
//! list Excel prints after a sheet.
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

/// Convert a one-sheet workbook and return each page's SVG.
fn convert(sheet: &str, parts: &[(&str, String)]) -> Vec<String> {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let mut entries = vec![
        (
            "xl/workbook.xml".to_string(),
            r#"<workbook xmlns:r="r"><sheets><sheet name="Report" sheetId="1" r:id="rId1"/></sheets></workbook>"#.to_string(),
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

/// A sheet with one chart drawn over A1:H20.
fn chart_pages(chart: &str) -> Vec<String> {
    let sheet = r#"<worksheet xmlns:r="r"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Report</t></is></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#;
    let drawing = r#"<xdr:wsDr xmlns:xdr="xdr" xmlns:a="a" xmlns:r="r" xmlns:c="c"><xdr:twoCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>8</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>21</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Chart"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic><a:graphicData uri="c"><c:chart r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#;
    convert(
        sheet,
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                format!(
                    r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
                ),
            ),
            ("xl/drawings/drawing1.xml", drawing.to_string()),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                format!(
                    r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/chart" Target="../charts/chart1.xml"/></Relationships>"#
                ),
            ),
            ("xl/charts/chart1.xml", chart.to_string()),
        ],
    )
}

fn cache(values: &[&str], numbers: bool) -> String {
    let points = values
        .iter()
        .enumerate()
        .map(|(index, value)| format!(r#"<c:pt idx="{index}"><c:v>{value}</c:v></c:pt>"#))
        .collect::<String>();
    if numbers {
        format!(
            r#"<c:numRef><c:numCache><c:ptCount val="{}"/>{points}</c:numCache></c:numRef>"#,
            values.len()
        )
    } else {
        format!(
            r#"<c:strRef><c:strCache><c:ptCount val="{}"/>{points}</c:strCache></c:strRef>"#,
            values.len()
        )
    }
}

fn series(index: usize, name: &str, categories: &[&str], values: &[&str], extra: &str) -> String {
    format!(
        r#"<c:ser><c:idx val="{index}"/><c:order val="{index}"/><c:tx><c:v>{name}</c:v></c:tx>{extra}<c:cat>{}</c:cat><c:val>{}</c:val></c:ser>"#,
        cache(categories, false),
        cache(values, true)
    )
}

fn title(text: &str) -> String {
    format!(
        r#"<c:title><c:tx><c:rich><a:p><a:r><a:t>{text}</a:t></a:r></a:p></c:rich></c:tx></c:title>"#
    )
}

/// Labels that leave these parts out: what a file does not mention is shown.
fn labels_without(parts: &[&str]) -> String {
    let parts = std::iter::once(&"showLegendKey").chain(parts);
    parts
        .map(|name| format!(r#"<c:{name} val="0"/>"#))
        .collect()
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

fn text_of(svg: &str, id: &str) -> String {
    let marker = format!("id=\"{id}\"");
    let at = svg.find(&marker).unwrap_or_else(|| panic!("no text {id}"));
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

/// The path data of `element`, spelled out absolute: `M x y L x y ... Z`.
fn path_data(element: &str) -> String {
    attribute(&common::absolute(element), "d").to_owned()
}

fn numbers(d: &str) -> Vec<f64> {
    d.split(' ').filter_map(|part| part.parse().ok()).collect()
}

/// The ticks of an axis as `(value, position)`, read from its labels.
fn ticks(svg: &str, prefix: &str, coordinate: &str) -> Vec<(f64, f64)> {
    (0..)
        .map(|index| format!("{prefix}-{index}"))
        .take_while(|id| svg.contains(&format!("id=\"{id}\"")))
        .map(|id| {
            let value = text_of(svg, &id)
                .trim_end_matches('%')
                .parse::<f64>()
                .unwrap();
            (value, number(element(svg, &id), coordinate))
        })
        .collect()
}

/// Where `value` falls on an axis whose ticks are given: tick labels sit
/// on their values, so positions between them are linear.
fn position_of(ticks: &[(f64, f64)], value: f64) -> f64 {
    let (first, last) = (ticks[0], ticks[ticks.len() - 1]);
    first.1 + (value - first.0) / (last.0 - first.0) * (last.1 - first.1)
}

const MONTHS: [&str; 4] = ["Jan", "Feb", "Mar", "Apr"];
const PREFIX: &str = "drawing-chart-1-1";

#[test]
fn a_combination_chart_draws_its_line_on_the_secondary_axis() {
    let chart = format!(
        r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart>{}<c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>{}<c:axId val="10"/><c:axId val="100"/></c:barChart><c:lineChart><c:grouping val="standard"/>{}<c:axId val="10"/><c:axId val="200"/></c:lineChart><c:catAx><c:axId val="10"/><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="100"/></c:catAx><c:valAx><c:axId val="100"/><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines/>{}<c:crossAx val="10"/></c:valAx><c:valAx><c:axId val="200"/><c:delete val="0"/><c:axPos val="r"/>{}<c:numFmt formatCode="0%" sourceLinked="0"/><c:crossAx val="10"/><c:crosses val="max"/></c:valAx></c:plotArea><c:legend><c:legendPos val="r"/></c:legend></c:chart></c:chartSpace>"#,
        title("Sales and margin"),
        series(0, "Sales", &MONTHS, &["70", "102", "115", "63"], ""),
        series(1, "Margin", &MONTHS, &["0.31", "0.15", "0.22", "0.1"], ""),
        title("Sales"),
        title("Margin"),
    );
    let svg = &chart_pages(&chart)[0];
    // The chart's title is its own: the axis titles are drawn by the axes.
    assert_eq!(text_of(svg, &format!("{PREFIX}-title")), "Sales and margin");
    assert_eq!(text_of(svg, &format!("{PREFIX}-value-title")), "Sales");
    assert_eq!(text_of(svg, &format!("{PREFIX}-value2-title")), "Margin");
    assert!(
        attribute(element(svg, &format!("{PREFIX}-value-title")), "transform")
            .starts_with("matrix(0 -1 1 0 ")
    );
    assert!(!svg.contains("not supported"));
    // Each bar reaches its value on the left axis, whose labels of 10 points
    // stand 3.1 below their lines.
    let primary = ticks(svg, &format!("{PREFIX}-value-tick"), "y");
    assert_eq!(primary.first().unwrap().0, 0.0);
    assert!(primary.last().unwrap().0 > 115.0);
    let bar = numbers(&path_data(element(svg, &format!("{PREFIX}-bar-0-2"))));
    assert!(
        (bar[1] - (position_of(&primary, 115.0) - 3.1)).abs() < 0.01,
        "{bar:?} {primary:?}"
    );
    // The line is measured on the right axis, in percent.
    let secondary = ticks(svg, &format!("{PREFIX}-value2-tick"), "y");
    assert!(text_of(svg, &format!("{PREFIX}-value2-tick-1")).ends_with('%'));
    let line = numbers(&path_data(element(svg, &format!("{PREFIX}-g2-line-1"))));
    let margin_top = position_of(&secondary, 31.0);
    assert!(
        (line[1] - (margin_top - 3.1)).abs() < 0.01,
        "{line:?} {secondary:?}"
    );
    // Line points sit over the middle of each bar's category.
    let bar_0 = numbers(&path_data(element(svg, &format!("{PREFIX}-bar-0-0"))));
    let slot = numbers(&path_data(element(svg, &format!("{PREFIX}-bar-0-1"))))[0] - bar_0[0];
    assert!((line[0] - (bar_0[0] - slot * 0.3 + slot / 2.0)).abs() < 0.01);
    // Gridlines come from the primary axis only; the legend lists both series
    // in their colours.
    assert!(svg.contains(&format!("id=\"{PREFIX}-gridlines\"")));
    assert!(!svg.contains(&format!("id=\"{PREFIX}-gridlines-2\"")));
    assert_eq!(text_of(svg, &format!("{PREFIX}-legend-label-1")), "Margin");
    assert_eq!(
        attribute(element(svg, &format!("{PREFIX}-legend-swatch-1")), "stroke"),
        attribute(element(svg, &format!("{PREFIX}-g2-line-1")), "stroke")
    );
}

#[test]
fn horizontal_bars_list_the_first_category_at_the_bottom_with_their_labels() {
    let chart = format!(
        r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:plotArea><c:barChart><c:barDir val="bar"/><c:grouping val="clustered"/>{}<c:dLbls>{}<c:showVal val="1"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:delete val="0"/><c:axPos val="l"/></c:catAx><c:valAx><c:axId val="2"/><c:delete val="0"/><c:axPos val="b"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#,
        series(
            0,
            "Sales",
            &MONTHS,
            &["70", "102", "115", "63"],
            r#"<c:spPr><a:solidFill><a:srgbClr val="2E75B6"/></a:solidFill></c:spPr>"#
        ),
        labels_without(&["showCatName", "showSerName", "showPercent"]),
    );
    let svg = &chart_pages(&chart)[0];
    let top = |id: String| numbers(&path_data(element(svg, &id)))[1];
    assert!(top(format!("{PREFIX}-bar-0-0")) > top(format!("{PREFIX}-bar-0-3")));
    let january = number(element(svg, &format!("{PREFIX}-category-0")), "y");
    let april = number(element(svg, &format!("{PREFIX}-category-3")), "y");
    assert!(january > april);
    // The series' own colour, and its value just past the end of each bar.
    let bar = element(svg, &format!("{PREFIX}-bar-0-2"));
    assert_eq!(attribute(bar, "fill"), "#2E75B6");
    let label = element(svg, &format!("{PREFIX}-label-0-2"));
    assert_eq!(text_of(svg, &format!("{PREFIX}-label-0-2")), "115");
    assert!(number(label, "x") > numbers(&path_data(bar))[2]);
    // The value axis is along the bottom, starting at zero.
    let axis = ticks(svg, &format!("{PREFIX}-value-tick"), "x");
    assert_eq!(axis[0].0, 0.0);
    assert!(axis[1].1 > axis[0].1);
}

#[test]
fn pie_labels_show_percentages_and_smoothed_lines_are_curves() {
    let pie = format!(
        r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:plotArea><c:pieChart><c:varyColors val="1"/>{}<c:dLbls>{}<c:showPercent val="1"/></c:dLbls></c:pieChart></c:plotArea></c:chart></c:chartSpace>"#,
        series(0, "Share", &MONTHS, &["50", "25", "15", "10"], ""),
        labels_without(&["showVal", "showCatName", "showSerName"]),
    );
    let svg = &chart_pages(&pie)[0];
    assert_eq!(text_of(svg, &format!("{PREFIX}-slice-label-0")), "50%");
    assert_eq!(text_of(svg, &format!("{PREFIX}-slice-label-3")), "10%");

    let line = format!(
        r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:plotArea><c:lineChart><c:grouping val="standard"/>{}<c:axId val="1"/><c:axId val="2"/></c:lineChart><c:catAx><c:axId val="1"/><c:delete val="0"/></c:catAx><c:valAx><c:axId val="2"/><c:delete val="0"/><c:crossBetween val="midCat"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#,
        series(
            0,
            "Trend",
            &MONTHS,
            &["3", "7", "2", "6"],
            r#"<c:marker><c:symbol val="circle"/></c:marker><c:smooth val="1"/>"#
        ),
    );
    let svg = &chart_pages(&line)[0];
    let d = &path_data(element(svg, &format!("{PREFIX}-line-0")));
    assert_eq!(d.matches(" C ").count(), 3, "{d}");
    assert!(svg.contains(&format!("id=\"{PREFIX}-line-point-0-3\"")));
    // `midCat` puts the first point on the value axis itself.
    let axis = numbers(&path_data(element(svg, &format!("{PREFIX}-axes"))));
    assert!((numbers(d)[0] - axis[0]).abs() < 0.01);
}

#[test]
fn a_line_chart_that_says_nothing_of_markers_has_them() {
    let marked = |marker: &str| {
        let chart = format!(
            r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:plotArea><c:lineChart><c:grouping val="standard"/>{}{marker}<c:axId val="1"/><c:axId val="2"/></c:lineChart><c:catAx><c:axId val="1"/></c:catAx><c:valAx><c:axId val="2"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#,
            series(0, "Trend", &MONTHS, &["3", "7", "2", "6"], "")
        );
        chart_pages(&chart)[0].contains(&format!("id=\"{PREFIX}-line-point-0-3\""))
    };
    assert!(marked(""));
    assert!(marked(r#"<c:marker val="1"/>"#));
    assert!(!marked(r#"<c:marker val="0"/>"#));
}

const COMMENTS: &str = r#"<comments><authors><author>Reviewer</author></authors><commentList><comment ref="B3" authorId="0"><text><r><t>Reviewer:</t></r><r><t xml:space="preserve">
Estimate; the final figure is due in April.</t></r></text></comment><comment ref="A2" authorId="0"><text><t>Checked.</t></text></comment></commentList></comments>"#;

fn commented_sheet(page_setup: &str) -> Vec<String> {
    let sheet = format!(
        r#"<worksheet xmlns:r="r"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Region</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>North</t></is></c></row><row r="3"><c r="B3"><v>12</v></c></row></sheetData>{page_setup}</worksheet>"#
    );
    convert(
        &sheet,
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                format!(
                    r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/comments" Target="../comments1.xml"/></Relationships>"#
                ),
            ),
            ("xl/comments1.xml", COMMENTS.to_string()),
        ],
    )
}

#[test]
fn comments_print_after_the_sheet_only_when_the_page_setup_asks() {
    let pages = commented_sheet(r#"<pageSetup cellComments="atEnd"/>"#);
    assert_eq!(pages.len(), 2);
    let list = &pages[1];
    // In sheet order, each with its cell, author and text.
    assert_eq!(text_of(list, "comment-1-0-label"), "Cell:");
    assert_eq!(text_of(list, "comment-1-0"), "A2");
    assert_eq!(text_of(list, "comment-1-1-label"), "Comment:");
    assert_eq!(text_of(list, "comment-1-1"), "Reviewer:");
    assert_eq!(text_of(list, "comment-1-2"), "Checked.");
    assert_eq!(text_of(list, "comment-2-0"), "B3");
    assert_eq!(
        text_of(list, "comment-2-2"),
        "Estimate; the final figure is due in April."
    );
    assert!(!pages[0].contains("Estimate"));
    // Excel's default prints no comments, and neither does "as displayed"
    // for notes that are hidden.
    assert_eq!(commented_sheet("<pageSetup/>").len(), 1);
    assert_eq!(commented_sheet("").len(), 1);
}

/// `tests/fixtures/xlsx_business.xlsx`, written by
/// `scripts/generate-xlsx-business-fixture.py`: the three sheets together,
/// as a business report has them.
#[test]
fn the_business_fixture_prints_its_outline_comments_charts_and_drawings() {
    let temporary = TempDir::new().unwrap();
    let output = temporary.path().join("out");
    let report = convert_path(
        Path::new("tests/fixtures/xlsx_business.xlsx"),
        &output,
        &ConvertOptions::default(),
    )
    .unwrap();
    let pages = (1..=report.page_count)
        .map(|number| read(&output, number))
        .collect::<Vec<_>>();
    // Outline: the print area A1:H25 breaks after row 12, with row 1
    // repeated. South's rows (9-14) are collapsed and only its total row
    // prints; columns D:E are hidden.
    let first = &pages[0];
    assert_eq!(text_of(first, "cell-text-8-1"), "North total");
    assert!(!first.contains("id=\"cell-text-9-1\""));
    assert!(!first.contains("id=\"cell-text-2-4\""));
    assert_eq!(text_of(first, "cell-text-2-7"), "284");
    let second = &pages[1];
    assert_eq!(text_of(second, "cell-text-1-1"), "Region");
    assert_eq!(text_of(second, "cell-text-15-1"), "South total");
    assert!(!second.contains("id=\"cell-text-26-1\""));
    // The comments follow the sheet.
    let comments = &pages[2];
    assert_eq!(text_of(comments, "comment-1-0"), "H2");
    assert_eq!(
        text_of(comments, "comment-2-2"),
        "Estimate; final figure due in April."
    );
    // Charts: the combination chart draws its margin line on the percent
    // axis, the scatter is smoothed, the bars and the pie are labelled.
    let charts = &pages[3];
    assert!(charts.contains("id=\"drawing-chart-4-2-g2-line-1\""));
    assert_eq!(text_of(charts, "drawing-chart-4-2-value2-tick-0"), "0%");
    assert!(path_data(element(charts, "drawing-chart-4-1-scatter-line-0")).contains(" C "));
    assert_eq!(text_of(charts, "drawing-chart-4-3-label-0-2"), "105");
    assert_eq!(text_of(charts, "drawing-chart-4-4-slice-label-4"), "32%");
    assert!(!charts.contains("not supported"));
    // Drawings: the picture fills the merged range B3:D8 from its offset,
    // and the group's members are scaled from 480 by 320 child units into
    // F3:I13. On paper a column of 48 points is 51.6 and a row of 15 is 14.52.
    let drawings = &pages[7];
    let (across, down) = (51.6 / 48.0, 0.968);
    let picture = element(drawings, "drawing-image-8-1");
    let box_of = |tag: &str| ["x", "y", "width", "height"].map(|name| number(tag, name));
    let [x, y, width, height] = box_of(picture);
    assert!(
        (x - 52.0 * across).abs() < 0.01 && (y - 34.0 * down).abs() < 0.01,
        "{x} {y}"
    );
    assert!((x + width - 192.0 * across).abs() < 0.01);
    assert!((y + height - 120.0 * down).abs() < 0.01);
    let header = numbers(&path_data(element(drawings, "drawing-shape-8-2")));
    assert!((header[1] - 30.0 * down).abs() < 0.01);
    let ellipse = numbers(&path_data(element(drawings, "drawing-shape-8-4")));
    // `M left cy A rx ry ...`: 260 child units in, 220 wide.
    assert!(
        (ellipse[0] - (240.0 + 260.0 * 192.0 / 480.0) * across).abs() < 0.01,
        "{ellipse:?}"
    );
    assert!((ellipse[2] - 220.0 * 192.0 / 480.0 / 2.0 * across).abs() < 0.01);
    let grouped = box_of(element(drawings, "drawing-image-8-3"));
    assert!(
        (grouped[2] - 220.0 * 192.0 / 480.0 * across).abs() < 0.01,
        "{grouped:?}"
    );
}

#[test]
fn a_chart_without_axes_gets_the_usual_ones_and_draws_a_shared_one_once() {
    let bars = |index: usize, name: &str| {
        format!(
            r#"<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>{}<c:axId val="10"/><c:axId val="100"/></c:barChart>"#,
            series(index, name, &MONTHS, &["70", "102", "115", "63"], ""),
        )
    };
    let chart = |plot: &str| {
        format!(
            r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:autoTitleDeleted val="1"/><c:plotArea>{plot}</c:plotArea></c:chart></c:chartSpace>"#
        )
    };
    let svg = &chart_pages(&chart(&bars(0, "Sales")))[0];
    let values = ticks(svg, &format!("{PREFIX}-value-tick"), "y");
    assert!(
        values.len() > 3 && values.last().unwrap().0 > 115.0,
        "{svg}"
    );
    // Two groups on the same pair of axes.
    let axes = r#"<c:catAx><c:axId val="10"/><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="100"/></c:catAx><c:valAx><c:axId val="100"/><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="10"/></c:valAx>"#;
    let svg = &chart_pages(&chart(&(bars(0, "Sales") + &bars(1, "Costs") + axes)))[0];
    assert!(!svg.contains(&format!("{PREFIX}-value2-tick")), "{svg}");
}
