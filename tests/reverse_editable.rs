//! `reverse --editable`: each target is parsed back after it is written, so
//! these tests check what an Office application or draw.io would find in it,
//! not only that a file was produced.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use base64::Engine;
use document_svg::{ConvertOptions, Error, ReverseOptions, convert_path, svg_to_document};
use resvg::usvg::roxmltree;
use tempfile::TempDir;
use zip::ZipArchive;

const DRAWINGML: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

fn editable() -> ReverseOptions {
    ReverseOptions {
        editable: true,
        ..ReverseOptions::default()
    }
}

fn write(temporary: &TempDir, name: &str, svg: &str) -> PathBuf {
    let path = temporary.path().join(name);
    fs::write(&path, svg).unwrap();
    path
}

fn zip_part(path: &Path, name: &str) -> String {
    let mut archive = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    let mut part = archive.by_name(name).unwrap();
    let mut text = String::new();
    part.read_to_string(&mut text).unwrap();
    text
}

fn zip_names(path: &Path) -> Vec<String> {
    let mut archive = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    (0..archive.len())
        .map(|index| {
            archive
                .by_index(index)
                .unwrap()
                .name()
                .unwrap()
                .into_owned()
        })
        .collect()
}

/// Every element with this local name, after the XML has been parsed.
fn elements<'a>(document: &'a roxmltree::Document<'a>, name: &str) -> Vec<roxmltree::Node<'a, 'a>> {
    document
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == name)
        .collect()
}

fn texts(document: &roxmltree::Document<'_>, name: &str) -> String {
    elements(document, name)
        .iter()
        .filter_map(|node| node.text())
        .collect::<Vec<_>>()
        .join("")
}

fn tiny_png() -> String {
    let mut bytes = Vec::new();
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 30, 255]));
    image::DynamicImage::ImageRgba8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// A page with one of each thing the reader rebuilds, and one it cannot.
fn mixed_page() -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="400pt" height="300pt" viewBox="0 0 400 300">
<defs><filter id="blur"><feGaussianBlur stdDeviation="2"/></filter>
<linearGradient id="fade" x1="0" x2="1"><stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff"/></linearGradient></defs>
<rect id="box" x="20" y="20" width="120" height="60" rx="8" fill="#336699" stroke="#000000" stroke-width="2"/>
<ellipse cx="260" cy="50" rx="50" ry="30" fill="url(#fade)"/>
<path d="M 20 120 C 60 100 100 140 140 120 Z" fill="#00aa00"/>
<line x1="140" y1="50" x2="210" y2="50" stroke="#333333" stroke-dasharray="4 2"/>
<text x="20" y="200" font-family="Helvetica Bold" font-size="14">Quarterly <tspan font-style="italic">results</tspan></text>
<text x="20" y="220" font-family="Arial" font-size="14">Second line</text>
<image x="300" y="150" width="40" height="40" href="data:image/png;base64,{png}"/>
<circle cx="80" cy="260" r="20" fill="#cc0000" filter="url(#blur)"/>
</svg>"##,
        png = tiny_png()
    )
}

#[test]
fn rebuilds_a_pptx_slide_as_shapes_text_and_pictures() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "page.svg", &mixed_page());
    let output = temporary.path().join("page.pptx");

    let report = svg_to_document(&input, &output, &editable()).unwrap();

    let summary = report.editable.as_ref().expect("editable summary");
    assert_eq!(summary.pages_rebuilt, 1);
    assert_eq!(summary.pages_kept_as_pictures, 0);
    assert!(summary.shapes >= 3, "{summary:?}");
    assert_eq!(summary.connectors, 1, "{summary:?}");
    assert!(summary.text_boxes >= 1, "{summary:?}");
    assert_eq!(summary.images, 1, "{summary:?}");
    assert_eq!(summary.element_pictures, 1, "{summary:?}");
    assert!(
        summary
            .picture_reasons
            .keys()
            .any(|reason| reason.contains("filter")),
        "{summary:?}"
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("not reconstructed")),
        "{:?}",
        report.warnings
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("stayed pictures and are not editable")),
        "{:?}",
        report.warnings
    );

    let slide = zip_part(&output, "ppt/slides/slide1.xml");
    let document = roxmltree::Document::parse(&slide).unwrap();
    let geometry = elements(&document, "prstGeom")
        .iter()
        .filter_map(|node| node.attribute("prst"))
        .collect::<Vec<_>>();
    assert!(geometry.contains(&"roundRect"), "{geometry:?}");
    assert!(geometry.contains(&"ellipse"), "{geometry:?}");
    assert!(geometry.contains(&"line"), "{geometry:?}");
    assert_eq!(elements(&document, "custGeom").len(), 1);
    assert_eq!(elements(&document, "gradFill").len(), 1);
    assert_eq!(elements(&document, "cxnSp").len(), 1);
    assert_eq!(elements(&document, "custDash").len(), 1);
    let words = texts(&document, "t");
    assert!(words.contains("Quarterly results"), "{words}");
    assert!(words.contains("Second line"), "{words}");
    // "Helvetica Bold" is read as Helvetica, set bold.
    let runs = elements(&document, "rPr");
    assert!(runs.iter().any(|run| run.attribute("b") == Some("1")));
    assert!(runs.iter().any(|run| run.attribute("i") == Some("1")));
    let latin = elements(&document, "latin")
        .iter()
        .filter_map(|node| node.attribute("typeface"))
        .collect::<Vec<_>>();
    assert!(latin.contains(&"Helvetica"), "{latin:?}");
    // The image and the filtered circle are pictures; only the circle says
    // why it was not rebuilt.
    let pictures = elements(&document, "pic");
    assert_eq!(pictures.len(), 2);
    assert!(elements(&document, "cNvPr").iter().any(|node| {
        node.attribute("descr")
            .is_some_and(|descr| descr.starts_with("Kept as a picture"))
    }),);
    let names = zip_names(&output);
    assert!(
        names
            .iter()
            .any(|name| name.starts_with("ppt/media/") && name.ends_with(".png"))
    );

    // The package opens as a presentation again.
    let back = convert_path(
        &output,
        temporary.path().join("back"),
        &ConvertOptions::default(),
    )
    .unwrap();
    assert_eq!(back.page_count, 1);
}

#[test]
fn the_weight_of_a_font_that_stands_in_is_not_that_of_the_text() {
    let temporary = TempDir::new().unwrap();
    let page = |weight: &str| {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><text x="10" y="40" font-family="HGPｺﾞｼｯｸE, sans-serif" font-size="20" {weight}>見出し</text></svg>"#
        );
        let input = write(&temporary, "page.svg", &svg);
        let output = temporary.path().join(format!("{}.pptx", weight.len()));
        svg_to_document(&input, &output, &editable()).unwrap();
        zip_part(&output, "ppt/slides/slide1.xml")
    };
    assert!(page(r#"font-weight="700""#).contains(r#" b="1""#));
    let stands_in = page(r#"style="font-weight:700;font-synthesis:none""#);
    assert!(stands_in.contains("見出し") && !stands_in.contains(r#" b="1""#));
}

#[test]
fn rebuilds_docx_text_as_paragraphs_over_the_vector_art() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "page.svg", &mixed_page());
    let output = temporary.path().join("page.docx");

    let report = svg_to_document(&input, &output, &editable()).unwrap();

    let summary = report.editable.as_ref().unwrap();
    assert_eq!(summary.pages_rebuilt, 1);
    assert!(summary.paragraphs >= 1, "{summary:?}");
    assert_eq!(summary.images, 1, "{summary:?}");
    // The page's art is a picture, and the report says so as a picture, not
    // as an approximation.
    assert_eq!(summary.background_pictures, 1, "{summary:?}");
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("stayed one picture behind the editable text")),
        "{:?}",
        report.warnings
    );
    assert!(
        !report
            .warnings
            .iter()
            .any(|warning| warning.starts_with("nothing stayed a picture")),
        "{:?}",
        report.warnings
    );

    let body = zip_part(&output, "word/document.xml");
    let document = roxmltree::Document::parse(&body).unwrap();
    let words = texts(&document, "t");
    assert!(words.contains("Quarterly results"), "{words}");
    assert!(words.contains("Second line"), "{words}");
    // The art sits behind the text; the image is anchored where it was drawn.
    let anchors = elements(&document, "anchor");
    assert_eq!(anchors.len(), 2);
    assert!(
        anchors
            .iter()
            .any(|node| node.attribute("behindDoc") == Some("1"))
    );
    // The text was cut out of the art, so it is not drawn twice.
    let names = zip_names(&output);
    let art = names
        .iter()
        .find(|name| name.starts_with("word/media/") && name.ends_with(".svg"))
        .expect("art picture");
    let art = zip_part(&output, art);
    assert!(!art.contains("Quarterly"));
    assert!(art.contains("<rect"));

    let back = convert_path(
        &output,
        temporary.path().join("back"),
        &ConvertOptions::default(),
    )
    .unwrap();
    assert!(back.page_count >= 1);
}

