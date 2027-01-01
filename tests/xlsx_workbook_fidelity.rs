//! Every sheet of an XLSX workbook, with its pictures.
//!
//! `tests/fixtures/xlsx_workbook_fidelity.xlsx` is written by
//! `scripts/generate-xlsx-workbook-fixture.py`; its docstring lists what
//! each sheet holds. Each test below checks one behaviour on the converted
//! pages, so a failure names the case that regressed.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;

#[allow(dead_code)]
mod common;

use document_svg::{ConversionReport, ConvertOptions, Error, convert_bytes, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const FIXTURE: &str = "tests/fixtures/xlsx_workbook_fidelity.xlsx";

struct Converted {
    report: ConversionReport,
    pages: Vec<String>,
    _directory: TempDir,
}

fn workbook() -> &'static Converted {
    static CONVERTED: OnceLock<Converted> = OnceLock::new();
    CONVERTED.get_or_init(|| {
        let directory = TempDir::new().unwrap();
        let output = directory.path().join("out");
        let report = convert_path(FIXTURE, &output, &ConvertOptions::default()).unwrap();
        let pages = report
            .pages
            .iter()
            .map(|page| fs::read_to_string(output.join(&page.svg)).unwrap())
            .collect();
        Converted {
            report,
            pages,
            _directory: directory,
        }
    })
}

/// The page whose `<title>` is `title`.
fn page(title: &str) -> &'static str {
    let converted = workbook();
    converted
        .pages
        .iter()
        .find(|svg| svg.contains(&format!("<title>{title}</title>")))
        .unwrap_or_else(|| panic!("no page titled {title}"))
}

fn page_warnings(title: &str) -> &'static [String] {
    let converted = workbook();
    let index = converted
        .pages
        .iter()
        .position(|svg| svg.contains(&format!("<title>{title}</title>")))
        .unwrap();
    &converted.report.pages[index].warnings
}

/// The opening tag of the element carrying `data-source-id="{id}"`.
fn element<'a>(svg: &'a str, id: &str) -> &'a str {
    let needle = format!("data-source-id=\"{id}\"");
    let at = svg
        .find(&needle)
        .unwrap_or_else(|| panic!("no element {id}"));
    let start = svg[..at].rfind('<').unwrap();
    let end = at + svg[at..].find('>').unwrap();
    &svg[start..=end]
}

/// The picture of the element for `id`: the element itself, or for a
/// `<use>` of a picture written once in `<defs>`, that `<image>` (which
/// carries the data and size) with the `<use>` tag's position.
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

fn attribute(element: &str, name: &str) -> String {
    let needle = format!(" {name}=\"");
    let start = element
        .find(&needle)
        .unwrap_or_else(|| panic!("no {name} on {element}"))
        + needle.len();
    let end = element[start..].find('"').unwrap() + start;
    element[start..end].to_owned()
}

fn number(element: &str, name: &str) -> f64 {
    attribute(element, name).parse().unwrap()
}

