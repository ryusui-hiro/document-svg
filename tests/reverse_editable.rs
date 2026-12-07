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
fn rebuilds_docx_text_as_paragraphs_over_the_vector_art() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "page.svg", &mixed_page());
    let output = temporary.path().join("page.docx");

    let report = svg_to_document(&input, &output, &editable()).unwrap();

    let summary = report.editable.as_ref().unwrap();
    assert_eq!(summary.pages_rebuilt, 1);
    assert!(summary.paragraphs >= 1, "{summary:?}");
    assert_eq!(summary.images, 1, "{summary:?}");
    assert!(
        summary
            .approximations
            .keys()
            .any(|note| note.contains("kept as one picture behind the text")),
        "{summary:?}"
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

    let back = convert_path(
        &output,
        temporary.path().join("back"),
        &ConvertOptions::default(),
    )
    .unwrap();
    assert!(back.page_count >= 2);
}

#[test]
fn keeps_pages_that_are_not_worksheets_as_pictures_in_xlsx_and_says_so() {
    let temporary = TempDir::new().unwrap();
    let input = write(&temporary, "page.svg", &mixed_page());
    let output = temporary.path().join("page.xlsx");

    let report = svg_to_document(&input, &output, &editable()).unwrap();

    let summary = report.editable.as_ref().unwrap();
    assert_eq!(summary.pages_rebuilt, 0);
    assert_eq!(summary.pages_kept_as_pictures, 1);
    assert_eq!(summary.cells, 0);
    assert!(
        report.warnings[0].contains("rebuilt no page"),
        "{:?}",
        report.warnings
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("not a worksheet")),
        "{:?}",
        report.warnings
    );
    assert!(zip_part(&output, "xl/drawings/drawing1.xml").contains("svgBlip"));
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