#[test]
fn rebuilds_cells_from_a_worksheet_the_converter_drew() {
    let temporary = TempDir::new().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/source/sample.xlsx");
    let pages = temporary.path().join("pages");
    convert_path(&source, &pages, &ConvertOptions::default()).unwrap();
    let output = temporary.path().join("rebuilt.xlsx");

    let report = svg_to_document(&pages, &output, &editable()).unwrap();

    // The sample workbook may gain sheets; what matters is that its
    // worksheets come back as sheets of the same names, in its order.
    let sheet_names = |path: &Path| {
        let workbook = zip_part(path, "xl/workbook.xml");
        let workbook = roxmltree::Document::parse(&workbook).unwrap();
        elements(&workbook, "sheet")
            .iter()
            .filter_map(|node| node.attribute("name"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let source_sheets = sheet_names(&source);
    assert!(
        source_sheets.starts_with(&["Income statement".to_owned(), "Q3 sales".to_owned()]),
        "{source_sheets:?}"
    );

    let summary = report.editable.as_ref().unwrap();
    assert!(summary.cells > 100, "{summary:?}");
    assert!(summary.pages_rebuilt >= 2, "{summary:?}");

    let sheets = sheet_names(&output);
    let rebuilt = sheets
        .iter()
        .filter(|name| source_sheets.contains(name))
        .collect::<Vec<_>>();
    let expected = source_sheets
        .iter()
        .filter(|name| sheets.contains(name))
        .collect::<Vec<_>>();
    assert_eq!(rebuilt, expected, "sheets out of order: {sheets:?}");
    assert_eq!(&sheets[..2], &source_sheets[..2], "{sheets:?}");
    // Any other sheet is a page kept as a picture, and is counted as one.
    let pictures = sheets
        .iter()
        .filter(|name| !source_sheets.contains(name))
        .count();
    assert_eq!(
        pictures, summary.pages_kept_as_pictures,
        "{sheets:?} {summary:?}"
    );

    let sheet = zip_part(&output, "xl/worksheets/sheet1.xml");
    let sheet = roxmltree::Document::parse(&sheet).unwrap();
    let cells = elements(&sheet, "c");
    let first = cells
        .iter()
        .find(|cell| cell.attribute("r") == Some("A1"))
        .unwrap();
    assert_eq!(first.attribute("t"), Some("inlineStr"));
    assert!(texts(&sheet, "t").contains("income statement"));
    // Figures come back as numbers with a number format, not as text.
    assert!(cells.iter().any(|cell| cell.attribute("t").is_none()
        && cell.children().any(|child| child.has_tag_name((
            "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
            "v"
        )))));
    // Merged cells come back as the workbook had them, whatever they are.
    let merges = |sheet: &roxmltree::Document<'_>| {
        let mut refs = elements(sheet, "mergeCell")
            .iter()
            .filter_map(|merge| merge.attribute("ref"))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        refs.sort();
        refs
    };
    let source_sheet = zip_part(&source, "xl/worksheets/sheet1.xml");
    let source_sheet = roxmltree::Document::parse(&source_sheet).unwrap();
    assert_eq!(merges(&sheet), merges(&source_sheet));
    assert!(elements(&sheet, "col").len() >= 7);
    let styles = zip_part(&output, "xl/styles.xml");
    assert!(roxmltree::Document::parse(&styles).is_ok());
    assert!(styles.contains("<numFmt "));

    // Each sheet prints as it did: the same paper, orientation, margins,
    // centring and print titles, so the same cell ranges land on the same
    // pages.
    let page_setup = |path: &Path, number: usize| {
        let sheet = zip_part(path, &format!("xl/worksheets/sheet{number}.xml"));
        let sheet = roxmltree::Document::parse(&sheet).unwrap();
        let attribute = |name: &str, key: &str| {
            elements(&sheet, name)
                .first()
                .and_then(|node| node.attribute(key))
                .map(str::to_owned)
        };
        (
            attribute("pageSetup", "paperSize"),
            attribute("pageSetup", "orientation"),
            attribute("pageMargins", "top"),
            attribute("printOptions", "horizontalCentered"),
        )
    };
    for number in [1, 2] {
        assert_eq!(
            page_setup(&output, number),
            page_setup(&source, number),
            "sheet {number}"
        );
    }
    let print_titles = |path: &Path| {
        let workbook = zip_part(path, "xl/workbook.xml");
        let workbook = roxmltree::Document::parse(&workbook).unwrap();
        let mut titles = elements(&workbook, "definedName")
            .iter()
            .filter(|node| node.attribute("name") == Some("_xlnm.Print_Titles"))
            .filter_map(|node| node.text())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        titles.sort();
        titles
    };
    assert_eq!(print_titles(&output), print_titles(&source));
    assert!(!print_titles(&output).is_empty());

    let back = convert_path(
        &output,
        temporary.path().join("back"),
        &ConvertOptions::default(),
    )
    .unwrap();
    let printed = |directory: &Path, pages: &[document_svg::PageReport]| {
        pages
            .iter()
            .filter_map(|page| {
                let svg = fs::read_to_string(directory.join(&page.svg)).unwrap();
                let document = roxmltree::Document::parse(&svg).unwrap();
                elements(&document, "g")
                    .iter()
                    .find(|node| node.attribute("data-content-kind") == Some("worksheet-region"))
                    .and_then(|node| node.attribute("data-source-id"))
                    .map(str::to_owned)
            })
            .filter(|range| {
                source_sheets[..2]
                    .iter()
                    .any(|name| range.starts_with(&format!("{name}!")))
            })
            .collect::<Vec<_>>()
    };
    let original = convert_path(
        &source,
        temporary.path().join("original"),
        &ConvertOptions::default(),
    )
    .unwrap();
    let original_ranges = printed(&temporary.path().join("original"), &original.pages);
    assert!(original_ranges.len() >= 3, "{original_ranges:?}");
    assert_eq!(
        printed(&temporary.path().join("back"), &back.pages),
        original_ranges
    );
}

/// A page that no workbook drew: a filled header, a small table of ruled
/// cells, a labelled rounded box, an ellipse, an image and a blurred circle.
fn report_page() -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="400pt" height="300pt" viewBox="0 0 400 300">
<defs><filter id="blur"><feGaussianBlur stdDeviation="2"/></filter></defs>
<rect width="400" height="40" fill="#0b2545"/>
<text x="20" y="26" font-family="Arial" font-size="16" font-weight="bold" fill="#ffffff">Quarterly report</text>
<rect x="20" y="60" width="200" height="20" fill="#dde5ee" stroke="#333333"/>
<rect x="20" y="80" width="200" height="20" fill="none" stroke="#333333"/>
<line x1="120" y1="60" x2="120" y2="100" stroke="#333333"/>
<text x="26" y="74" font-family="Arial" font-size="10">Item</text>
<text x="214" y="74" font-family="Arial" font-size="10" text-anchor="end">Qty</text>
<text x="26" y="94" font-family="Arial" font-size="10">Licences</text>
<text x="214" y="94" font-family="Arial" font-size="10" text-anchor="end">1,250</text>
<rect x="250" y="60" width="120" height="40" rx="8" fill="#336699" stroke="#000000"/>
<text x="310" y="84" font-family="Arial" font-size="12" text-anchor="middle" fill="#ffffff">Approved</text>
<ellipse cx="80" cy="180" rx="50" ry="30" fill="#00aa00"/>
<image x="300" y="150" width="40" height="40" href="data:image/png;base64,{png}"/>
<circle cx="250" cy="250" r="20" fill="#cc0000" filter="url(#blur)"/>
</svg>"##,
        png = tiny_png()
    )
}

/// Each text line's anchor point, by its text.
fn text_points(svg: &str) -> Vec<(String, f64, f64)> {
    let document = roxmltree::Document::parse(svg).unwrap();
    let mut points = Vec::new();
    for node in document
        .descendants()
        .filter(|node| node.has_tag_name("text"))
    {
        let text = node
            .descendants()
            .filter(|node| node.is_text())
            .filter_map(|node| node.text())
            .collect::<String>();
        let number = |name: &str| {
            node.attribute(name)
                .and_then(|value| value.parse::<f64>().ok())
        };
        let mut offset = (0.0, 0.0);
        for ancestor in node.ancestors() {
            if let Some(transform) = ancestor.attribute("transform")
                && let Some(values) = transform
                    .strip_prefix("matrix(")
                    .and_then(|rest| rest.strip_suffix(')'))
            {
                let values = values
                    .split([' ', ','])
                    .filter(|part| !part.is_empty())
                    .map(|part| part.parse::<f64>().unwrap())
                    .collect::<Vec<_>>();
                offset.0 += values[4];
                offset.1 += values[5];
            }
        }
        if let (Some(x), Some(y)) = (number("x"), number("y"))
            && !text.trim().is_empty()
        {
            points.push((text.trim().to_owned(), x + offset.0, y + offset.1));
        }
    }
    points
}