#[test]
fn renders_every_visible_sheet_in_workbook_order() {
    let converted = workbook();
    let titles = converted
        .pages
        .iter()
        .map(|svg| {
            let start = svg.find("<title>").unwrap() + "<title>".len();
            svg[start..start + svg[start..].find("</title>").unwrap()].to_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        titles,
        [
            "Summary",
            "Pictures (1/4)",
            "Pictures (2/4)",
            "Pictures (3/4)",
            "Pictures (4/4)",
            "Revenue",
            "Gallery"
        ]
    );
}

#[test]
fn each_sheet_keeps_its_own_print_setup() {
    let sizes = workbook()
        .report
        .pages
        .iter()
        .map(|page| (page.width_points.round(), page.height_points.round()))
        .collect::<Vec<_>>();
    // A4 landscape, Letter portrait (four pages: Excel prints its default
    // columns 51.6 points wide, so that ten do not fit), the chart sheet's
    // Letter landscape, A4 portrait.
    assert_eq!(
        sizes,
        [
            (842.0, 595.0),
            (612.0, 792.0),
            (612.0, 792.0),
            (612.0, 792.0),
            (612.0, 792.0),
            (792.0, 612.0),
            (595.0, 842.0)
        ]
    );
}

#[test]
fn shows_cached_values_of_formulas_that_read_other_sheets() {
    let summary = page("Summary");
    for value in [">350<", ">0.25<", ">1200<", ">87.5<"] {
        assert!(summary.contains(value), "{value} missing");
    }
    assert!(
        !workbook()
            .report
            .warnings
            .iter()
            .any(|warning| warning.contains("could not be evaluated"))
    );
}

#[test]
fn leaves_hidden_sheets_out_as_excel_prints_and_says_so() {
    let converted = workbook();
    assert!(converted.pages.iter().all(
        |svg| !svg.contains("<title>Hidden</title>") && !svg.contains("<title>Archive</title>")
    ));
    let warnings = &converted.report.warnings;
    assert!(warnings.iter().any(|warning| warning
        == "worksheet Hidden is hidden in the workbook and was not printed, as in Excel"));
    assert!(warnings.iter().any(|warning| warning
        == "worksheet Archive is veryHidden in the workbook and was not printed, as in Excel"));
    // Formulas on the printed sheets still read the hidden ones' values.
    assert!(page("Summary").contains(">0.25<"));
    assert!(
        page_warnings("Summary")
            .iter()
            .all(|warning| !warning.contains("hidden"))
    );
}

#[test]
fn places_pictures_by_their_one_two_cell_and_absolute_anchors() {
    let pictures = page("Pictures (1/4)");
    // Column A is 20 characters wide, 112.8 pt on paper; rows of 15 pt are
    // 14.52 pt there. Pictures follow the cells.
    let png = picture(pictures, "PNG picture");
    let png = png.as_str();
    assert!(png.contains("data:image/png;base64,"));
    assert_eq!(
        (
            number(png, "x"),
            number(png, "y"),
            number(png, "width"),
            number(png, "height")
        ),
        (112.8, 19.32, 85.94286, 58.08)
    );
    assert_eq!(attribute(png, "aria-label"), "Quadrant PNG");
    let jpeg = picture(pictures, "JPEG picture");
    let jpeg = jpeg.as_str();
    assert!(jpeg.contains("data:image/jpeg;base64,"));
    // B9:D14, two columns by five rows.
    assert_eq!(
        (number(jpeg, "width"), number(jpeg, "height")),
        (103.2, 72.6)
    );
    let gif = picture(pictures, "GIF picture");
    let gif = gif.as_str();
    assert!(gif.contains("data:image/gif;base64,"));
    assert_eq!((number(gif, "x"), number(gif, "y")), (429.71429, 29.04));
}

#[test]
fn crops_pictures_with_src_rect() {
    let pictures = page("Pictures (1/4)");
    let cropped = element(pictures, "Cropped picture");
    // A quarter is cut from each side: the picture is drawn twice as wide
    // and clipped back to the anchor, 48 pt or 51.6 on paper.
    assert_eq!(
        (number(cropped, "x"), number(cropped, "width")),
        (87.0, 103.2)
    );
    let clip = attribute(cropped, "clip-path");
    let clip_id = &clip["url(#".len()..clip.len() - 1];
    let definition = &pictures[pictures
        .find(&format!("<clipPath id=\"{clip_id}\""))
        .unwrap()..];
    assert!(
        common::absolute(&definition[..200])
            .contains("M 112.8 222.6 L 164.4 222.6 L 164.4 280.68 L 112.8 280.68 Z"),
        "{}",
        &definition[..200]
    );
}

#[test]
fn rotates_and_flips_pictures() {
    let pictures = page("Pictures (1/4)");
    let rotation = pictures
        .find("data-content-kind=\"drawing-rotation\" data-source-id=\"Rotated picture\"")
        .map(|at| &pictures[pictures[..at].rfind("<g").unwrap()..at])
        .expect("rotated picture group");
    assert!(
        rotation.contains("matrix(0 1 -1 0 509.05143 197.50857)"),
        "{rotation}"
    );
    let flipped = element(pictures, "Flipped picture");
    assert_eq!(
        attribute(flipped, "transform"),
        "matrix(-1 0 0 1 621.14286 0)"
    );
}

#[test]
fn converts_metafiles_and_prefers_the_svg_of_an_svg_picture() {
    let pictures = page("Pictures (1/4)");
    for name in ["EMF picture", "WMF picture"] {
        let image = element(pictures, name);
        assert_eq!(
            attribute(image, "data-content-kind"),
            "converted-metafile-image"
        );
        assert!(image.contains("data:image/svg+xml;base64,"), "{name}");
    }
    let svg = element(pictures, "SVG picture");
    assert!(svg.contains("data:image/svg+xml;base64,"));
    assert_eq!(attribute(svg, "data-content-kind"), "drawing-image");
}

#[test]
fn draws_a_worksheet_chart_across_page_breaks() {
    assert!(page("Pictures (1/4)").contains(">Revenue by region<"));
    assert!(page("Pictures (3/4)").contains(">West<"));
}

#[test]
fn draws_groups_with_their_members_scaled_into_the_anchor() {
    let summary = page("Summary");
    // The group was resized to half its children's extent; its anchor
    // spans G2:J6, on paper x 382.08 to 536.88 (column A is 124.08 pt, the
    // rest 51.6) and y 19.32 to 77.4. Each member takes its half.
    let ellipse = element(summary, "Group ellipse");
    let square = element(summary, "Group square");
    assert_eq!(
        attribute(&common::absolute(ellipse), "d"),
        "M 382.08 48.36 A 38.7 29.04 0 1 0 459.48 48.36 A 38.7 29.04 0 1 0 382.08 48.36 Z"
    );
    assert_eq!(
        attribute(&common::absolute(square), "d"),
        "M 459.48 19.32 L 536.88 19.32 L 536.88 77.4 L 459.48 77.4 Z"
    );
}

#[test]
fn applies_the_default_shape_style_excel_writes() {
    let summary = page("Summary");
    let shape = element(summary, "Default shape");
    assert_eq!(attribute(shape, "fill"), "#4472C4");
    // `<a:shade val="50000"/>` of the first accent, as Excel draws it.
    assert_eq!(attribute(shape, "stroke"), "#2F528F");
    let label = summary.find(">Default</tspan>").unwrap();
    let text = &summary[summary[..label].rfind("<text").unwrap()..label];
    assert!(text.contains("fill=\"#FFFFFF\""), "{text}");
}

#[test]
fn draws_connectors_with_their_flip_and_arrowhead() {
    let summary = page("Summary");
    let connector = element(summary, "Arrow connector");
    assert_eq!(attribute(connector, "stroke"), "#C00000");
    // Flipped vertically: unflipped it would run from (382.08, 106.44) down to
    // (536.88, 150); the flip is written into the coordinates. The line ends
    // inside its arrowhead.
    assert_eq!(
        attribute(&common::absolute(connector), "d"),
        "M 382.08 150 L 531.826 107.862"
    );
    let head = summary
        .find("data-content-kind=\"drawing-arrowhead\" data-source-id=\"Arrow connector\"")
        .map(|at| &summary[summary[..at].rfind("<path").unwrap()..at])
        .expect("arrowhead");
    assert!(
        common::absolute(head).contains("d=\"M 536.88 106.44 L "),
        "{head}"
    );
}

#[test]
fn draws_the_fallback_of_an_excel_2016_chart_and_says_so() {
    let summary = page("Summary");
    assert!(
        summary.contains("This chart isn&apos;t available")
            || summary.contains("This chart isn't available")
    );
    assert!(page_warnings("Summary").iter().any(|warning| warning
        == "chart Waterfall chart uses an Excel 2016 chart type (chartex), which is not rendered; its fallback was drawn instead"));
}

#[test]
fn draws_text_boxes() {
    let summary = page("Summary");
    assert!(summary.contains(">Figures in USD thousands.</tspan>"));
    assert!(summary.contains(">Hidden sheets feed B4:B6.</tspan>"));
}

#[test]
fn draws_the_header_with_its_picture_and_page_number() {
    let summary = page("Summary");
    assert!(summary.contains(">Quarterly summary</tspan>"));
    assert!(summary.contains(">Page 1</tspan>"));
    let picture = &summary[summary
        .find("data-content-kind=\"page-header-image\"")
        .unwrap()
        - 400..];
    let picture = &picture[picture.find("<image").unwrap()..];
    // 48 x 24 pt at the left margin, 0.3 in from the top.
    assert!(
        picture.contains("x=\"36\" y=\"21.6\" width=\"48\" height=\"24\""),
        "{}",
        &picture[..300]
    );
}

#[test]
fn tiles_the_sheet_background_from_a1() {
    let summary = page("Summary");
    assert!(summary.contains("<pattern id=\"sheet-background-1\""));
    assert!(summary.contains("fill=\"url(#sheet-background-1)\""));
}

#[test]
fn prints_a_chart_sheet_as_a_full_page_chart_without_a_grid() {
    let chart = page("Revenue");
    assert!(chart.contains(">Quarterly revenue<"));
    assert!(!chart.contains("data-content-kind=\"grid\""));
    assert!(!chart.contains("cell-text"));
}

#[test]
fn draws_pictures_placed_in_cells() {
    let gallery = page("Gallery");
    let first = element(gallery, "Gallery!B2");
    assert_eq!(attribute(first, "data-content-kind"), "cell-picture");
    assert_eq!(attribute(first, "aria-label"), "Placed quadrant picture");
    // B2 is 58.08 pt high on paper; the 80 x 60 px picture fits its height,
    // centred.
    assert_eq!(
        (number(first, "width"), number(first, "height")),
        (74.84444, 56.13333)
    );
    let second = element(gallery, "Gallery!B3");
    assert_eq!(number(second, "width"), number(second, "height"));
    assert!(!gallery.contains("#VALUE!"));
    assert!(page_warnings("Gallery").iter().any(|warning| warning
        == "cell Gallery!B4 shows the web picture https://example.com/logo.png (IMAGE()), which was not fetched"));
}

// ------------------------------------------------- small synthetic cases

fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    for (name, content) in entries {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn page_limit_counts_the_chart_and_all_picture_pages_but_not_hidden_sheets() {
    let input = fs::read(FIXTURE).unwrap();
    let convert = |max_pages| {
        let options = ConvertOptions {
            max_pages,
            ..Default::default()
        };
        let mut pages = Vec::new();
        let report = convert_bytes("book.xlsx", &input, &options, Default::default(), |page| {
            pages.push(page.svg);
            Ok(())
        })?;
        Ok::<_, Error>((report, pages))
    };
    // Six sheets, four visible, seven pages.
    let (report, pages) = convert(7).unwrap();
    assert_eq!(report.page_count, 7);
    // convert_bytes sorts warnings; convert_path retains document order.
    let mut expected_warnings = workbook().report.warnings.clone();
    expected_warnings.sort();
    assert_eq!(report.warnings, expected_warnings);
    assert!(pages == workbook().pages, "the page budget changed an SVG");
    assert!(matches!(convert(6), Err(Error::LimitExceeded(_))));
}

#[test]
fn a_hidden_formula_source_is_read_but_does_not_spend_a_page() {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let output = temporary.path().join("out");
    let options = ConvertOptions {
        max_pages: 1,
        ..Default::default()
    };
    let write = |state: &str| {
        let xml = format!(
            r#"<workbook xmlns:r="r"><sheets><sheet name="Data" sheetId="1" state="veryHidden" r:id="a"/><sheet name="Main" sheetId="2" state="{state}" r:id="b"/></sheets></workbook>"#
        );
        make_zip(&input, &[
            ("xl/workbook.xml", xml.as_bytes()),
            ("xl/_rels/workbook.xml.rels", br#"<Relationships><Relationship Id="a" Type="worksheet" Target="worksheets/data.xml"/><Relationship Id="b" Type="worksheet" Target="worksheets/main.xml"/></Relationships>"#),
            ("xl/worksheets/data.xml", br#"<worksheet><sheetData><row r="1"><c r="A1"><v>41</v></c></row></sheetData></worksheet>"#),
            ("xl/worksheets/main.xml", br#"<worksheet><sheetData><row r="1"><c r="A1"><f>Data!A1+1</f></c></row></sheetData></worksheet>"#),
        ]);
    };
    write("visible");
    let report = convert_path(&input, &output, &options).unwrap();
    assert_eq!(report.page_count, 1);
    assert!(
        report
            .warnings
            .iter()
            .any(|s| s.contains("Data is veryHidden"))
    );
    let page = fs::read_to_string(output.join(&report.pages[0].svg)).unwrap();
    assert!(page.contains(">42</tspan>"));

    // No visible sheet: the fallback prints both, so reject before the first page.
    write("hidden");
    let bytes = fs::read(&input).unwrap();
    let result = convert_bytes("book.xlsx", &bytes, &options, Default::default(), |_| {
        panic!("unexpected page")
    });
    assert!(matches!(result, Err(Error::LimitExceeded(_))));
    let report = convert_path(
        &input,
        temporary.path().join("all"),
        &ConvertOptions {
            max_pages: 2,
            ..options
        },
    )
    .unwrap();
    assert_eq!(report.page_count, 2);
}

#[test]
fn hidden_sheets_still_count_towards_the_workbook_input_limit() {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let hidden = r#"<sheet name="Data" state="hidden" r:id="a"/>"#.repeat(10_000);
    let xml = format!(
        r#"<workbook xmlns:r="r"><sheets>{hidden}<sheet name="Main" r:id="b"/></sheets></workbook>"#
    );
    // A repeated declaration still spends the input budget. No hidden part
    // is needed: none of those sheets is referenced or printed.
    make_zip(&input, &[
        ("xl/workbook.xml", xml.as_bytes()),
        ("xl/_rels/workbook.xml.rels", br#"<Relationships><Relationship Id="b" Type="worksheet" Target="worksheets/main.xml"/></Relationships>"#),
        ("xl/worksheets/main.xml", b"<worksheet><sheetData/></worksheet>"),
    ]);
    let options = ConvertOptions {
        max_pages: 1,
        ..Default::default()
    };
    let result = convert_path(&input, temporary.path().join("out"), &options);
    assert!(matches!(result, Err(Error::LimitExceeded(message)) if message.contains("10000")));

    let raised = ConvertOptions {
        max_pages: 10_001,
        ..options
    };
    let report = convert_path(&input, temporary.path().join("raised"), &raised).unwrap();
    assert_eq!(report.page_count, 1);
}

fn convert_single_sheet(sheet: &str, extra: &[(&str, &[u8])]) -> (String, Vec<String>) {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let mut entries: Vec<(&str, &[u8])> = vec![
        (
            "xl/workbook.xml",
            br#"<workbook xmlns:r="r"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            br#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
        ),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ];
    entries.extend_from_slice(extra);
    make_zip(&input, &entries);
    let output = temporary.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    (
        fs::read_to_string(output.join("page-0001.svg")).unwrap(),
        report.warnings,
    )
}

#[test]
fn shows_error_values_with_one_hash() {
    let (svg, _) = convert_single_sheet(
        r#"<worksheet><sheetData><row r="1"><c r="A1" t="e"><f>1/0</f><v>#DIV/0!</v></c><c r="B1" t="e"><v>N/A</v></c></row></sheetData></worksheet>"#,
        &[],
    );
    assert!(svg.contains(">#DIV/0!</tspan>"));
    assert!(!svg.contains("##DIV/0!"));
    assert!(svg.contains(">#N/A</tspan>"));
}

#[test]
fn warns_about_a_metafile_it_cannot_convert_and_draws_a_placeholder() {
    let (svg, warnings) = convert_single_sheet(
        r#"<worksheet xmlns:r="r"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>x</t></is></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#,
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                br#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#,
            ),
            (
                "xl/drawings/drawing1.xml",
                br#"<xdr:wsDr xmlns:xdr="xdr" xmlns:a="a" xmlns:r="r"><xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="635000" cy="381000"/><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="2" name="Logo"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId1"/></xdr:blipFill><xdr:spPr/></xdr:pic><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#,
            ),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                br#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.emf"/></Relationships>"#,
            ),
            ("xl/media/image1.emf", b"not a metafile"),
        ],
    );
    assert!(svg.contains("data-content-kind=\"unsupported-image-placeholder\""));
    assert!(svg.contains(">Logo (not rendered)</tspan>"));
    assert!(!svg.contains("data:image/x-emf"));
    assert!(
        warnings.iter().any(|warning| warning
            .starts_with("picture xl/media/image1.emf uses EMF but conversion failed")),
        "{warnings:?}"
    );
}

#[test]
fn warns_about_smart_art_it_does_not_draw() {
    let (_, warnings) = convert_single_sheet(
        r#"<worksheet xmlns:r="r"><sheetData/><drawing r:id="rId1"/></worksheet>"#,
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                br#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#,
            ),
            (
                "xl/drawings/drawing1.xml",
                br#"<xdr:wsDr xmlns:xdr="xdr" xmlns:a="a" xmlns:r="r"><xdr:twoCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>5</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Process"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/diagram"/></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#,
            ),
        ],
    );
    assert!(warnings.iter().any(|warning| warning
        == "SmartArt graphic Process (http://schemas.openxmlformats.org/drawingml/2006/diagram) is not rendered"));
}

#[test]
fn warns_when_a_header_has_no_page_to_sit_on() {
    let (svg, warnings) = convert_single_sheet(
        r#"<worksheet><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><headerFooter><oddHeader>&amp;CReport</oddHeader></headerFooter></worksheet>"#,
        &[],
    );
    assert!(!svg.contains(">Report<"));
    assert!(warnings.iter().any(|warning| warning
        == "header and footer of Data were not drawn: the sheet has no page setup to place them on"));
}

#[test]
fn numbers_pages_from_first_page_number_and_warns_about_the_date() {
    let (svg, warnings) = convert_single_sheet(
        r#"<worksheet><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><pageMargins left="0.5" right="0.5" top="1" bottom="1" header="0.5" footer="0.5"/><pageSetup paperSize="9" firstPageNumber="7" useFirstPageNumber="1"/><headerFooter><oddFooter>&amp;LPrinted &amp;D&amp;RPage &amp;P of &amp;N</oddFooter></headerFooter></worksheet>"#,
        &[],
    );
    assert!(svg.contains(">Page 7 of 1</tspan>"));
    assert!(svg.contains(">Printed </tspan>"));
    assert!(
        warnings.iter().any(|warning| warning
            == "header/footer field &D (print date) of worksheet Data was left empty")
    );
}
