//! The charts that came with Office 2016, in Word, Excel and PowerPoint
//! files. What these tests expect was measured in PDFs that Word and Excel
//! exported.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const SPACE: &str =
    r#"xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:a="a""#;

/// Converts a package of these parts, and returns its pages and warnings.
fn convert(extension: &str, parts: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join(format!("input.{extension}"));
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    for (name, content) in parts {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let pages = (1..=report.page_count)
        .map(|page| fs::read_to_string(output.join(format!("page-{page:04}.svg"))).unwrap())
        .collect();
    (pages, report.warnings)
}

fn relationships(list: &[(&str, &str)]) -> String {
    let list = list
        .iter()
        .map(|(id, target)| {
            let kind = if target.contains("style") {
                "chartStyle"
            } else {
                "part"
            };
            format!(r#"<Relationship Id="{id}" Type="{OFFICE}/{kind}" Target="{target}"/>"#)
        })
        .collect::<String>();
    format!("<Relationships>{list}</Relationships>")
}

/// A chart 432 by 252 points large at the corner of a page of Word, with a
/// fallback for programs that do not know it.
fn in_word_with(chart: &str, style: Option<&str>) -> (String, Vec<String>) {
    let document = r#"<w:document xmlns:w="w" xmlns:wp="wp" xmlns:a="a" xmlns:mc="mc" xmlns:cx="cx" xmlns:r="r"><w:body><w:p><w:r><mc:AlternateContent><mc:Choice Requires="cx1"><w:drawing><wp:anchor><wp:positionH relativeFrom="page"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="5486400" cy="3200400"/><wp:wrapNone/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/drawing/2014/chartex"><cx:chart r:id="rId1"/></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback><w:t>fallback</w:t></mc:Fallback></mc:AlternateContent></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#;
    let links = relationships(&[("rId1", "charts/chartEx1.xml")]);
    let style_link = relationships(&[("rId1", "style1.xml")]);
    let mut parts = vec![
        ("word/document.xml", document),
        ("word/_rels/document.xml.rels", links.as_str()),
        ("word/charts/chartEx1.xml", chart),
    ];
    if let Some(style) = style {
        parts.push(("word/charts/_rels/chartEx1.xml.rels", &style_link));
        parts.push(("word/charts/style1.xml", style));
    }
    let (mut pages, warnings) = convert("docx", &parts);
    (pages.remove(0), warnings)
}

fn in_word(chart: &str) -> String {
    let (page, warnings) = in_word_with(chart, None);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(!page.contains("fallback"));
    page
}

fn points(values: &[&str]) -> String {
    let points = values
        .iter()
        .enumerate()
        .filter(|(_, value)| !value.is_empty())
        .map(|(index, value)| format!(r#"<cx:pt idx="{index}">{value}</cx:pt>"#))
        .collect::<String>();
    format!(
        r#"<cx:lvl ptCount="{}" formatCode="General">{points}</cx:lvl>"#,
        values.len()
    )
}

fn chart(names: &[&[&str]], values: &[&str], series: &str, axes: &str, rest: &str) -> String {
    let kind = if axes.is_empty() { "size" } else { "val" };
    let names = if names.is_empty() {
        String::new()
    } else {
        let levels = names.iter().map(|names| points(names)).collect::<String>();
        format!(r#"<cx:strDim type="cat">{levels}</cx:strDim>"#)
    };
    format!(
        r#"<cx:chartSpace {SPACE}><cx:chartData><cx:data id="0">{names}<cx:numDim type="{kind}">{}</cx:numDim></cx:data></cx:chartData><cx:chart><cx:title><cx:tx><cx:txData><cx:v>Title</cx:v></cx:txData></cx:tx></cx:title><cx:plotArea><cx:plotAreaRegion>{series}</cx:plotAreaRegion>{axes}</cx:plotArea>{rest}</cx:chart></cx:chartSpace>"#,
        points(values)
    )
}

fn series(layout: &str, rest: &str) -> String {
    format!(
        r#"<cx:series layoutId="{layout}"><cx:tx><cx:txData><cx:v>Amount</cx:v></cx:txData></cx:tx><cx:dataLabels><cx:visibility seriesName="0" categoryName="0" value="1"/></cx:dataLabels><cx:dataId val="0"/>{rest}</cx:series>"#
    )
}

const AXES: &str = r#"<cx:axis id="0"><cx:catScaling gapWidth="0.5"/><cx:tickLabels/></cx:axis><cx:axis id="1"><cx:valScaling/><cx:majorGridlines/><cx:tickLabels/></cx:axis>"#;
const LEGEND: &str = r#"<cx:legend pos="b" align="ctr" overlay="0"/>"#;

/// The element whose id ends in `name`.
fn element<'a>(svg: &'a str, name: &str) -> &'a str {
    let at = svg
        .find(&format!("{name}\""))
        .unwrap_or_else(|| panic!("no {name} in {svg}"));
    let start = svg[..at].rfind('<').unwrap();
    &svg[start..start + svg[start..].find("</").unwrap_or(svg.len() - start)]
}

/// The left, top, right and bottom of the path whose id ends in `name`.
fn bounds(svg: &str, name: &str) -> [f64; 4] {
    let element = element(svg, name);
    let path = element
        .split(" d=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let mut numbers = Vec::new();
    let mut command = 'M';
    let mut text = String::new();
    let (mut x, mut y) = (0.0, 0.0);
    let mut output = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for letter in path.chars().chain(" ".chars()) {
        let number = letter.is_ascii_digit() || letter == '.';
        if number || (letter == '-' && text.is_empty()) {
            text.push(letter);
            continue;
        }
        if let Ok(value) = text.parse::<f64>() {
            numbers.push(value);
        }
        text.clear();
        let wanted = match command.to_ascii_uppercase() {
            'H' | 'V' => 1,
            'A' => 7,
            _ => 2,
        };
        if numbers.len() == wanted {
            let (from_x, from_y) = if command.is_ascii_lowercase() {
                (x, y)
            } else {
                (0.0, 0.0)
            };
            match command.to_ascii_uppercase() {
                'H' => x = from_x + numbers[0],
                'V' => y = from_y + numbers[0],
                _ => (x, y) = (from_x + numbers[wanted - 2], from_y + numbers[wanted - 1]),
            }
            output = [
                output[0].min(x),
                output[1].min(y),
                output[2].max(x),
                output[3].max(y),
            ];
            numbers.clear();
        }
        if letter.is_ascii_alphabetic() {
            command = letter;
        } else if letter == '-' {
            text.push(letter);
        }
    }
    output
}

#[test]
fn a_waterfall_rises_and_falls_from_total_to_total() {
    let svg = in_word(&chart(
        &[&["Start", "Sales", "Costs", "Tax", "End"]],
        &["100", "45", "-30", "-12", "103"],
        &series(
            "waterfall",
            r#"<cx:layoutPr><cx:subtotals><cx:idx val="0"/><cx:idx val="4"/></cx:subtotals></cx:layoutPr>"#,
        ),
        AXES,
        LEGEND,
    ));
    // The bars of a PDF from Word.
    let bars = [
        [40.5, 94.75, 93.25, 200.5],
        [120.0, 47.0, 173.0, 94.5],
        [199.75, 47.0, 252.75, 78.5],
        [279.5, 78.75, 332.25, 91.25],
        [359.25, 91.5, 412.0, 200.5],
    ];
    for (index, wanted) in bars.into_iter().enumerate() {
        let found = bounds(&svg, &format!("-bar-{index}"));
        // The widths of the numbers of the axis depend on the font.
        assert!(
            (found[1] - wanted[1]).abs() < 1.5 && (found[3] - wanted[3]).abs() < 1.5,
            "{found:?}"
        );
        assert!(
            (found[0] - wanted[0]).abs() < 4.0 && (found[2] - wanted[2]).abs() < 4.0,
            "{found:?}"
        );
    }
    for name in ["Increase", "Decrease", "Total", "-30", "Title"] {
        assert!(svg.contains(&format!(">{name}<")), "{name} in {svg}");
    }
    assert!(svg.contains("-connector-3\"") && !svg.contains("-connector-4\""));
    // The label of a fall stands below it.
    let y = |name: &str| -> f64 {
        element(&svg, name)
            .split(" y=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    assert!(y("-label-1") < 47.0 && y("-label-2") > 78.5);
}

#[test]
fn a_japanese_waterfall_has_a_japanese_legend_and_title() {
    let waterfall = chart(
        &[&["はじめ", "売上"]],
        &["100", "45"],
        &series("waterfall", ""),
        AXES,
        LEGEND,
    )
    .replace(
        "<cx:tx><cx:txData><cx:v>Title</cx:v></cx:txData></cx:tx>",
        "",
    );
    let svg = in_word(&waterfall);
    for name in ["増加", "減少", "合計", "グラフ タイトル"] {
        assert!(svg.contains(&format!(">{name}<")), "{name}");
    }
}

#[test]
fn a_histogram_counts_values_in_bins() {
    let values = [
        "3", "7", "8", "12", "14", "15", "18", "21", "22", "25", "27", "31", "33", "38", "41",
    ];
    let bins = |binning: &str| {
        let rest = format!("<cx:layoutPr>{binning}</cx:layoutPr>");
        in_word(&chart(
            &[],
            &values,
            &series("clusteredColumn", &rest),
            AXES,
            "",
        ))
    };
    let svg = bins(r#"<cx:binning intervalClosed="r"><cx:binCount val="5"/></cx:binning>"#);
    for (index, (name, count)) in [
        ("[3, 10.6]", 3),
        ("(10.6, 18.2]", 4),
        ("(18.2, 25.8]", 3),
        ("(25.8, 33.4]", 3),
        ("(33.4, 41]", 2),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(element(&svg, &format!("-category-{index}")).ends_with(&format!(">{name}")));
        assert!(element(&svg, &format!("-label-{index}")).ends_with(&format!(">{count}")));
    }
    let ends = bins(
        r#"<cx:binning intervalClosed="l" underflow="10" overflow="30"><cx:binSize val="10"/></cx:binning>"#,
    );
    for name in ["≤ 10", "[10, 20)", "[20, 30]", "&gt; 30"] {
        assert!(ends.contains(&format!(">{name}<")), "{name} in {ends}");
    }
    // Without a count or a size there are as many as Scott's rule says.
    assert!(bins("<cx:binning/>").contains(">[3, "));
}

#[test]
fn a_pareto_chart_sorts_its_columns_and_sums_them_up() {
    let axes = format!(
        r#"{AXES}<cx:axis id="2"><cx:valScaling max="1" min="0"/><cx:units unit="percentage"/><cx:tickLabels/></cx:axis>"#
    );
    let pareto =
        r#"<cx:series layoutId="paretoLine" ownerIdx="0"><cx:axisId val="2"/></cx:series>"#;
    let svg = in_word(&chart(
        &[&["Late", "Damaged", "Late", "Lost"]],
        &["12", "30", "8", "10"],
        &(series(
            "clusteredColumn",
            r#"<cx:layoutPr><cx:aggregation/></cx:layoutPr><cx:axisId val="1"/>"#,
        ) + pareto),
        &axes,
        "",
    ));
    for (index, name) in ["Damaged", "Late", "Lost"].into_iter().enumerate() {
        assert!(element(&svg, &format!("-category-{index}")).ends_with(&format!(">{name}")));
    }
    assert!(element(&svg, "-label-1").ends_with(">20"));
    assert!(svg.contains(">10%<") && svg.contains(">100%<"));
    // The line starts at a half and ends at the top.
    let line = bounds(&svg, "-line");
    let axis = bounds(&svg, "-value-axis-1");
    assert!((line[1] - axis[1]).abs() < 0.1);
    assert!((line[3] - (axis[1] + axis[3]) / 2.0).abs() < 0.1);
}

#[test]
fn a_box_shows_quartiles_whiskers_the_mean_and_what_lies_outside() {
    let names = [
        "A", "A", "A", "A", "A", "A", "A", "A", "A", "A", "B", "B", "B", "B", "B", "B", "B", "B",
    ];
    let values = [
        "3", "5", "7", "8", "9", "10", "12", "13", "15", "22", "6", "9", "11", "12", "14", "15",
        "17", "40",
    ];
    let svg = in_word(&chart(
        &[&names],
        &values,
        &series(
            "boxWhisker",
            r#"<cx:layoutPr><cx:visibility meanLine="1" meanMarker="1" nonoutliers="0" outliers="1"/><cx:statistics quartileMethod="exclusive"/></cx:layoutPr>"#,
        ),
        AXES,
        "",
    ));
    for value in [
        "3", "22", "6.5", "9.5", "13.5", "10.4", "17", "40", "13", "16.5", "15.5",
    ] {
        assert!(svg.contains(&format!(">{value}<")), "{value}");
    }
    let frame = bounds(&svg, "-value-axis-0");
    let y = |value: f64| frame[3] - (frame[3] - frame[1]) * value / 45.0;
    let found = bounds(&svg, "-box-0-0-box");
    assert!((found[1] - y(13.5)).abs() < 0.1 && (found[3] - y(6.5)).abs() < 0.1);
    assert!(svg.contains("-box-0-1-point-0\"") && !svg.contains("-box-0-0-point-0\""));
    assert!(svg.contains("-means-0\""));
}

#[test]
fn a_funnel_centres_its_bars() {
    let svg = in_word(&chart(
        &[&["Leads", "Calls", "Demos", "Offers", "Wins"]],
        &["500", "320", "180", "90", "4"],
        &series("funnel", ""),
        r#"<cx:axis id="0"><cx:catScaling gapWidth="0.06"/><cx:tickLabels/></cx:axis>"#,
        LEGEND,
    ));
    let first = bounds(&svg, "-bar-0");
    let second = bounds(&svg, "-bar-1");
    assert!(
        (first[1] - 28.0).abs() < 1.5 && (first[3] - first[1] - 35.5).abs() < 1.0,
        "{first:?}"
    );
    assert!(((first[0] + first[2]) - (second[0] + second[2])).abs() < 0.01);
    assert!(((second[2] - second[0]) / (first[2] - first[0]) - 0.64).abs() < 0.001);
    // A bar that is too short for its label has none.
    assert!(svg.contains("-label-3\"") && !svg.contains("-label-4\""));
    assert!(element(&svg, "-label-0").contains("#FFFFFF"));
}

const QUARTERS: [&str; 6] = ["Q1", "Q2", "Q3", "Q1", "Q2", "Q3"];
const PLACES: [&str; 6] = ["North", "", "", "South", "", ""];

#[test]
fn a_treemap_fills_its_room_with_tiles() {
    let values = ["40", "25", "15", "30", "20", "10"];
    let svg = in_word(&chart(
        &[&QUARTERS, &PLACES],
        &values,
        &series("treemap", ""),
        "",
        LEGEND,
    ));
    // The tiles of a PDF from Word.
    for (index, tile) in [
        [6.0, 25.75, 125.75, 217.0],
        [126.0, 25.75, 246.0, 145.25],
        [126.0, 145.5, 246.0, 217.0],
        [246.25, 25.75, 354.0, 185.25],
        [354.25, 25.75, 426.0, 185.25],
        [246.25, 185.5, 426.0, 217.0],
    ]
    .into_iter()
    .enumerate()
    {
        let mut found = bounds(&svg, &format!("-tile-{index}"));
        // What the title leaves depends on its font.
        if index != 2 && index != 5 {
            found[1] = tile[1];
        }
        for (one, other) in found.iter().zip(tile) {
            assert!(
                (one - other).abs() < 2.5,
                "{index}: {found:?} is not {tile:?}"
            );
        }
    }
    assert!(svg.contains(">North<") && svg.contains(">South<"));

    let banner = in_word(&chart(
        &[&QUARTERS, &PLACES],
        &values,
        &series(
            "treemap",
            r#"<cx:layoutPr><cx:parentLabelLayout val="banner"/></cx:layoutPr>"#,
        ),
        "",
        "",
    ));
    assert!(banner.contains("-group-0\"") && banner.contains(">South<"));
    assert!((bounds(&banner, "-group-0")[3] - bounds(&banner, "-tile-0")[1]).abs() < 0.01);
}

#[test]
fn a_sunburst_has_a_ring_for_each_level() {
    let svg = in_word(&chart(
        &[&QUARTERS, &PLACES],
        &["40", "25", "15", "30", "20", "10"],
        &series("sunburst", "").replace(r#"categoryName="0""#, r#"categoryName="1""#),
        "",
        "",
    ));
    assert_eq!(svg.matches("-slice-1-").count(), 2);
    assert_eq!(svg.matches("-slice-2-").count(), 6);
    // The words run along the radius.
    assert!(svg.contains(">North<") && svg.contains(">Q1, 40<"));
    let whole = bounds(&svg, "-slice-2-0");
    assert!((whole[0] - 216.0).abs() < 1.0, "{whole:?}");
    let all = in_word(&chart(&[&["all"]], &["1"], &series("sunburst", ""), "", ""));
    assert!(all.contains("-slice-1-0\""));
}

#[test]
fn the_style_part_gives_colours_sizes_and_lines() {
    let style = r#"<cs:chartStyle xmlns:cs="cs" xmlns:a="a"><cs:categoryAxis><cs:fontRef><a:srgbClr val="112233"/></cs:fontRef><a:defRPr sz="700"/></cs:categoryAxis><cs:dataPointLine><cs:spPr><a:ln w="38100"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln></cs:spPr></cs:dataPointLine><cs:title><cs:fontRef><a:srgbClr val="445566"/></cs:fontRef><cs:defRPr sz="2000" b="1"/></cs:title></cs:chartStyle>"#;
    let boxes = chart(&[], &["1", "2", "3"], &series("boxWhisker", ""), AXES, "");
    let (svg, _) = in_word_with(&boxes, Some(style));
    let title = element(&svg, "-title");
    assert!(
        title.contains("#445566") && title.contains("font-size=\"20\""),
        "{title}"
    );
    assert!(element(&svg, "-category-0").contains("#112233"));
    // The style has no line for the axes, so there is none.
    assert!(!svg.contains("-category-axis\""));
    assert!(element(&svg, "-whiskers").contains("stroke-width=\"3\""));
}

#[test]
fn excel_reads_the_cells_behind_the_names_that_it_gives_a_chart() {
    let sheet = r#"<worksheet xmlns="s" xmlns:r="r"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>North</t></is></c><c r="B1" t="inlineStr"><is><t>Q1</t></is></c><c r="C1"><v>40</v></c></row><row r="2"><c r="B2" t="inlineStr"><is><t>Q2</t></is></c><c r="C2"><v>25</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>South</t></is></c><c r="B3" t="inlineStr"><is><t>Q1</t></is></c><c r="C3"><v>30</v></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#;
    let drawing = r#"<xdr:wsDr xmlns:xdr="xdr" xmlns:a="a" xmlns:mc="mc" xmlns:cx="cx" xmlns:r="r"><xdr:twoCellAnchor><xdr:from><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>10</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>16</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><mc:AlternateContent><mc:Choice Requires="cx1"><xdr:graphicFrame><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Map"/></xdr:nvGraphicFramePr><a:graphic><a:graphicData><cx:chart r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame></mc:Choice><mc:Fallback><xdr:sp><xdr:txBody><a:p><a:r><a:t>fallback</a:t></a:r></a:p></xdr:txBody></xdr:sp></mc:Fallback></mc:AlternateContent><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#;
    let convert_chart = |layout: &str| {
        let chart = format!(
            r#"<cx:chartSpace {SPACE}><cx:chartData><cx:data id="0"><cx:strDim type="cat"><cx:f>_xlchart.v1.0</cx:f></cx:strDim><cx:numDim type="size"><cx:f>_xlchart.v1.1</cx:f></cx:numDim></cx:data></cx:chartData><cx:chart><cx:plotArea><cx:plotAreaRegion>{}</cx:plotAreaRegion></cx:plotArea></cx:chart></cx:chartSpace>"#,
            series(layout, "").replace(r#"categoryName="0""#, r#"categoryName="1""#)
        );
        convert(
            "xlsx",
            &[
                (
                    "xl/workbook.xml",
                    r#"<workbook xmlns="s" xmlns:r="r"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets><definedNames><definedName name="_xlchart.v1.0" hidden="1">Data!$A$1:$B$3</definedName><definedName name="_xlchart.v1.1" hidden="1">Data!$C$1:$C$3</definedName></definedNames></workbook>"#,
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    &relationships(&[("rId1", "worksheets/sheet1.xml")]),
                ),
                ("xl/worksheets/sheet1.xml", sheet),
                (
                    "xl/worksheets/_rels/sheet1.xml.rels",
                    &relationships(&[("rId1", "../drawings/drawing1.xml")])
                        .replace("/part", "/drawing"),
                ),
                ("xl/drawings/drawing1.xml", drawing),
                (
                    "xl/drawings/_rels/drawing1.xml.rels",
                    &relationships(&[("rId1", "../charts/chartEx1.xml")]),
                ),
                ("xl/charts/chartEx1.xml", &chart),
            ],
        )
    };
    let (pages, warnings) = convert_chart("treemap");
    assert!(warnings.is_empty(), "{warnings:?}");
    for name in ["Q1, 40", "Q2, 25", "Q1, 30"] {
        assert!(
            pages[0].contains(&format!(">{name}<")),
            "{name} in {}",
            pages[0]
        );
    }
    assert!(!pages[0].contains("fallback"));
    // A map needs the outlines of the countries, which the file has not.
    let (pages, warnings) = convert_chart("regionMap");
    assert!(pages[0].contains("fallback"));
    assert!(
        warnings.iter().any(|warning| warning.contains("chartex")),
        "{warnings:?}"
    );
}

#[test]
fn a_slide_shows_the_chart_and_not_its_fallback() {
    let slide = r#"<p:sld xmlns:p="p" xmlns:a="a" xmlns:mc="mc" xmlns:cx="cx" xmlns:r="r"><p:cSld><p:spTree><mc:AlternateContent><mc:Choice Requires="cx1"><p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="4" name="Chart"/></p:nvGraphicFramePr><p:xfrm><a:off x="1270000" y="1270000"/><a:ext cx="5080000" cy="3810000"/></p:xfrm><a:graphic><a:graphicData><cx:chart r:id="rId1"/></a:graphicData></a:graphic></p:graphicFrame></mc:Choice><mc:Fallback><p:sp><p:spPr><a:xfrm><a:off x="1270000" y="1270000"/><a:ext cx="5080000" cy="3810000"/></a:xfrm></p:spPr><p:txBody><a:p><a:r><a:t>fallback</a:t></a:r></a:p></p:txBody></p:sp></mc:Fallback></mc:AlternateContent></p:spTree></p:cSld></p:sld>"#;
    let waterfall = chart(
        &[&["One", "Two"]],
        &["1", "2"],
        &series("waterfall", ""),
        AXES,
        "",
    );
    for (chart, drawn) in [
        (waterfall.clone(), true),
        (waterfall.replace("\"waterfall\"", "\"regionMap\""), false),
    ] {
        let (pages, warnings) = convert(
            "pptx",
            &[
                (
                    "ppt/presentation.xml",
                    r#"<p:presentation xmlns:p="p" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/></p:presentation>"#,
                ),
                (
                    "ppt/_rels/presentation.xml.rels",
                    &relationships(&[("rId1", "slides/slide1.xml")]).replace("/part", "/slide"),
                ),
                ("ppt/slides/slide1.xml", slide),
                (
                    "ppt/slides/_rels/slide1.xml.rels",
                    &relationships(&[("rId1", "../charts/chartEx1.xml")]),
                ),
                ("ppt/charts/chartEx1.xml", &chart),
            ],
        );
        assert_eq!(pages[0].contains("-bar-1\""), drawn, "{warnings:?}");
        assert_eq!(pages[0].contains("fallback"), !drawn);
        assert_eq!(warnings.is_empty(), drawn, "{warnings:?}");
    }
}

/// Files that make no sense are drawn as far as they do.
#[test]
fn nonsense_does_no_harm() {
    let layouts = [
        "waterfall",
        "clusteredColumn",
        "boxWhisker",
        "funnel",
        "treemap",
        "sunburst",
    ];
    let odd = [
        &[][..],
        &[""][..],
        &["nan", "inf", "1e999"][..],
        &["0", "0"][..],
        &["-5", "-1e308", "1e308"][..],
        &["1e-320", "1"][..],
    ];
    let axes = r#"<cx:axis id="0"><cx:catScaling gapWidth="-7"/><cx:tickLabels/></cx:axis><cx:axis id="1"><cx:valScaling max="0" min="9" majorUnit="0.0000001"/><cx:units unit="percentage"/><cx:majorGridlines/><cx:tickLabels/></cx:axis>"#;
    let rest = r#"<cx:layoutPr><cx:subtotals><cx:idx val="99999999999"/><cx:idx val="-1"/></cx:subtotals><cx:binning underflow="7" overflow="3"><cx:binSize val="1e-300"/></cx:binning><cx:parentLabelLayout val="banner"/></cx:layoutPr>"#;
    for layout in layouts {
        for values in odd {
            for (axes, rest) in [(AXES, ""), (axes, rest), ("", rest)] {
                let svg = in_word(&chart(
                    &[&["a"], &["b", "", "c"]],
                    values,
                    &series(layout, rest),
                    axes,
                    LEGEND,
                ));
                assert!(
                    !svg.contains("NaN") && !svg.contains("inf"),
                    "{layout} {values:?}"
                );
            }
        }
    }
}