#[test]
fn rebuilds_pages_that_are_not_worksheets_as_cells_and_drawings_in_xlsx() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "page.svg", &report_page());
    let output = temporary.path().join("page.xlsx");

    let report = svg_to_document(&input, &output, &editable()).unwrap();

    let summary = report.editable.as_ref().unwrap();
    assert_eq!(summary.pages_rebuilt, 1, "{summary:?}");
    assert_eq!(summary.pages_kept_as_pictures, 0, "{summary:?}");
    // The heading and the table's four values are cells; the label over
    // the rounded box is a text box, since cells sit under drawings.
    assert_eq!(summary.cells, 5, "{summary:?}");
    assert_eq!(summary.text_boxes, 1, "{summary:?}");
    assert_eq!(summary.shapes, 2, "{summary:?}");
    assert_eq!(summary.images, 1, "{summary:?}");
    assert_eq!(summary.element_pictures, 1, "{summary:?}");
    assert!(
        summary.picture_reasons.contains_key("filter effect"),
        "{summary:?}"
    );
    assert!(
        !report
            .warnings
            .iter()
            .any(|warning| warning.contains("rebuilt no page")),
        "{:?}",
        report.warnings
    );

    let sheet = zip_part(&output, "xl/worksheets/sheet1.xml");
    let styles = zip_part(&output, "xl/styles.xml");
    let workbook = zip_part(&output, "xl/workbook.xml");
    // Values in cells: the number is a number, shown as it was.
    assert!(sheet.contains(">Quarterly report</t>"), "{sheet}");
    assert!(sheet.contains(">Licences</t>"), "{sheet}");
    assert!(sheet.contains("<v>1250</v>"), "{sheet}");
    assert!(styles.contains(r##"formatCode="#,##0""##), "{styles}");
    assert!(sheet.contains("<mergeCell "), "{sheet}");
    // The header's and the table head's fills, and the rules as borders.
    assert!(styles.contains(r#"<fgColor rgb="FF0B2545"/>"#), "{styles}");
    assert!(styles.contains(r#"<fgColor rgb="FFDDE5EE"/>"#), "{styles}");
    assert!(
        styles.contains(r#"style="thin"><color rgb="FF333333"/>"#),
        "{styles}"
    );
    assert!(styles.contains(r#"horizontal="right""#), "{styles}");
    // The sheet prints as the page: paper its size, the whole grid.
    assert!(sheet.contains(r#"<pageSetUpPr fitToPage="1"/>"#), "{sheet}");
    assert!(
        sheet.contains(r#"paperWidth="300.00pt" paperHeight="400.00pt""#),
        "{sheet}"
    );
    assert!(sheet.contains(r#"orientation="landscape""#), "{sheet}");
    assert!(workbook.contains("_xlnm.Print_Area"), "{workbook}");

    let drawing = zip_part(&output, "xl/drawings/drawing1.xml");
    assert!(!drawing.contains("absoluteAnchor"), "{drawing}");
    assert_eq!(
        drawing.matches("<xdr:twoCellAnchor").count(),
        5,
        "{drawing}"
    );
    assert!(drawing.contains(r#"prst="roundRect""#), "{drawing}");
    assert!(drawing.contains(r#"prst="ellipse""#), "{drawing}");
    assert!(drawing.contains(r#"txBox="1""#), "{drawing}");
    assert!(drawing.contains(r#"<a:pPr algn="ctr"/>"#), "{drawing}");
    assert!(
        drawing.contains("Kept as a picture: filter effect"),
        "{drawing}"
    );
    assert!(
        zip_names(&output)
            .iter()
            .any(|name| name.starts_with("xl/media/") && name.ends_with(".png")),
    );

    // Read back, every line of text is where the page had it.
    let back = temporary.path().join("back");
    convert_path(&output, &back, &ConvertOptions::default()).unwrap();
    let rebuilt = fs::read_to_string(back.join("page-0001.svg")).unwrap();
    assert!(rebuilt.contains(r#"viewBox="0 0 400 300""#), "{rebuilt}");
    let rebuilt = text_points(&rebuilt);
    for (text, x, y) in text_points(&report_page()) {
        let (_, bx, by) = rebuilt
            .iter()
            .find(|(other, _, _)| *other == text)
            .unwrap_or_else(|| panic!("{text} missing: {rebuilt:?}"));
        assert!(
            (bx - x).abs() <= 0.5 && (by - y).abs() <= 0.5,
            "{text}: ({x}, {y}) came back at ({bx}, {by})"
        );
    }
}

/// Two boxes joined by an arrow, drawn the way Graphviz draws one: the line
/// stops at the arrowhead, which is a separate filled triangle.
fn flow_page() -> &'static str {
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="300pt" height="200pt" viewBox="0 0 300 200">
<rect width="300" height="200" fill="#ffffff"/>
<rect x="20" y="20" width="100" height="40" fill="#eeeeee" stroke="#2563eb"/>
<text x="70" y="45" text-anchor="middle" font-size="12">Start</text>
<rect x="180" y="120" width="100" height="40" fill="#eeeeee" stroke="#2563eb"/>
<text x="230" y="145" text-anchor="middle" font-size="12">Finish</text>
<path d="M 70 60 L 70 90 L 230 90 L 230 112" fill="none" stroke="#4b5563" stroke-width="1.5"/>
<path d="M 230 120 L 226 112 L 234 112 Z" fill="#4b5563"/>
<text x="150" y="85" text-anchor="middle" font-size="10">next</text>
</svg>"##
}

#[test]
fn rebuilds_drawio_shapes_labels_and_attached_connectors() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "flow.svg", flow_page());
    let output = temporary.path().join("flow.drawio");

    let report = svg_to_document(&input, &output, &editable()).unwrap();

    let summary = report.editable.as_ref().unwrap();
    assert_eq!(summary.pages_rebuilt, 1);
    assert_eq!(summary.shapes, 2, "{summary:?}");
    assert_eq!(summary.connectors, 1, "{summary:?}");
    assert!(
        report.warnings[0].contains("as draw.io objects"),
        "{:?}",
        report.warnings
    );

    let text = fs::read_to_string(&output).unwrap();
    let document = roxmltree::Document::parse(&text).unwrap();
    let model = elements(&document, "mxGraphModel")[0];
    assert_eq!(model.attribute("background"), Some("#FFFFFF"));
    let cells = elements(&document, "mxCell");
    let labelled = |label: &str| {
        cells
            .iter()
            .find(|cell| cell.attribute("value") == Some(label))
            .unwrap_or_else(|| panic!("no cell labelled {label}"))
    };
    // The centred labels became the boxes' own labels.
    let start = labelled("Start");
    let finish = labelled("Finish");
    for shape in [start, finish] {
        assert_eq!(shape.attribute("vertex"), Some("1"));
        assert!(
            shape
                .attribute("style")
                .unwrap()
                .contains("fillColor=#EEEEEE")
        );
    }
    // The arrow is one connector attached to both boxes, its arrowhead
    // merged, with its bends kept as waypoints.
    let edges = cells
        .iter()
        .filter(|cell| cell.attribute("edge") == Some("1"))
        .collect::<Vec<_>>();
    assert_eq!(edges.len(), 1);
    let edge = edges[0];
    assert_eq!(edge.attribute("source"), start.attribute("id"));
    assert_eq!(edge.attribute("target"), finish.attribute("id"));
    assert!(edge.attribute("style").unwrap().contains("endArrow=block"));
    assert_eq!(elements(&document, "Array").len(), 1);
    assert_eq!(
        edge.descendants()
            .filter(|node| node.has_tag_name("mxPoint"))
            .count(),
        4
    );
    // The label between them stayed a free text cell.
    assert!(
        labelled("next")
            .attribute("style")
            .unwrap()
            .starts_with("text;")
    );
    assert!(!text.contains("shape=image"));

    // draw.io's own reader, as this crate implements it, draws it again.
    let back = convert_path(
        &output,
        temporary.path().join("back"),
        &ConvertOptions::default(),
    )
    .unwrap();
    assert_eq!(back.page_count, 1);
    let svg = fs::read_to_string(temporary.path().join("back").join(&back.pages[0].svg)).unwrap();
    for word in ["Start", "Finish", "next"] {
        assert!(svg.contains(word), "{word} missing from {svg}");
    }
}

/// What draw.io's own SVG export draws for a page: a background over the
/// whole page, a box with a hard shadow, a two-line label, a lane with a
/// header rule, a rounded route and an open arrowhead.
fn drawio_export_page() -> &'static str {
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="300pt" height="200pt" viewBox="0 0 300 200">
<rect width="300" height="200" fill="#ffffff"/>
<path d="M 0 0 H 300 V 200 H 0 Z" fill="#ffffff"/>
<path d="M 20 20 H 120 V 60 H 20 Z" fill="#808080" stroke="#808080" transform="translate(2 3)"/>
<path d="M 20 20 H 120 V 60 H 20 Z" fill="#ffffff" stroke="#000000"/>
<text x="70" y="37" text-anchor="middle" font-size="12">Supported</text>
<text x="70" y="51.4" text-anchor="middle" font-size="12">format?</text>
<path d="M 160 20 H 280 V 100 H 160 Z" fill="#e1d5e7" stroke="#9673a6"/>
<path d="M 160 40 L 280 40" fill="none" stroke="#9673a6"/>
<path d="M 70 60 L 70 120 Q 70 130 80 130 L 200 130 Q 210 130 210 140 L 210 175" fill="none" stroke="#000000"/>
<path d="M 206.5 168 L 210 175 L 213.5 168" fill="none" stroke="#000000"/>
<path d="M 180 175 H 240 V 195 H 180 Z" fill="#dae8fc" stroke="#6c8ebf"/>
</svg>"##
}

#[test]
fn rebuilds_what_drawio_exports_without_extra_cells() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "export.svg", drawio_export_page());
    let output = temporary.path().join("export.drawio");

    let report = svg_to_document(&input, &output, &editable()).unwrap();

    let summary = report.editable.as_ref().unwrap();
    assert!(
        summary
            .approximations
            .keys()
            .any(|note| note.contains("became that shape's shadow")),
        "{summary:?}"
    );
    let text = fs::read_to_string(&output).unwrap();
    let document = roxmltree::Document::parse(&text).unwrap();
    let cells = elements(&document, "mxCell");
    let geometry = |cell: &roxmltree::Node<'_, '_>| {
        let node = cell
            .children()
            .find(|node| node.has_tag_name("mxGeometry"))
            .unwrap();
        ["x", "y", "width", "height"].map(|name| {
            node.attribute(name)
                .map_or(0.0, |value| value.parse::<f64>().unwrap())
        })
    };
    let vertices = cells
        .iter()
        .filter(|cell| cell.attribute("vertex") == Some("1"))
        .collect::<Vec<_>>();
    // Neither background is a cell: no vertex covers the page.
    assert!(
        vertices
            .iter()
            .all(|cell| geometry(cell)[2] < 300.0 / 0.75 - 1.0),
        "{text}"
    );
    // The flat grey copy is the box's shadow, and both lines are its label.
    let boxed = vertices
        .iter()
        .find(|cell| cell.attribute("value") == Some("Supported<br>format?"))
        .unwrap_or_else(|| panic!("no two-line label in {text}"));
    let style = boxed.attribute("style").unwrap();
    assert!(
        style.contains("shadow=1;shadowColor=#808080") && style.contains("shadowOffsetX=2.67"),
        "{style}"
    );
    assert!(!text.contains("fillColor=#808080"), "{text}");
    let edges = cells
        .iter()
        .filter(|cell| cell.attribute("edge") == Some("1"))
        .collect::<Vec<_>>();
    // The lane's header rule ends on the lane's own outline: it stays a
    // free line rather than a connector from the lane to itself.
    let rule = edges
        .iter()
        .find(|edge| edge.attribute("style").unwrap().contains("#9673A6"))
        .unwrap();
    assert_eq!(rule.attribute("source"), None);
    assert_eq!(rule.attribute("target"), None);
    // The route keeps its corners as waypoints with rounded turns, and its
    // open "V" is its arrowhead.
    let route = edges
        .iter()
        .find(|edge| edge.attribute("style").unwrap().contains("endArrow=open"))
        .unwrap_or_else(|| panic!("no open arrow in {text}"));
    let route_style = route.attribute("style").unwrap();
    assert!(route_style.contains("rounded=1;"), "{route_style}");
    assert!(route_style.contains("endFill=0;"), "{route_style}");
    let waypoints = route
        .descendants()
        .filter(|node| node.has_tag_name("mxPoint") && node.attribute("as").is_none())
        .map(|node| {
            (
                node.attribute("x").unwrap().parse::<f64>().unwrap(),
                node.attribute("y").unwrap().parse::<f64>().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let px = |value: f64| (value / 0.75 * 100.0).round() / 100.0;
    assert_eq!(
        waypoints,
        vec![(px(70.0), px(130.0)), (px(210.0), px(130.0))],
        "{text}"
    );
    assert_eq!(
        route.attribute("target"),
        Some(vertices.last().unwrap().attribute("id").unwrap())
    );
    assert_eq!(edges.len(), 2, "{text}");
}

#[test]
fn draws_freeform_outlines_as_inline_stencils_drawio_can_read() {
    let temporary = TempDir::new().unwrap();
    let input = write(
        &temporary,
        "star.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100pt" height="100pt"><path d="M 50 5 L 61 39 L 97 39 L 68 61 L 79 95 L 50 74 L 21 95 L 32 61 L 3 39 L 39 39 Z" fill="#ffcc00" stroke="#000000"/></svg>"##,
    );
    let output = temporary.path().join("star.drawio");

    svg_to_document(&input, &output, &editable()).unwrap();

    let text = fs::read_to_string(&output).unwrap();
    assert!(text.contains("shape=stencil("), "{text}");
    let back = convert_path(
        &output,
        temporary.path().join("back"),
        &ConvertOptions::default(),
    )
    .unwrap();
    let svg = fs::read_to_string(temporary.path().join("back").join(&back.pages[0].svg)).unwrap();
    assert!(svg.to_ascii_lowercase().contains("#ffcc00"), "{svg}");
}

#[test]
fn copies_an_embedded_diagram_verbatim_even_when_editable() {
    let temporary = TempDir::new().unwrap();
    let diagram = r#"<mxfile><diagram id="p1" name="Flow"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/></root></mxGraphModel></diagram></mxfile>"#;
    let content = diagram
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    let input = write(
        &temporary,
        "page.svg",
        &format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100pt" height="100pt" content="{content}"><rect width="10" height="10"/></svg>"#
        ),
    );
    let output = temporary.path().join("page.drawio");

    let report = svg_to_document(&input, &output, &editable()).unwrap();

    assert!(
        fs::read_to_string(&output)
            .unwrap()
            .contains(r#"<diagram id="p1" name="Flow">"#)
    );
    assert_eq!(report.editable.as_ref().unwrap().pages_rebuilt, 0);
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("restored from the diagram source"))
    );
}

#[test]
fn a_graphviz_svg_that_carries_dot_source_becomes_a_drawio_file() {
    let temporary = TempDir::new().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/source/sample.dot");
    let pages = temporary.path().join("pages");
    convert_path(&source, &pages, &ConvertOptions::default()).unwrap();

    // The DOT text in `content` is not a diagram this can restore; it used
    // to stop the whole conversion.
    let pictures = temporary.path().join("pictures.drawio");
    let report = svg_to_document(&pages, &pictures, &ReverseOptions::default()).unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("not editable shapes"))
    );

    let rebuilt = temporary.path().join("rebuilt.drawio");
    let report = svg_to_document(&pages, &rebuilt, &editable()).unwrap();
    let summary = report.editable.as_ref().unwrap();
    assert!(summary.connectors >= 10, "{summary:?}");
    let text = fs::read_to_string(&rebuilt).unwrap();
    let document = roxmltree::Document::parse(&text).unwrap();
    let attached = elements(&document, "mxCell")
        .iter()
        .filter(|cell| cell.attribute("edge") == Some("1") && cell.attribute("target").is_some())
        .count();
    assert_eq!(
        attached, summary.connectors,
        "every arrow should reach its node"
    );
}

#[test]
fn editable_output_is_deterministic() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "page.svg", &mixed_page());
    for extension in ["pptx", "docx", "xlsx", "drawio"] {
        let first = temporary.path().join(format!("first.{extension}"));
        let second = temporary.path().join(format!("second.{extension}"));
        svg_to_document(&input, &first, &editable()).unwrap();
        svg_to_document(&input, &second, &editable()).unwrap();
        assert_eq!(
            fs::read(first).unwrap(),
            fs::read(second).unwrap(),
            "{extension}"
        );
    }
}

#[test]
fn refuses_editable_for_targets_it_does_not_rebuild() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "page.svg", &mixed_page());
    let output = temporary.path().join("page.dxf");

    let error = svg_to_document(&input, &output, &editable()).unwrap_err();

    assert!(
        error
            .to_string()
            .contains("editable reconstruction applies to"),
        "{error}"
    );
    assert!(!output.exists());
}

#[test]
fn plain_reverse_reports_no_editable_summary() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "page.svg", &mixed_page());
    let output = temporary.path().join("page.pptx");

    let report = svg_to_document(&input, &output, &ReverseOptions::default()).unwrap();

    assert!(report.editable.is_none());
    assert!(
        !serde_json::to_string(&report)
            .unwrap()
            .contains("\"editable\"")
    );
}

// Malformed input must give a warning or a clean error, never a panic, a
// hang or an invalid package.

#[test]
fn refuses_deeply_nested_svg_cleanly() {
    let temporary = TempDir::new().unwrap();
    let depth = 100_000;
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{}<rect width="1" height="1"/>{}</svg>"#,
        "<g>".repeat(depth),
        "</g>".repeat(depth)
    );
    let input = write(&temporary, "deep.svg", &svg);
    for options in [ReverseOptions::default(), editable()] {
        let output = temporary
            .path()
            .join(format!("deep-{}.pptx", options.editable));
        let error = svg_to_document(&input, &output, &options).unwrap_err();
        assert!(matches!(error, Error::LimitExceeded(_)), "{error}");
        assert!(!output.exists());
    }
}

#[test]
fn holds_a_huge_page_to_the_largest_slide_powerpoint_opens() {
    let temporary = TempDir::new().unwrap();
    let input = write(
        &temporary,
        "huge.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1e9" height="1e9" viewBox="0 0 1e9 1e9"><rect width="1e9" height="1e9" fill="#00ff00"/><text x="1e8" y="1e8" font-size="1e7">big</text></svg>"##,
    );
    for options in [ReverseOptions::default(), editable()] {
        let output = temporary
            .path()
            .join(format!("huge-{}.pptx", options.editable));
        let report = svg_to_document(&input, &output, &options).unwrap();
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("scaled to fit"))
        );
        let presentation = zip_part(&output, "ppt/presentation.xml");
        let presentation = roxmltree::Document::parse(&presentation).unwrap();
        let size = elements(&presentation, "sldSz")[0];
        let width: i64 = size.attribute("cx").unwrap().parse().unwrap();
        // PowerPoint's largest slide is 56 inches.
        assert!(width <= 56 * 914_400, "{width}");
        assert!(width > 0);
    }
}

#[test]
fn survives_non_finite_numbers_and_broken_path_data() {
    let temporary = TempDir::new().unwrap();
    let input = write(
        &temporary,
        "nan.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect x="NaN" y="inf" width="1e400" height="-5"/><path d="M 0 0 L NaN 5 L 10 10" stroke="black"/><text x="NaN" y="10">t</text><circle r="1e308" cx="1e308"/></svg>"#,
    );
    for extension in ["pptx", "docx", "xlsx", "drawio"] {
        let output = temporary.path().join(format!("nan.{extension}"));
        svg_to_document(&input, &output, &editable()).unwrap();
        assert!(output.exists());
    }
}

#[test]
fn never_follows_recursive_or_external_references() {
    let temporary = TempDir::new().unwrap();
    let recursive = write(
        &temporary,
        "recursive.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100"><g id="a"><use xlink:href="#b"/></g><g id="b"><use xlink:href="#a"/><rect width="5" height="5"/></g></svg>"##,
    );
    let output = temporary.path().join("recursive.drawio");
    let report = svg_to_document(&recursive, &output, &editable()).unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("recursive <use>")),
        "{:?}",
        report.warnings
    );

    let external = write(
        &temporary,
        "external.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><image href="https://example.invalid/x.png" width="10" height="10"/></svg>"#,
    );
    for extension in ["pptx", "docx", "xlsx", "drawio"] {
        let output = temporary.path().join(format!("external.{extension}"));
        let error = svg_to_document(&external, &output, &editable()).unwrap_err();
        assert!(error.to_string().contains("external"), "{error}");
        assert!(!output.exists());
    }
}

#[test]
fn an_exponential_use_tree_stays_one_picture_instead_of_exploding() {
    let temporary = TempDir::new().unwrap();
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100"><defs><rect id="l0" width="1" height="1"/>"#,
    );
    for level in 1..=12 {
        let previous = level - 1;
        svg.push_str(&format!(
            "<g id=\"l{level}\">{}</g>",
            format!("<use xlink:href=\"#l{previous}\"/>").repeat(10)
        ));
    }
    svg.push_str(r##"</defs><use xlink:href="#l12"/></svg>"##);
    let input = write(&temporary, "laughs.svg", &svg);
    let output = temporary.path().join("laughs.drawio");

    let started = std::time::Instant::now();
    let result = svg_to_document(&input, &output, &editable());

    assert!(started.elapsed().as_secs() < 30);
    match result {
        Ok(report) => {
            let summary = report.editable.as_ref().unwrap();
            assert_eq!(summary.pages_kept_as_pictures + summary.pages_rebuilt, 1);
        }
        Err(error) => assert!(
            matches!(error, Error::LimitExceeded(_) | Error::InvalidInput(_)),
            "{error}"
        ),
    }
}

/// The same card three ways, as Figma, Inkscape and `feDropShadow` write a
/// drop shadow, and three filters that draw more than a shadow.
fn shadow_page() -> &'static str {
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="400pt" height="300pt" viewBox="0 0 400 300">
<defs>
<filter id="figma" x="0" y="0" width="200" height="120" filterUnits="userSpaceOnUse" color-interpolation-filters="sRGB">
<feFlood flood-opacity="0" result="BackgroundImageFix"/>
<feColorMatrix in="SourceAlpha" type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 127 0" result="hardAlpha"/>
<feOffset dy="4"/>
<feGaussianBlur stdDeviation="2"/>
<feComposite in2="hardAlpha" operator="out"/>
<feColorMatrix type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0.25 0"/>
<feBlend mode="normal" in2="BackgroundImageFix" result="effect1_dropShadow"/>
<feBlend mode="normal" in="SourceGraphic" in2="effect1_dropShadow" result="shape"/>
</filter>
<filter id="inkscape" style="color-interpolation-filters:sRGB">
<feFlood flood-opacity="0.5" flood-color="rgb(0,0,128)" result="flood"/>
<feComposite in="flood" in2="SourceGraphic" operator="in" result="composite1"/>
<feGaussianBlur in="composite1" stdDeviation="3" result="blur"/>
<feOffset dx="2" dy="2" result="offset"/>
<feComposite in="SourceGraphic" in2="offset" operator="over" result="composite2"/>
</filter>
<filter id="css"><feDropShadow dx="3" dy="-3" stdDeviation="1" flood-color="#ff0000" flood-opacity="0.5"/></filter>
<filter id="inner">
<feFlood flood-opacity="0" result="BackgroundImageFix"/>
<feBlend mode="normal" in="SourceGraphic" in2="BackgroundImageFix" result="shape"/>
<feColorMatrix in="SourceAlpha" type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 127 0" result="hardAlpha"/>
<feOffset dy="4"/>
<feGaussianBlur stdDeviation="2"/>
<feComposite in2="hardAlpha" operator="arithmetic" k2="-1" k3="1"/>
<feColorMatrix type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0.25 0"/>
<feBlend mode="normal" in2="shape" result="effect1_innerShadow"/>
</filter>
<filter id="blur"><feGaussianBlur stdDeviation="2"/></filter>
<filter id="glow"><feGaussianBlur stdDeviation="2" result="glow"/><feMerge><feMergeNode in="SourceGraphic"/><feMergeNode in="glow"/></feMerge></filter>
</defs>
<g filter="url(#figma)">
<rect x="20" y="20" width="160" height="80" rx="12" fill="#a5b4fc"/>
<text x="36" y="56" font-family="Inter" font-size="16">Quarterly revenue</text>
</g>
<rect x="220" y="20" width="160" height="80" fill="#ffffff" stroke="#333333" filter="url(#inkscape)"/>
<ellipse cx="100" cy="170" rx="60" ry="30" fill="#00aa00" filter="url(#css)"/>
<rect x="220" y="140" width="40" height="40" fill="#cccccc" filter="url(#inner)"/>
<rect x="280" y="140" width="40" height="40" fill="#cccccc" filter="url(#blur)"/>
<rect x="340" y="140" width="40" height="40" fill="#cccccc" filter="url(#glow)"/>
</svg>"##
}

#[test]
fn rebuilds_drop_shadow_filters_as_shape_shadows() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "shadows.svg", shadow_page());
    let output = temporary.path().join("shadows.pptx");

    let report = svg_to_document(&input, &output, &editable()).unwrap();

    let summary = report.editable.as_ref().unwrap();
    // The inner shadow, the blur and the glow draw more than a shadow.
    assert_eq!(summary.element_pictures, 3, "{summary:?}");
    assert_eq!(summary.picture_reasons.get("filter effect"), Some(&3));
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("drop shadows were rebuilt")
                && warning.contains("approximate")),
        "{:?}",
        report.warnings
    );

    let slide = zip_part(&output, "ppt/slides/slide1.xml");
    let document = roxmltree::Document::parse(&slide).unwrap();
    let shadows = elements(&document, "outerShdw");
    assert_eq!(shadows.len(), 3, "{slide}");
    // Figma's: 4 pt down, blurred with a deviation of 2 pt, black at 25 %.
    let figma = shadows[0];
    assert_eq!(figma.attribute("dist"), Some("50800"));
    assert_eq!(figma.attribute("dir"), Some("5400000"));
    assert_eq!(figma.attribute("blurRad"), Some("50800"));
    let color = figma.first_element_child().unwrap();
    assert_eq!(color.attribute("val"), Some("000000"));
    assert_eq!(
        color.first_element_child().unwrap().attribute("val"),
        Some("25000")
    );
    // The card's text is still text, not part of a picture.
    assert!(texts(&document, "t").contains("Quarterly revenue"));
    // Inkscape's flood colour, and feDropShadow's offset up and right.
    let colors = shadows
        .iter()
        .map(|shadow| {
            shadow
                .first_element_child()
                .unwrap()
                .attribute("val")
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(colors, ["000000", "000080", "FF0000"]);
    assert_eq!(shadows[2].attribute("dir"), Some("18900000"));

    let drawio = temporary.path().join("shadows.drawio");
    svg_to_document(&input, &drawio, &editable()).unwrap();
    let text = fs::read_to_string(&drawio).unwrap();
    assert_eq!(text.matches("shadow=1;").count(), 3, "{text}");
    assert!(text.contains("shadowColor=#000000;shadowOpacity=25;"));
    assert!(text.contains("shadowOffsetX=0;shadowOffsetY=5.33;"));
}

fn pattern_page() -> String {
    let mut bytes = Vec::new();
    let image = image::RgbaImage::from_fn(40, 40, |x, y| {
        image::Rgba([(x * 6) as u8, (y * 6) as u8, 200, 255])
    });
    image::DynamicImage::ImageRgba8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    let png = base64::engine::general_purpose::STANDARD.encode(bytes);
    // As Figma writes an image fill: the 40 px square image covers the
    // 128 × 96 box, so an eighth of it is cut from the top and the bottom.
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400pt" height="300pt" viewBox="0 0 400 300">
<rect x="20" y="20" width="128" height="96" rx="12" fill="url(#cover)"/>
<circle cx="250" cy="70" r="40" fill="url(#stretch)" stroke="#ff0000" stroke-width="2"/>
<rect x="20" y="160" width="100" height="100" fill="url(#tile)"/>
<defs>
<pattern id="cover" patternContentUnits="objectBoundingBox" width="1" height="1">
<use xlink:href="#photo" transform="matrix(0.025 0 0 0.0333333 0 -0.166667)"/>
</pattern>
<pattern id="stretch" patternContentUnits="objectBoundingBox" width="1" height="1">
<use xlink:href="#photo" transform="scale(0.025)"/>
</pattern>
<pattern id="tile" patternUnits="userSpaceOnUse" width="20" height="20">
<rect width="10" height="10" fill="#000000"/>
</pattern>
<image id="photo" width="40" height="40" xlink:href="data:image/png;base64,{png}"/>
</defs>
</svg>"##
    )
}

#[test]
fn rebuilds_pattern_image_fills_as_pictures_cut_to_their_shape() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "pattern.svg", &pattern_page());

    let pptx = temporary.path().join("pattern.pptx");
    let report = svg_to_document(&input, &pptx, &editable()).unwrap();
    let summary = report.editable.as_ref().unwrap();
    assert_eq!(summary.images, 2, "{summary:?}");
    // A tiled pattern is not an image fill.
    assert_eq!(summary.picture_reasons.get("pattern fill"), Some(&1));

    let slide = zip_part(&pptx, "ppt/slides/slide1.xml");
    let document = roxmltree::Document::parse(&slide).unwrap();
    let pictures = elements(&document, "pic")
        .into_iter()
        .filter(|picture| {
            picture.descendants().any(|node| {
                node.attribute("name")
                    .is_some_and(|name| name.starts_with("Image"))
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(pictures.len(), 2);
    let geometry = |picture: &roxmltree::Node<'_, '_>| {
        picture
            .descendants()
            .find(|node| node.has_tag_name((DRAWINGML, "prstGeom")))
            .and_then(|node| node.attribute("prst"))
            .unwrap()
            .to_owned()
    };
    assert_eq!(geometry(&pictures[0]), "roundRect");
    assert_eq!(geometry(&pictures[1]), "ellipse");
    let crop = pictures[0]
        .descendants()
        .find(|node| node.has_tag_name((DRAWINGML, "srcRect")))
        .unwrap();
    assert_eq!(
        ["l", "t", "r", "b"].map(|side| crop.attribute(side).unwrap()),
        ["0", "12500", "0", "12500"]
    );
    assert!(
        !pictures[1]
            .descendants()
            .any(|node| node.has_tag_name((DRAWINGML, "srcRect")))
    );
    // The circle's stroke outlines its picture.
    let outline = pictures[1]
        .descendants()
        .find(|node| node.has_tag_name((DRAWINGML, "ln")))
        .unwrap();
    assert_eq!(outline.attribute("w"), Some("25400"));

    // Word gets the same cut and outline.
    let docx = temporary.path().join("pattern.docx");
    svg_to_document(&input, &docx, &editable()).unwrap();
    let body = zip_part(&docx, "word/document.xml");
    assert!(body.contains(r#"<a:srcRect l="0" t="12500" r="0" b="12500"/>"#));
    assert!(body.contains(r#"prst="roundRect""#) && body.contains(r#"prst="ellipse""#));

    // draw.io image cells have no crop: the pixels are cut instead, and the
    // corners outside the rounded rectangle are transparent.
    let drawio = temporary.path().join("pattern.drawio");
    svg_to_document(&input, &drawio, &editable()).unwrap();
    let text = fs::read_to_string(&drawio).unwrap();
    let document = roxmltree::Document::parse(&text).unwrap();
    let images = elements(&document, "mxCell")
        .iter()
        .filter_map(|cell| cell.attribute("style"))
        .filter_map(|style| style.split("image=data:image/png,").nth(1))
        .map(|data| {
            let data = data.split(';').next().unwrap();
            image::load_from_memory(
                &base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .unwrap(),
            )
            .unwrap()
            .into_rgba8()
        })
        .collect::<Vec<_>>();
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].dimensions(), (40, 30));
    assert_eq!(images[0].get_pixel(0, 0).0[3], 0);
    assert_eq!(images[0].get_pixel(20, 15).0[3], 255);
    // The rows left are those from 5 px down.
    assert_eq!(images[0].get_pixel(20, 0).0[1], 30);
    assert_eq!(images[1].get_pixel(0, 0).0[3], 0);
    // The circle's outline is a shape of its own over the image.
    assert!(
        elements(&document, "mxCell")
            .iter()
            .any(|cell| cell
                .attribute("style")
                .is_some_and(|style| style.starts_with("ellipse;")
                    && style.contains("fillColor=none")
                    && style.contains("strokeColor=#FF0000")))
    );
}

#[test]
fn places_docx_text_beside_other_text_in_text_boxes_over_the_drawing() {
    let temporary = TempDir::new().unwrap();
    // Chart labels at staggered heights beside a column of text: each line
    // box starts above the end of the one before it.
    let page = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400pt" height="200pt" viewBox="0 0 400 200">
<rect x="20" y="100" width="30" height="80" fill="#9db4cc"/>
<rect x="70" y="80" width="30" height="100" fill="#9db4cc"/>
<rect x="210" y="40" width="170" height="140" fill="#ffffff" stroke="#d5dde5"/>
<text x="230" y="64" font-family="Arial" font-size="12" font-weight="bold">Key takeaways</text>
<text x="35" y="95" font-family="Arial" font-size="9" text-anchor="middle">36.4</text>
<text x="230" y="90" font-family="Arial" font-size="11">Renewals drove 64%</text>
<text x="85" y="75" font-family="Arial" font-size="9" text-anchor="middle">39.1</text>
<text x="230" y="104" font-family="Arial" font-size="11">of new ARR.</text>
</svg>"##;
    let input = write(&temporary, "page.svg", page);
    let output = temporary.path().join("page.docx");

    let report = svg_to_document(&input, &output, &editable()).unwrap();

    let summary = report.editable.as_ref().unwrap();
    assert!(summary.text_boxes >= 1, "{summary:?}");
    let document = zip_part(&output, "word/document.xml");
    assert!(document.contains("<wps:txbx><w:txbxContent>"), "{document}");
    assert!(document.contains(r#"lIns="0" tIns="0" rIns="0" bIns="0""#));
    assert!(!document.contains("framePr"), "{document}");
    // The page drawing is behind the text.
    assert!(document.contains(r#"behindDoc="1""#), "{document}");

    let back = temporary.path().join("back");
    convert_path(&output, &back, &ConvertOptions::default()).unwrap();
    let rebuilt = fs::read_to_string(back.join("page-0001.svg")).unwrap();
    let rebuilt_points = text_points(&rebuilt);
    for (text, x, y) in text_points(page) {
        let (_, bx, by) = rebuilt_points
            .iter()
            .find(|(other, _, _)| *other == text)
            .unwrap_or_else(|| panic!("{text} missing: {rebuilt_points:?}"));
        assert!(
            (bx - x).abs() <= 0.1 && (by - y).abs() <= 0.1,
            "{text}: ({x}, {y}) came back at ({bx}, {by})"
        );
    }
    // Every line is drawn after the page picture, so none is hidden by it.
    let picture = rebuilt.find("<image").unwrap();
    assert!(
        rebuilt[..picture].matches("<text").count() == 0,
        "{rebuilt}"
    );
}

/// Two boxes joined by an S-shaped Bézier, as Graphviz and PlantUML draw
/// their edges, and a second edge made of two Bézier pieces.
fn curve_page() -> &'static str {
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="400pt" height="260pt" viewBox="0 0 400 260">
<rect width="400" height="260" fill="#ffffff"/>
<rect x="60" y="20" width="80" height="40" fill="#f3f4f6" stroke="#2563eb"/>
<rect x="250" y="180" width="80" height="40" fill="#f3f4f6" stroke="#2563eb"/>
<path d="M 100 60 C 100 120 290 120 290 180" fill="none" stroke="#4b5563" stroke-width="1.5"/>
<path d="M 60 40 C 20 40 20 90 60 110 C 100 130 120 200 250 200" fill="none" stroke="#4b5563" stroke-width="1.5"/>
</svg>"##
}

fn cubic(piece: [(f64, f64); 4], t: f64) -> (f64, f64) {
    let u = 1.0 - t;
    let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    let mut point = (0.0, 0.0);
    for (weight, control) in weights.iter().zip(piece) {
        point.0 += weight * control.0;
        point.1 += weight * control.1;
    }
    point
}

/// What draw.io draws for a curved connector through `points`: quadratics
/// between the midpoints of the waypoints, with each waypoint as the control
/// point, and a straight last half leg.
fn drawio_curve(points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut out = vec![points[0]];
    let mut current = points[0];
    for index in 1..points.len() - 1 {
        let control = points[index];
        let next = points[index + 1];
        let end = ((control.0 + next.0) / 2.0, (control.1 + next.1) / 2.0);
        for step in 1..=32 {
            let t = f64::from(step) / 32.0;
            let u = 1.0 - t;
            out.push((
                u * u * current.0 + 2.0 * u * t * control.0 + t * t * end.0,
                u * u * current.1 + 2.0 * u * t * control.1 + t * t * end.1,
            ));
        }
        current = end;
    }
    out.push(points[points.len() - 1]);
    out
}

fn distance_to_polyline(point: (f64, f64), line: &[(f64, f64)]) -> f64 {
    line.windows(2)
        .map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let length = dx * dx + dy * dy;
            let t = if length > 0.0 {
                (((point.0 - a.0) * dx + (point.1 - a.1) * dy) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (point.0 - a.0 - t * dx).hypot(point.1 - a.1 - t * dy)
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn fits_curved_drawio_connectors_to_the_curve_draw_io_draws() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "curves.svg", curve_page());
    let output = temporary.path().join("curves.drawio");

    let report = svg_to_document(&input, &output, &editable()).unwrap();
    assert_eq!(report.editable.as_ref().unwrap().connectors, 2);

    let text = fs::read_to_string(&output).unwrap();
    let document = roxmltree::Document::parse(&text).unwrap();
    let edges = elements(&document, "mxCell")
        .into_iter()
        .filter(|cell| cell.attribute("edge") == Some("1"))
        .collect::<Vec<_>>();
    assert_eq!(edges.len(), 2);
    let curves = [
        vec![[
            (100.0, 60.0),
            (100.0, 120.0),
            (290.0, 120.0),
            (290.0, 180.0),
        ]],
        vec![
            [(60.0, 40.0), (20.0, 40.0), (20.0, 90.0), (60.0, 110.0)],
            [
                (60.0, 110.0),
                (100.0, 130.0),
                (120.0, 200.0),
                (250.0, 200.0),
            ],
        ],
    ];
    for (edge, pieces) in edges.iter().zip(curves) {
        assert!(
            edge.attribute("style").unwrap().contains("curved=1"),
            "{edge:?}"
        );
        // Source point, waypoints, target point, in page points.
        let point = |node: roxmltree::Node<'_, '_>| {
            let value = |name| node.attribute(name).unwrap().parse::<f64>().unwrap() * 0.75;
            (value("x"), value("y"))
        };
        let geometry = edge.first_element_child().unwrap();
        let points_of = |role: &str| {
            geometry
                .descendants()
                .filter(|node| node.has_tag_name("mxPoint"))
                .find(|node| node.attribute("as") == Some(role))
                .map(point)
                .unwrap()
        };
        let mut route = vec![points_of("sourcePoint")];
        route.extend(
            geometry
                .descendants()
                .filter(|node| node.has_tag_name("Array"))
                .flat_map(|array| array.children().filter(|node| node.is_element()))
                .map(point),
        );
        route.push(points_of("targetPoint"));
        assert!(route.len() >= 4, "{route:?}");
        let drawn = drawio_curve(&route);
        // Every point of the Bézier lies within a pixel of what draw.io
        // draws through these waypoints. With the control points as the
        // waypoints, as before, the S curve was off by 11 pixels.
        let worst = pieces
            .iter()
            .flat_map(|piece| (0..=64).map(move |step| cubic(*piece, f64::from(step) / 64.0)))
            .map(|point| distance_to_polyline(point, &drawn))
            .fold(0.0, f64::max);
        assert!(worst <= 0.75, "{worst} pt off along {route:?}");
    }
}

/// A card and a legend of two swatches, each a group of the drawing, inside
/// a group that only places the whole page.
fn grouped_page() -> &'static str {
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="400pt" height="300pt" viewBox="0 0 400 300">
<rect width="400" height="300" fill="#ffffff"/>
<g id="page" transform="translate(10 10)">
  <g id="card" transform="translate(20 20)">
    <rect x="0" y="0" width="120" height="60" fill="#dbeafe" stroke="#2563eb"/>
    <text x="8" y="20" font-size="12" font-family="Arial">Revenue</text>
    <text x="8" y="45" font-size="18" font-weight="700" font-family="Arial">$41.8M</text>
  </g>
  <g id="legend">
    <g id="north"><rect x="200" y="200" width="10" height="10" fill="#ff0000"/><text x="215" y="209" font-size="9" font-family="Arial">North</text></g>
    <g id="south"><rect x="200" y="220" width="10" height="10" fill="#0000ff"/><text x="215" y="229" font-size="9" font-family="Arial">South</text></g>
  </g>
  <g id="lonely"><rect x="300" y="40" width="40" height="40" fill="#00aa00"/></g>
</g>
</svg>"##
}

#[test]
fn keeps_groups_of_the_drawing_as_drawio_groups_and_pptx_groups() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "groups.svg", grouped_page());

    // draw.io: the card, the legend and its two swatches are groups; the
    // page-wide wrapper and the group of one shape are not.
    let output = temporary.path().join("groups.drawio");
    let report = svg_to_document(&input, &output, &editable()).unwrap();
    assert_eq!(report.editable.as_ref().unwrap().groups, 4, "{report:?}");
    assert!(
        !report
            .warnings
            .iter()
            .any(|warning| warning.contains("flattened")),
        "{:?}",
        report.warnings
    );
    let text = fs::read_to_string(&output).unwrap();
    let document = roxmltree::Document::parse(&text).unwrap();
    let cells = elements(&document, "mxCell");
    let by_id = |id: &str| {
        *cells
            .iter()
            .find(|cell| cell.attribute("id") == Some(id))
            .unwrap_or_else(|| panic!("no cell {id} in {text}"))
    };
    let geometry = |cell: roxmltree::Node<'_, '_>| {
        let node = cell.first_element_child().unwrap();
        let value = |name| node.attribute(name).unwrap().parse::<f64>().unwrap();
        (value("x"), value("y"))
    };
    let groups = cells
        .iter()
        .filter(|cell| cell.attribute("style") == Some("group"))
        .collect::<Vec<_>>();
    assert_eq!(groups.len(), 4, "{text}");
    assert!(!text.contains("group-page\""), "{text}");
    assert!(!text.contains("group-lonely"), "{text}");
    let card = by_id("page-1-group-card");
    let legend = by_id("page-1-group-legend");
    let north = by_id("page-1-group-north");
    assert_eq!(card.attribute("parent"), Some("1"));
    assert_eq!(north.attribute("parent"), legend.attribute("id"));
    // The card's members sit relative to it: its box at the group's origin.
    assert_eq!(geometry(card), (40.0, 40.0));
    let card_box = cells
        .iter()
        .find(|cell| {
            cell.attribute("parent") == card.attribute("id")
                && cell
                    .attribute("style")
                    .unwrap()
                    .contains("fillColor=#DBEAFE")
        })
        .unwrap();
    assert_eq!(geometry(*card_box), (0.0, 0.0));
    let members = |group: roxmltree::Node<'_, '_>| {
        cells
            .iter()
            .filter(|cell| cell.attribute("parent") == group.attribute("id"))
            .count()
    };
    assert_eq!(members(card), 3);
    assert_eq!(members(legend), 2);
    assert_eq!(members(north), 2);

    // Read back, every shape is where it was drawn: the reader adds each
    // group's origin, as draw.io does. The page wrapper moved everything by
    // 10 points, so the card's box is at 30, 30.
    let back = convert_path(
        &output,
        temporary.path().join("back"),
        &ConvertOptions::default(),
    )
    .unwrap();
    let svg = fs::read_to_string(temporary.path().join("back").join(&back.pages[0].svg)).unwrap();
    let page = roxmltree::Document::parse(&svg).unwrap();
    let crop = page
        .descendants()
        .find(|node| node.attribute("id") == Some("drawio-page"))
        .and_then(|node| node.attribute("transform"))
        .unwrap()
        .trim_start_matches("matrix(")
        .trim_end_matches(')')
        .split_whitespace()
        .map(|value| value.parse::<f64>().unwrap())
        .collect::<Vec<_>>();
    let corner = |fill: &str| {
        let path = page
            .descendants()
            .find(|node| node.attribute("fill") == Some(fill) && node.attribute("d").is_some())
            .unwrap_or_else(|| panic!("no {fill} shape in {svg}"));
        let numbers = path
            .attribute("d")
            .unwrap()
            .split(|character: char| {
                !(character.is_ascii_digit() || character == '.' || character == '-')
            })
            .filter(|part| !part.is_empty())
            .map(|part| part.parse::<f64>().unwrap())
            .collect::<Vec<_>>();
        // The reader works in draw.io's pixels, scaled to points; the
        // translation only crops the page to the drawing.
        (numbers[0] * crop[0], numbers[1] * crop[3])
    };
    for (fill, expected) in [
        ("#DBEAFE", (30.0, 30.0)),
        ("#FF0000", (210.0, 210.0)),
        ("#0000FF", (210.0, 230.0)),
        ("#00AA00", (310.0, 50.0)),
    ] {
        let (x, y) = corner(fill);
        assert!(
            (x - expected.0).abs() < 0.05 && (y - expected.1).abs() < 0.05,
            "{fill} at {x}, {y}, expected {expected:?}"
        );
    }

    // PowerPoint keeps the same groups and drops the same wrapper.
    let pptx = temporary.path().join("groups.pptx");
    let report = svg_to_document(&input, &pptx, &editable()).unwrap();
    assert_eq!(report.editable.as_ref().unwrap().groups, 4);
    let slide = zip_part(&pptx, "ppt/slides/slide1.xml");
    let document = roxmltree::Document::parse(&slide).unwrap();
    let names = elements(&document, "grpSp")
        .iter()
        .filter_map(|group| {
            group
                .descendants()
                .find(|node| node.has_tag_name("cNvPr"))
                .and_then(|node| node.attribute("name"))
        })
        .collect::<Vec<_>>();
    assert_eq!(names, ["card", "legend", "north", "south"], "{slide}");
}

#[test]
fn says_plainly_whether_anything_stayed_a_picture() {
    let temporary = TempDir::new().unwrap();
    let flow = write(&temporary, "flow.svg", flow_page());
    let mixed = write(&temporary, "mixed.svg", &mixed_page());
    for (input, name, picture) in [(&flow, "flow.pptx", false), (&mixed, "mixed.pptx", true)] {
        let report = svg_to_document(input, temporary.path().join(name), &editable()).unwrap();
        let nothing = report
            .warnings
            .iter()
            .any(|warning| warning.starts_with("nothing stayed a picture"));
        let named = report
            .warnings
            .iter()
            .any(|warning| warning.contains("stayed pictures and are not editable"));
        assert_eq!(nothing, !picture, "{name}: {:?}", report.warnings);
        assert_eq!(named, picture, "{name}: {:?}", report.warnings);
    }
}

#[test]
fn names_the_pages_on_which_something_stayed_a_picture() {
    let temporary = TempDir::new().unwrap();
    let pages = temporary.path().join("pages");
    fs::create_dir(&pages).unwrap();
    fs::write(pages.join("page-0001.svg"), flow_page()).unwrap();
    fs::write(pages.join("page-0002.svg"), mixed_page()).unwrap();
    for (name, expected) in [
        ("deck.pptx", vec![2]),
        ("flow.drawio", vec![2]),
        // Word keeps each page's vector art as a picture behind its text, so
        // both pages hold one.
        ("pages.docx", vec![1, 2]),
    ] {
        let report = svg_to_document(&pages, temporary.path().join(name), &editable()).unwrap();
        let summary = report.editable.as_ref().unwrap();
        assert_eq!(summary.pages_with_pictures, expected, "{name}: {summary:?}");
        let listed = expected
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        // The pages are named when some are free of pictures; when every
        // page holds one, the lines about the pictures already say so.
        let named = report.warnings.iter().any(|warning| {
            warning.starts_with(&format!(
                "pictures that are not editable are on page(s) {listed} of 2"
            ))
        });
        assert_eq!(named, expected.len() < 2, "{name}: {:?}", report.warnings);
    }
}

/// A table drawn as docsvg draws a Word table: one outlined rectangle per
/// cell, each followed by its text, with the heading row filled and one cell
/// spanning two columns. A box after it is not part of it.
fn table_page() -> &'static str {
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="400pt" height="200pt" viewBox="0 0 400 200">
<path d="M 40 40 H 160 V 60 H 40 Z" fill="#0B2545" stroke="#808080" stroke-width="0.5"/>
<text x="45" y="54" font-family="Arial" font-size="10" font-weight="700" fill="#FFFFFF">Item</text>
<path d="M 160 40 H 260 V 60 H 160 Z" fill="#0B2545" stroke="#808080" stroke-width="0.5"/>
<text x="255" y="54" text-anchor="end" font-family="Arial" font-size="10" font-weight="700" fill="#FFFFFF">Amount</text>
<path d="M 40 60 H 160 V 80 H 40 Z" fill="none" stroke="#808080" stroke-width="0.5"/>
<text x="45" y="74" font-family="Arial" font-size="10">Audit</text>
<path d="M 160 60 H 260 V 80 H 160 Z" fill="none" stroke="#808080" stroke-width="0.5"/>
<text x="255" y="74" text-anchor="end" font-family="Arial" font-size="10">$18,500</text>
<path d="M 40 80 H 260 V 100 H 40 Z" fill="#F2F5F8" stroke="#808080" stroke-width="0.5"/>
<text x="45" y="94" font-family="Arial" font-size="10" font-style="italic">Total not to exceed</text>
<rect x="300" y="40" width="60" height="30" fill="#DDEEFF"/>
<text x="305" y="58" font-family="Arial" font-size="10">Note</text>
</svg>"##
}

#[test]
fn rebuilds_a_grid_of_cells_as_one_native_pptx_table() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "table.svg", table_page());
    let output = temporary.path().join("table.pptx");

    let report = svg_to_document(&input, &output, &editable()).unwrap();

    let summary = report.editable.as_ref().expect("editable summary");
    assert_eq!(summary.tables, 1, "{summary:?}");
    assert_eq!(summary.cells, 5, "{summary:?}");
    // The box after the table stays a shape with its text box.
    assert_eq!(summary.shapes, 1, "{summary:?}");
    assert_eq!(summary.text_boxes, 1, "{summary:?}");
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("1 table, 5 cells")),
        "{:?}",
        report.warnings
    );

    let slide = zip_part(&output, "ppt/slides/slide1.xml");
    let document = roxmltree::Document::parse(&slide).unwrap();
    let tables = elements(&document, "tbl");
    assert_eq!(tables.len(), 1);
    // 120 pt and 100 pt columns, 20 pt rows, in EMU.
    let widths = elements(&document, "gridCol")
        .iter()
        .map(|column| column.attribute("w").unwrap().parse::<i64>().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(widths, [1_524_000, 1_270_000]);
    let rows = elements(&document, "tr");
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.attribute("h") == Some("254000")));
    let cells = elements(&document, "tc");
    assert_eq!(cells.len(), 6);
    assert_eq!(cells[4].attribute("gridSpan"), Some("2"));
    assert_eq!(cells[5].attribute("hMerge"), Some("1"));
    // Text keeps its runs and alignment; the cell its insets, fill and
    // outline on every side.
    assert!(texts(&document, "t").contains("Total not to exceed"));
    let amount = cells[1];
    assert_eq!(
        amount
            .descendants()
            .find(|node| node.tag_name().name() == "pPr")
            .and_then(|node| node.attribute("algn")),
        Some("r")
    );
    fn properties<'a, 'input>(cell: roxmltree::Node<'a, 'input>) -> roxmltree::Node<'a, 'input> {
        cell.children()
            .find(|node| node.tag_name().name() == "tcPr")
            .unwrap()
    }
    let heading = properties(cells[0]);
    assert_eq!(heading.attribute("marL"), Some("63500"));
    assert_eq!(heading.attribute("marR"), Some("63500"));
    // The line of 10-point text is 12 points high and Arial has 9.72 of them
    // above the baseline, which stands 14 points down the cell.
    assert_eq!(heading.attribute("marT"), Some("54308"));
    assert_eq!(properties(cells[1]).attribute("marR"), Some("63500"));
    for side in ["lnL", "lnR", "lnT", "lnB"] {
        let line = heading
            .children()
            .find(|node| node.tag_name().name() == side)
            .unwrap_or_else(|| panic!("{side}"));
        assert_eq!(line.attribute("w"), Some("6350"));
        assert!(
            line.descendants()
                .any(|node| node.attribute("val") == Some("808080"))
        );
    }
    assert!(heading.children().any(|node| {
        node.tag_name().name() == "solidFill"
            && node
                .descendants()
                .any(|color| color.attribute("val") == Some("0B2545"))
    }));
    assert!(
        properties(cells[2])
            .children()
            .any(|node| node.tag_name().name() == "noFill")
    );

    // docsvg reads the table back where it was drawn: the spanning cell's
    // rectangle, its outline, and the text at its baseline.
    let back = temporary.path().join("back");
    convert_path(&output, &back, &ConvertOptions::default()).unwrap();
    let svg = fs::read_to_string(back.join("page-0001.svg")).unwrap();
    assert_eq!(svg.matches("data-content-kind=\"table-cell\"").count(), 5);
    let parsed = roxmltree::Document::parse(&svg).unwrap();
    let spanning = parsed
        .descendants()
        .filter(|node| node.attribute("data-content-kind") == Some("table-cell"))
        .map(|node| {
            // The writer spells the rectangle compactly: `M x y h w v h h -w Z`.
            node.attribute("d")
                .unwrap()
                .split(|character: char| character.is_whitespace() || "MHVZhvz".contains(character))
                .filter_map(|part| part.parse::<f64>().ok())
                .collect::<Vec<_>>()
        })
        .any(|numbers| {
            numbers.len() == 5
                && numbers
                    .iter()
                    .zip([40.0, 80.0, 220.0, 20.0, -220.0])
                    .all(|(found, expected)| (found - expected).abs() < 0.01)
        });
    assert!(spanning, "{svg}");
    assert!(svg.contains("stroke=\"#808080\""));
    assert!(!svg.contains("stroke=\"#1F2937\""));
    let (_, x, y) = text_points(&svg)
        .into_iter()
        .find(|(text, _, _)| text == "Total not to exceed")
        .expect("the spanning cell's text");
    assert!(
        (x - 45.0).abs() < 0.05 && (y - 94.0).abs() < 0.05,
        "{x} {y}"
    );
}

