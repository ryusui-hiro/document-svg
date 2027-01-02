//! Printing as Excel prints: hidden sheets left out, recoloured pictures
//! (transparency, greyscale, duotone, brightness and contrast, a colour
//! made transparent), and chart legends above, below or left of the plot.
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

const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// A 1×1 red PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0xC9, 0xFE, 0x92, 0xEF, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

/// Convert a workbook of the given sheets, `(name, state, sheet XML)`, and
/// extra parts. Sheet `n` is `xl/worksheets/sheet{n}.xml`.
fn convert(
    sheets: &[(&str, &str, &str)],
    parts: &[(&str, Vec<u8>)],
) -> (ConversionReport, Vec<String>) {
    convert_with_names(sheets, parts, "")
}

fn convert_with_names(
    sheets: &[(&str, &str, &str)],
    parts: &[(&str, Vec<u8>)],
    names: &str,
) -> (ConversionReport, Vec<String>) {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    let mut add = |name: &str, bytes: &[u8]| {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    };
    let listed = sheets
        .iter()
        .enumerate()
        .map(|(index, (name, state, _))| {
            let state = if state.is_empty() {
                String::new()
            } else {
                format!(r#" state="{state}""#)
            };
            format!(
                r#"<sheet name="{name}" sheetId="{0}"{state} r:id="rId{0}"/>"#,
                index + 1
            )
        })
        .collect::<String>();
    add(
        "xl/workbook.xml",
        format!(r#"<workbook xmlns:r="r"><sheets>{listed}</sheets>{names}</workbook>"#).as_bytes(),
    );
    let relationships = (1..=sheets.len())
        .map(|index| {
            format!(
                r#"<Relationship Id="rId{index}" Type="{RELATIONSHIPS}/worksheet" Target="worksheets/sheet{index}.xml"/>"#
            )
        })
        .collect::<String>();
    add(
        "xl/_rels/workbook.xml.rels",
        format!("<Relationships>{relationships}</Relationships>").as_bytes(),
    );
    for (index, (_, _, xml)) in sheets.iter().enumerate() {
        add(
            &format!("xl/worksheets/sheet{}.xml", index + 1),
            xml.as_bytes(),
        );
    }
    for (name, bytes) in parts {
        add(name, bytes);
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let pages = (1..=report.page_count)
        .map(|number| fs::read_to_string(output.join(format!("page-{number:04}.svg"))).unwrap())
        .collect();
    (report, pages)
}

fn text_sheet(text: &str) -> String {
    format!(
        r#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>{text}</t></is></c></row></sheetData></worksheet>"#
    )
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

/// The picture of the element for `id`: the element itself, or for a
/// `<use>` of a picture written once in `<defs>`, the `<use>` tag followed
/// by that `<image>` tag.
fn picture(svg: &str, id: &str) -> String {
    let element = element(svg, id);
    let Some(reference) = element
        .strip_prefix("<use ")
        .and_then(|_| element.split(" href=\"#").nth(1))
        .and_then(|rest| rest.split('"').next())
    else {
        return element.to_owned();
    };
    let start = svg
        .find(&format!("<image id=\"{reference}\""))
        .unwrap_or_else(|| panic!("no definition {reference}"));
    let end = start + svg[start..].find('>').unwrap();
    format!("{element} {}", &svg[start..=end])
}

#[test]
fn hidden_and_very_hidden_sheets_are_not_printed() {
    let (report, pages) = convert(
        &[
            ("Front", "", &text_sheet("Front page")),
            ("Rates", "hidden", &text_sheet("Secret rates")),
            ("Back", "", &text_sheet("Back page")),
            ("Old", "veryHidden", &text_sheet("Archived")),
        ],
        &[],
    );
    assert_eq!(pages.len(), 2);
    assert!(pages[0].contains("<title>Front</title>"));
    assert!(pages[1].contains("<title>Back</title>"));
    assert!(pages.iter().all(|svg| !svg.contains("Secret rates")));
    assert!(report.warnings.contains(
        &"worksheet Rates is hidden in the workbook and was not printed, as in Excel".to_string()
    ));
    assert!(report.warnings.contains(
        &"worksheet Old is veryHidden in the workbook and was not printed, as in Excel".to_string()
    ));
}

#[test]
fn a_workbook_with_only_hidden_sheets_prints_them_all() {
    let (report, pages) = convert(
        &[
            ("One", "hidden", &text_sheet("First")),
            ("Two", "veryHidden", &text_sheet("Second")),
        ],
        &[],
    );
    assert_eq!(pages.len(), 2);
    assert!(pages[0].contains(">First<"));
    assert!(
        report.warnings.iter().any(
            |warning| warning.contains("One is hidden in the workbook, like every other sheet")
        )
    );
}

/// One sheet with a picture per blip effect, in a row from column B.
fn recoloured_pictures(effects: &[&str]) -> String {
    let sheet = r#"<worksheet xmlns:r="r"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Pictures</t></is></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#;
    let anchors = effects
        .iter()
        .enumerate()
        .map(|(index, effect)| {
            let column = 1 + index * 2;
            format!(
                r#"<xdr:twoCellAnchor editAs="oneCell"><xdr:from><xdr:col>{column}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>{}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>5</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{}" name="Picture {index}"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId1">{effect}</a:blip><a:stretch/></xdr:blipFill><xdr:spPr><a:prstGeom prst="rect"/></xdr:spPr></xdr:pic><xdr:clientData/></xdr:twoCellAnchor>"#,
                column + 2,
                index + 2
            )
        })
        .collect::<String>();
    picture_pages(sheet, &anchors, "")
        .into_iter()
        .next()
        .unwrap()
}

fn picture_pages(sheet: &str, anchors: &str, names: &str) -> Vec<String> {
    let (report, pages) = convert_with_names(
        &[("Pictures", "", sheet)],
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                format!(r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#).into_bytes(),
            ),
            (
                "xl/drawings/drawing1.xml",
                format!(r#"<xdr:wsDr xmlns:xdr="xdr" xmlns:a="a" xmlns:r="r">{anchors}</xdr:wsDr>"#)
                    .into_bytes(),
            ),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                format!(r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/image" Target="../media/image1.png"/></Relationships>"#).into_bytes(),
            ),
            ("xl/media/image1.png", PNG.to_vec()),
        ],
        names,
    );
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    pages
}

#[test]
fn rotated_pictures_are_cut_at_the_painted_edge_on_both_sides_of_a_break() {
    use resvg::{tiny_skia, usvg};
    let sheet = r#"<worksheet xmlns:r="r"><sheetFormatPr defaultRowHeight="15"/>
      <sheetData><row r="1"><c r="A1"><v>1</v></c></row>
      <row r="20"><c r="H20"><v>2</v></c></row></sheetData>
      <rowBreaks><brk id="10" man="1"/></rowBreaks><drawing r:id="rId1"/></worksheet>"#;
    // The raw 80×10 pt anchors are wholly above or below y=150. Only
    // rotation extends the painted rectangle 15 pt onto the other page.
    for (y, angle, first, second) in [
        (120, 90, true, true),
        (170, -90, true, true),
        (120, 0, true, false),
        (170, 0, false, true),
    ] {
        let anchor = format!(
            r#"<xdr:oneCellAnchor>
            <xdr:from><xdr:col>0</xdr:col><xdr:colOff>508000</xdr:colOff>
            <xdr:row>{}</xdr:row><xdr:rowOff>{}</xdr:rowOff></xdr:from>
            <xdr:ext cx="1016000" cy="127000"/><xdr:pic>
            <xdr:nvPicPr><xdr:cNvPr id="1" name="Stamp"/></xdr:nvPicPr>
            <xdr:blipFill><a:blip r:embed="rId1"/></xdr:blipFill>
            <xdr:spPr><a:xfrm rot="{}"/></xdr:spPr></xdr:pic>
            <xdr:clientData/></xdr:oneCellAnchor>"#,
            y / 15,
            (y % 15) * 12700,
            angle * 60000
        );
        let titles = r#"<definedNames><definedName name="_xlnm.Print_Titles" localSheetId="0">Pictures!$1:$2</definedName></definedNames>"#;
        for names in ["", titles] {
            let pages = picture_pages(sheet, &anchor, names);
            assert_eq!(pages.len(), 2);
            for (index, expected) in [first, second].into_iter().enumerate() {
                let svg = &pages[index];
                assert_eq!(svg.contains(r#"data-source-id="Stamp""#), expected);
                if angle == 0 {
                    continue;
                }
                let band = if index == 1 && !names.is_empty() {
                    30
                } else {
                    0
                };
                let height = 150 + band;
                let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap();
                let mut pixels = tiny_skia::Pixmap::new(384, height).unwrap();
                let size = tree.size();
                let fit = tiny_skia::Transform::from_scale(
                    384.0 / size.width(),
                    height as f32 / size.height(),
                );
                resvg::render(&tree, fit, &mut pixels.as_mut());
                // Check actual paint on both sides, including the shorter fragment.
                if band > 0 {
                    let title = pixels.pixel(80, 22).unwrap();
                    assert_eq!(title.green(), 255, "body picture over title");
                }
                let row = if index == 0 { 142 } else { band + 7 };
                let pixel = pixels.pixel(80, row).unwrap();
                assert!(
                    pixel.red() > 200 && pixel.green() < 40 && pixel.alpha() > 200,
                    "{pixel:?}"
                );
            }
        }
    }
}

/// The filter an image points at.
fn filter<'a>(svg: &'a str, image: &str) -> &'a str {
    let reference = attribute(element(svg, image), "filter");
    let id = &reference[5..reference.len() - 1];
    let start = svg.find(&format!("<filter id=\"{id}\"")).unwrap();
    &svg[start..start + svg[start..].find("</filter>").unwrap()]
}

#[test]
fn pictures_keep_their_transparency_and_recolouring() {
    let svg = recoloured_pictures(&[
        "",
        r#"<a:alphaModFix amt="40000"/>"#,
        "<a:grayscl/>",
        r#"<a:duotone><a:prstClr val="black"/><a:srgbClr val="FFC000"/></a:duotone>"#,
        r#"<a:lum bright="40000" contrast="-20000"/>"#,
        r#"<a:clrChange><a:clrFrom><a:srgbClr val="FF0000"/></a:clrFrom><a:clrTo><a:srgbClr val="FF0000"><a:alpha val="0"/></a:srgbClr></a:clrTo></a:clrChange>"#,
    ]);
    // Fully opaque: an opacity of 1 is the SVG default and is not written,
    // on the picture or on the drawings group around it.
    let plain = picture(&svg, "drawing-image-1-1");
    assert!(!plain.contains(" opacity="), "{plain}");
    assert!(!element(&svg, "sheet-drawings-group-1").contains(" opacity="));
    assert!(!plain.contains("filter="));
    assert_eq!(
        attribute(element(&svg, "drawing-image-1-2"), "opacity"),
        "0.4"
    );
    // Greyscale weighs the channels by their luminance.
    assert!(filter(&svg, "drawing-image-1-3").contains("0.2126 0.7152 0.0722"));
    // Duotone maps black to the dark colour and white to FFC000.
    let duotone = filter(&svg, "drawing-image-1-4");
    assert!(duotone.contains(r#"<feFuncG type="linear" slope="0.7529412""#));
    assert!(duotone.contains(r#"<feFuncB type="linear" slope="0""#));
    assert!(filter(&svg, "drawing-image-1-5").contains("feComponentTransfer"));
    assert!(filter(&svg, "drawing-image-1-6").contains("feFuncA"));
}

fn legend_chart(position: &str) -> String {
    let sheet = r#"<worksheet xmlns:r="r"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Chart</t></is></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#;
    let drawing = r#"<xdr:wsDr xmlns:xdr="xdr" xmlns:a="a" xmlns:r="r" xmlns:c="c"><xdr:twoCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>8</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>21</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Chart"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic><a:graphicData uri="c"><c:chart r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#;
    let series = |index: usize, name: &str, values: [u32; 4]| {
        let points = values
            .iter()
            .enumerate()
            .map(|(point, value)| format!(r#"<c:pt idx="{point}"><c:v>{value}</c:v></c:pt>"#))
            .collect::<String>();
        format!(
            r#"<c:ser><c:idx val="{index}"/><c:order val="{index}"/><c:tx><c:v>{name}</c:v></c:tx><c:cat><c:strRef><c:strCache><c:ptCount val="4"/><c:pt idx="0"><c:v>Q1</c:v></c:pt><c:pt idx="1"><c:v>Q2</c:v></c:pt><c:pt idx="2"><c:v>Q3</c:v></c:pt><c:pt idx="3"><c:v>Q4</c:v></c:pt></c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache><c:ptCount val="4"/>{points}</c:numCache></c:numRef></c:val></c:ser>"#
        )
    };
    let legend = if position.is_empty() {
        r#"<c:legend><c:overlay val="0"/></c:legend>"#.to_string()
    } else {
        format!(r#"<c:legend><c:legendPos val="{position}"/><c:overlay val="0"/></c:legend>"#)
    };
    let chart = format!(
        r#"<c:chartSpace xmlns:c="c" xmlns:a="a"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>{}{}<c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx></c:plotArea>{legend}</c:chart></c:chartSpace>"#,
        series(0, "Plan", [10, 20, 30, 25]),
        series(1, "Actual", [12, 18, 33, 20])
    );
    let (_, pages) = convert(
        &[("Chart", "", sheet)],
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                format!(r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#).into_bytes(),
            ),
            ("xl/drawings/drawing1.xml", drawing.as_bytes().to_vec()),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                format!(r#"<Relationships><Relationship Id="rId1" Type="{RELATIONSHIPS}/chart" Target="../charts/chart1.xml"/></Relationships>"#).into_bytes(),
            ),
            ("xl/charts/chart1.xml", chart.into_bytes()),
        ],
    );
    pages.into_iter().next().unwrap()
}

/// The top-left corner of a legend swatch.
fn swatch(svg: &str, index: usize) -> (f64, f64) {
    let values = path_numbers(element(
        svg,
        &format!("drawing-chart-1-1-legend-swatch-{index}"),
    ));
    (values[0], values[1])
}

/// The value axis, drawn from its bottom up: (left, top, bottom).
fn plot_box(svg: &str) -> (f64, f64, f64) {
    let values = path_numbers(element(svg, "drawing-chart-1-1-axes"));
    assert_eq!(values[0], values[2], "{values:?}");
    (values[0], values[3], values[1])
}

#[test]
fn legends_sit_where_the_chart_puts_them() {
    // Right, Excel's default: one entry above the other beside the plot.
    let right = legend_chart("");
    let (right_x, right_y) = swatch(&right, 0);
    assert_eq!(swatch(&right, 1).0, right_x);
    assert!(swatch(&right, 1).1 > right_y);
    assert!(right_x > plot_box(&right).0);

    // Bottom: the entries side by side under the plot, around its middle.
    let bottom = legend_chart("b");
    let (first_x, first_y) = swatch(&bottom, 0);
    let (second_x, second_y) = swatch(&bottom, 1);
    assert_eq!(first_y, second_y);
    assert!(second_x > first_x);
    let (_, _, axis_bottom) = plot_box(&bottom);
    assert!(first_y > axis_bottom);
    // The legend takes height from the plot instead of width.
    let beside = plot_box(&right).2;
    assert!(axis_bottom < beside);

    // Top: the same row, above the plot.
    let top = legend_chart("t");
    let (_, top_y) = swatch(&top, 0);
    assert_eq!(swatch(&top, 1).1, top_y);
    assert!(top_y < plot_box(&top).1);
    assert!(plot_box(&top).1 > plot_box(&right).1);

    // Left: a column left of the value axis.
    let left = legend_chart("l");
    let (left_x, _) = swatch(&left, 0);
    assert!(left_x < plot_box(&left).0);
    assert!(plot_box(&left).0 > plot_box(&right).0);
    assert_eq!(swatch(&left, 1).0, left_x);
}

#[test]
fn a_sheet_that_is_a_print_job_of_its_own_counts_its_pages_from_one() {
    let page = |fields: u32| {
        let cover = text_sheet("Cover");
        let sheet = text_sheet("Body").replace(
            "</worksheet>",
            r#"<pageSetup paperSize="9"/><headerFooter><oddFooter>&amp;C- &amp;P -</oddFooter></headerFooter></worksheet>"#,
        );
        let relationships = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/printerSettings" Target="../printerSettings/printerSettings1.bin"/></Relationships>"#;
        let mut settings = vec![0u8; 220];
        settings[72..76].copy_from_slice(&fields.to_le_bytes());
        let (_, pages) = convert(
            &[("Front", "", &cover), ("Body", "", &sheet)],
            &[
                (
                    "xl/worksheets/_rels/sheet2.xml.rels",
                    relationships.to_vec(),
                ),
                ("xl/printerSettings/printerSettings1.bin", settings),
            ],
        );
        pages[1].clone()
    };
    // Of two printers; the second has settings for matching colours.
    let (own, same) = (page(0x0001_2f03), page(0x0780_df0f));
    assert!(own.contains(">- 1 -<"), "{own}");
    assert!(same.contains(">- 2 -<"), "{same}");
}

#[test]
fn a_merged_cell_over_a_page_break_has_its_lines_on_both_pages() {
    let rows = (1..=14)
        .map(|row| {
            let style = if (5..=12).contains(&row) { 1 } else { 0 };
            format!(
                r#"<row r="{row}"><c r="A{row}"><v>{row}</v></c><c r="B{row}" s="{style}"/></row>"#
            )
        })
        .collect::<String>();
    let sheet = format!(
        r#"<worksheet><sheetFormatPr defaultRowHeight="15"/><sheetData>{rows}</sheetData><mergeCells><mergeCell ref="B5:B12"/></mergeCells><pageSetup orientation="portrait"/><rowBreaks><brk id="8" man="1"/></rowBreaks></worksheet>"#
    );
    let line = |side: &str| format!(r#"<{side} style="thin"/>"#);
    let box_lines = ["left", "right", "top", "bottom"].map(line).concat();
    let styles = format!(
        r#"<styleSheet><fonts><font><sz val="11"/></font></fonts><fills><fill/><fill/><fill><patternFill patternType="solid"><fgColor rgb="FFDDEEFF"/></patternFill></fill></fills><borders><border/><border>{box_lines}</border></borders><cellXfs><xf/><xf fillId="2" borderId="1" applyFill="1" applyBorder="1"/></cellXfs></styleSheet>"#
    );
    let (report, pages) = convert(
        &[("Grid", "", &sheet)],
        &[("xl/styles.xml", styles.into_bytes())],
    );
    assert_eq!(report.page_count, 2);
    // Left, right and top on the first page, left, right and bottom on the
    // next: no line closes the cell where the page cuts it.
    let sides = |svg: &str, row: usize| {
        (0..4)
            .filter(|side| svg.contains(&format!("id=\"cell-border-{row}-2-{side}\"")))
            .collect::<Vec<_>>()
    };
    assert_eq!(sides(&pages[0], 5), [0, 1, 2], "{}", pages[0]);
    assert_eq!(sides(&pages[1], 9), [0, 1, 3], "{}", pages[1]);
    // Four of the eight rows stand on each page.
    for (page, row) in [(0, 5), (1, 9)] {
        let fill = path_numbers(element(&pages[page], &format!("cell-fill-{row}-2")));
        let y = fill.iter().skip(1).step_by(2);
        let (top, bottom) = y.fold((f64::MAX, f64::MIN), |(top, bottom), y| {
            (top.min(*y), bottom.max(*y))
        });
        assert!((bottom - top - 60.0).abs() < 4.0, "{row}: {fill:?}");
    }
}

#[test]
fn xlsx_page_order_routes_parallel_merge_continuations_to_their_own_columns() {
    for (name, attr, order) in [
        ("default", "", [0, 2, 1, 3]),
        ("down", r#"pageOrder="downThenOver""#, [0, 2, 1, 3]),
        ("across", r#"pageOrder="overThenDown""#, [0, 1, 2, 3]),
    ] {
        let xml = format!(
            r#"<worksheet><sheetFormatPr defaultRowHeight="15"/><sheetData>
            <row r="2"><c r="A2" t="inlineStr"><is><t>NW</t></is></c><c r="E2" t="inlineStr"><is><t>NE</t></is></c></row>
            <row r="9"><c r="A9" s="1" t="inlineStr"><is><t>UpperL
LowerL</t></is></c><c r="E9" s="1" t="inlineStr"><is><t>UpperR
LowerR</t></is></c></row>
            <row r="19"><c r="A19" t="inlineStr"><is><t>SW</t></is></c><c r="H19" t="inlineStr"><is><t>SE</t></is></c></row>
            </sheetData><mergeCells><mergeCell ref="A9:C12"/><mergeCell ref="E9:G12"/></mergeCells>
            <pageSetup {attr}/><headerFooter><oddHeader>&amp;CPage &amp;P</oddHeader></headerFooter>
            <rowBreaks><brk id="10" man="1"/></rowBreaks><colBreaks><brk id="4" man="1"/></colBreaks></worksheet>"#
        );
        let styles = br#"<styleSheet><fonts><font><sz val="11"/></font></fonts>
            <cellXfs><xf/><xf><alignment wrapText="1" vertical="center"/></xf></cellXfs>
            </styleSheet>"#;
        let cover = text_sheet("Cover");
        let (report, pages) = convert(
            &[("Front", "", &cover), ("Grid", "", &xml)],
            &[("xl/styles.xml", styles.to_vec())],
        );
        assert_eq!(report.page_count, 5);
        assert!(pages[0].contains(">Cover<"));
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        for (i, quadrant) in order.into_iter().enumerate() {
            let sheet_page = i + 1;
            let page = sheet_page + 1;
            let svg = &pages[page - 1];
            // Excel numbers the pages of a workbook, not of each sheet.
            assert!(svg.contains(&format!(">Page {page}<")));
            for (index, (label, line)) in [
                ("NW", "UpperL"),
                ("NE", "UpperR"),
                ("SW", "LowerL"),
                ("SE", "LowerR"),
            ]
            .iter()
            .enumerate()
            {
                for text in [label, line] {
                    assert_eq!(
                        svg.matches(&format!(">{text}<")).count(),
                        usize::from(index == quadrant),
                        "{name} page {page}: {text}"
                    );
                }
            }
            if quadrant >= 2 {
                let col = if quadrant == 2 { 1 } else { 5 };
                assert!(svg.contains(&format!("cell-text-region-{page}-9-{col}\"")));
                assert!(svg.contains(&format!("clipPath id=\"cell-clip-9-{col}\"")));
            }
        }
    }
}

/// `rows` rows of 20 points with a value in A to C, on A4 landscape with half
/// an inch of margin: 523 points, 27 rows a page, since Excel prints them
/// 19.2 points high in a workbook in Calibri.
fn listing(rows: usize, setup: &str) -> String {
    let rows = (1..=rows)
        .map(|row| {
            format!(r#"<row r="{row}" ht="20" customHeight="1"><c r="A{row}"><v>{row}</v></c><c r="C{row}"><v>{row}</v></c></row>"#)
        })
        .collect::<String>();
    format!(
        r#"<worksheet>{setup}<sheetData>{rows}</sheetData><pageMargins left="0.5" right="0.5" top="0.5" bottom="0.5" header="0" footer="0"/><pageSetup paperSize="9" orientation="landscape"/></worksheet>"#
    )
}

fn regions(rows: usize, names: &str) -> Vec<String> {
    regions_of(&listing(rows, ""), names)
}

fn regions_of(sheet: &str, names: &str) -> Vec<String> {
    regions_with(sheet, &[], names)
}

fn regions_with(sheet: &str, parts: &[(&str, Vec<u8>)], names: &str) -> Vec<String> {
    let (_, pages) = convert_with_names(&[("S", "", sheet)], parts, names);
    pages
        .iter()
        .map(|page| {
            let page = page.split_once(" region ").unwrap().1;
            page.split(' ').next().unwrap().to_owned()
        })
        .collect()
}

fn name(kind: &str, range: &str) -> String {
    format!(r#"<definedName name="_xlnm.Print_{kind}" localSheetId="0">{range}</definedName>"#)
}

#[test]
fn a_print_area_of_whole_columns_goes_as_far_as_the_sheet_is_used() {
    let names = format!("<definedNames>{}</definedNames>", name("Area", "S!$A:$B"));
    assert_eq!(regions(5, &names), ["A1:B5"]);
    let names = format!("<definedNames>{}</definedNames>", name("Area", "S!$2:$3"));
    assert_eq!(regions(5, &names), ["A2:C3"]);
}

#[test]
fn title_rows_take_room_only_on_the_pages_that_repeat_them() {
    let names = format!("<definedNames>{}</definedNames>", name("Titles", "S!$1:$2"));
    assert_eq!(regions(26, &names), ["A1:C26"]);
    assert_eq!(regions(52, &names), ["A1:C27", "A28:C52"]);
    assert_eq!(regions(54, &names), ["A1:C27", "A28:C52", "A53:C54"]);
}

/// Excel's own rows come out a little lower than their stored height, by a
/// share that is not known for every font, so a print area that ends with its
/// page may be a row or two over.
#[test]
fn a_print_area_that_misses_one_page_by_a_little_is_shrunk_onto_it() {
    let regions = |rows, names: &str| {
        let styles = br#"<styleSheet><fonts><font><sz val="11"/><name val="Impact"/></font></fonts></styleSheet>"#;
        let parts = [("xl/styles.xml", styles.to_vec())];
        regions_with(&listing(rows, ""), &parts, names)
    };
    let area = |rows| {
        format!(
            "<definedNames>{}</definedNames>",
            name("Area", &format!("S!$A$1:$C${rows}"))
        )
    };
    assert_eq!(regions(28, &area(28)), ["A1:C28"]);
    // Further over is a second page, and so is a sheet whose
    // pages nobody laid out.
    assert_eq!(regions(31, &area(31)), ["A1:C26", "A27:C31"]);
    assert_eq!(regions(28, ""), ["A1:C26", "A27:C28"]);
}

#[test]
fn fitting_to_one_page_overrides_manual_breaks() {
    let breaks = r#"<rowBreaks count="1"><brk id="3" max="16383" man="1"/></rowBreaks>"#;
    let sheet = |fit: &str| {
        listing(6, "<sheetPr><pageSetUpPr fitToPage=\"1\"/></sheetPr>").replace(
            r#"orientation="landscape"/>"#,
            &format!(r#"orientation="landscape"{fit}/>{breaks}"#),
        )
    };
    assert_eq!(regions_of(&sheet(""), ""), ["A1:C6"]);
    assert_eq!(
        regions_of(&sheet(r#" fitToHeight="0""#), ""),
        ["A1:C3", "A4:C6"]
    );
}

/// Forms drawn on graph paper of narrow columns hold thousands of cells a
/// page; only the paper splits them.
#[test]
fn a_page_of_many_narrow_columns_is_not_split_by_its_number_of_cells() {
    let sheet = r#"<worksheet><sheetData><row r="1"><c r="A1"><v>1</v></c></row><row r="50"><c r="CV50"><v>1</v></c></row></sheetData><sheetFormatPr defaultRowHeight="10" customHeight="1"/><cols><col min="1" max="100" width="0.7" customWidth="1"/></cols><pageMargins left="0.2" right="0.2" top="0.2" bottom="0.2" header="0" footer="0"/><pageSetup paperSize="9" orientation="landscape"/></worksheet>"#;
    assert_eq!(regions_of(sheet, ""), ["A1:CV50"]);
}