/// Lines that end in markers of each shape a target can draw.
fn marker_page() -> &'static str {
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="400pt" height="300pt" viewBox="0 0 400 300">
<defs>
<marker id="arrow" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="8" markerHeight="8" orient="auto"><path d="M0 0 L10 5 L0 10 z" fill="#37474F"/></marker>
<marker id="open" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="3" markerHeight="3" orient="auto"><path d="M0 0 L10 5 L0 10" fill="none" stroke="#37474F"/></marker>
<marker id="dot" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="3" markerHeight="3"><circle cx="5" cy="5" r="4" fill="#37474F"/></marker>
<marker id="diamond" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="3" markerHeight="3"><path d="M0 5 L5 0 L10 5 L5 10 z" fill="#37474F"/></marker>
</defs>
<rect width="400" height="300" fill="#ffffff"/>
<line x1="20" y1="40" x2="300" y2="40" stroke="#37474F" stroke-width="2" marker-end="url(#arrow)"/>
<line x1="20" y1="100" x2="300" y2="100" stroke="#37474F" stroke-width="2" stroke-dasharray="4 2" marker-end="url(#open)"/>
<line x1="20" y1="160" x2="300" y2="160" stroke="#37474F" stroke-width="2" marker-start="url(#dot)" marker-end="url(#diamond)"/>
</svg>"##
}

#[test]
fn draws_line_ends_as_the_marker_shape_and_size_in_each_target() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "markers.svg", marker_page());

    // PowerPoint: each end is the line end of the marker's shape, and the
    // large arrow is a large one.
    let output = temporary.path().join("markers.pptx");
    let report = svg_to_document(&input, &output, &editable()).unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("standard line end of their shape")),
        "{:?}",
        report.warnings
    );
    let slide = zip_part(&output, "ppt/slides/slide1.xml");
    let document = roxmltree::Document::parse(&slide).unwrap();
    let ends = |name: &str| {
        elements(&document, name)
            .iter()
            .map(|node| {
                (
                    node.attribute("type").unwrap_or("").to_owned(),
                    node.attribute("len").unwrap_or("").to_owned(),
                )
            })
            .filter(|(kind, _)| kind != "none")
            .collect::<Vec<_>>()
    };
    let tails = ends("tailEnd");
    assert!(
        tails.contains(&("triangle".into(), "lg".into())),
        "{tails:?}"
    );
    assert!(tails.iter().any(|(kind, _)| kind == "arrow"), "{tails:?}");
    assert!(tails.iter().any(|(kind, _)| kind == "diamond"), "{tails:?}");
    // The dot is 2.4 line widths across: a small oval.
    assert_eq!(ends("headEnd"), vec![("oval".into(), "sm".into())]);

    // The presentation reads back with its arrowheads drawn and the dashed
    // line still dashed.
    let back = temporary.path().join("back");
    convert_path(&output, &back, &ConvertOptions::default()).unwrap();
    let page = fs::read_to_string(back.join("page-0001.svg")).unwrap();
    assert!(page.contains("-end-"), "{page}");
    assert!(page.contains("stroke-dasharray"), "{page}");

    // draw.io: the same shapes as its own arrow names, sized to the marker
    // in draw.io pixels: 8 line widths of 2.67 less the line draw.io adds.
    let output = temporary.path().join("markers.drawio");
    svg_to_document(&input, &output, &editable()).unwrap();
    let text = fs::read_to_string(&output).unwrap();
    assert!(
        text.contains("endArrow=block;endFill=1;endSize=18.69"),
        "{text}"
    );
    assert!(text.contains("endArrow=open;endFill=0"), "{text}");
    assert!(text.contains("endArrow=diamond;endFill=1"), "{text}");
    assert!(text.contains("startArrow=oval;startFill=1"), "{text}");
}

#[test]
fn splits_a_tall_page_over_rows_excel_can_hold_and_hides_the_grid() {
    let temporary = TempDir::new().unwrap();
    // 1200 points tall: far more than Excel's 409-point row.
    let input = write(
        &temporary,
        "tall.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="300pt" height="1200pt" viewBox="0 0 300 1200">
<rect width="300" height="1200" fill="#ffffff"/>
<rect x="20" y="20" width="260" height="1160" fill="none" stroke="#000000" stroke-width="2"/>
<line x1="20" y1="1100" x2="280" y2="1100" stroke="#cc0000" stroke-width="2"/>
</svg>"##,
    );
    let output = temporary.path().join("tall.xlsx");
    svg_to_document(&input, &output, &editable()).unwrap();

    let sheet = zip_part(&output, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("showGridLines=\"0\""), "{sheet}");
    let document = roxmltree::Document::parse(&sheet).unwrap();
    let heights = elements(&document, "row")
        .iter()
        .filter_map(|row| row.attribute("ht"))
        .map(|height| height.parse::<f64>().unwrap())
        .collect::<Vec<_>>();
    assert!(heights.iter().all(|height| *height <= 409.0), "{heights:?}");
    // Excel prints rows at 0.968 of their height in a workbook in Calibri.
    let total = heights.iter().sum::<f64>() * 0.968;
    assert!((total - 1200.0).abs() < 2.0, "{total} {heights:?}");

    // Read back, the page is as tall as it was and draws no grid.
    let back = temporary.path().join("back");
    convert_path(&output, &back, &ConvertOptions::default()).unwrap();
    let page = fs::read_to_string(back.join("page-0001.svg")).unwrap();
    let document = roxmltree::Document::parse(&page).unwrap();
    let root = document.root_element();
    let height = root.attribute("height").unwrap();
    assert!(
        height.trim_end_matches("pt").parse::<f64>().unwrap() >= 1199.0,
        "{height}"
    );
    let grid = document
        .descendants()
        .find(|node| {
            node.attribute("id")
                .is_some_and(|id| id.starts_with("sheet-grid"))
        })
        .expect("the grid's path, kept for its edges");
    assert!(
        grid.attribute("stroke")
            .is_none_or(|stroke| stroke == "none"),
        "{page}"
    );
}
