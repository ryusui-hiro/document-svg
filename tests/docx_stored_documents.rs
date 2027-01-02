//! `<w:altChunk>`: text that a Word document holds as another document. What
//! Word makes of a web page follows from a PDF that Word exported.

use std::fs;
use std::io::{Cursor, Write};

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// A page of 400 by 400 points with margins of 50 points.
const PAGE: &str = r#"<w:sectPr><w:pgSz w:w="8000" w:h="8000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000" w:header="200" w:footer="200"/></w:sectPr>"#;

/// 2 by 1 pixels.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0xd1, 0x49, 0x20,
    0x56, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x68, 0x68, 0x00, 0x00,
    0x01, 0x83, 0x01, 0x01, 0x18, 0x35, 0x22, 0x15, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44,
    0xae, 0x42, 0x60, 0x82,
];

fn package(body: &str, relationships: &[(&str, &str, &str)], parts: &[(&str, &[u8])]) -> Vec<u8> {
    let document = format!(
        r#"<w:document xmlns:w="w" xmlns:wp="wp" xmlns:a="a" xmlns:pic="pic" xmlns:r="{OFFICE}"><w:body>{body}{PAGE}</w:body></w:document>"#
    );
    let related: String = relationships
        .iter()
        .map(|(id, kind, target)| {
            format!(r#"<Relationship Id="{id}" Type="{OFFICE}/{kind}" Target="{target}"/>"#)
        })
        .collect();
    let related = format!("<Relationships>{related}</Relationships>");
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let own = [
        ("word/document.xml", document.as_bytes()),
        ("word/_rels/document.xml.rels", related.as_bytes()),
    ];
    for (name, content) in own.iter().chain(parts) {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn pages(docx: &[u8]) -> Vec<String> {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("document.docx");
    fs::write(&input, docx).unwrap();
    let output = temporary.path().join("out");
    let result = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    (1..=result.pages.len())
        .map(|page| fs::read_to_string(output.join(format!("page-{page:04}.svg"))).unwrap())
        .collect()
}

/// A document that holds another one between two paragraphs.
fn holding(name: &str, content: &[u8]) -> String {
    let body = format!(
        r#"{}<w:altChunk r:id="held"/>{}"#,
        paragraph("Before"),
        paragraph("After")
    );
    let part = format!("word/{name}");
    pages(&package(
        &body,
        &[("held", "aFChunk", name)],
        &[(&part, content)],
    ))
    .remove(0)
}

fn paragraph(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

/// The `<text>` element that shows `text`.
fn element<'a>(svg: &'a str, text: &str) -> &'a str {
    let at = svg
        .find(&format!(">{text}</tspan>"))
        .unwrap_or_else(|| panic!("no {text}: {svg}"));
    &svg[svg[..at].rfind("<text ").unwrap()..at]
}

fn number(element: &str, name: &str) -> f64 {
    let (_, rest) = element
        .split_once(&format!(" {name}=\""))
        .unwrap_or_else(|| panic!("no {name}: {element}"));
    rest.split(['"', ' ']).next().unwrap().parse().unwrap()
}

#[test]
fn a_page_stored_in_a_document_shows_in_its_place() {
    let svg = holding(
        "page.html",
        br#"<html><head><style>.red{color:#C00000} p.close{margin:0}</style></head><body>
            <p>One
              <b>bold</b> <span class=red>red</span></p><p class="close">Two</p><p class="close">Three</p>
            <h2>Title &amp; more</h2></body></html>"#,
    );
    let y = |text: &str| number(element(&svg, text), "y");
    // Word takes Times New Roman at 12 points for a page that names no font,
    // and leaves 14 points around a paragraph.
    assert!(
        svg.contains(r#"font-family="Times New Roman, serif""#),
        "{svg}"
    );
    assert!(!element(&svg, "One ").contains("font-size"), "{svg}");
    assert!((y("Two") - y("One ") - 27.8).abs() < 0.1, "{svg}");
    assert!((y("Three") - y("Two") - 13.8).abs() < 0.1, "{svg}");
    assert_eq!(number(element(&svg, "Title &amp; more"), "font-size"), 18.0);
    assert!(element(&svg, "red").contains("#C00000"), "{svg}");
    assert!(y("Before") < y("One ") && y("After") > y("Title &amp; more"));
    assert!(!svg.contains("altChunk"), "{svg}");
}

#[test]
fn lists_and_tables_of_a_page_are_lists_and_tables() {
    let svg = holding(
        "page.html",
        br#"<ol start=3><li>three<li>four<ol type=a><li>inner</ol></ol>
            <table width=200 cellspacing=0 cellpadding=0 border=1><tr><td rowspan=2>tall<td>top
            <tr><td align=right>low</table>"#,
    );
    let x = |text: &str| number(element(&svg, text), "x");
    let y = |text: &str| number(element(&svg, text), "y");
    for (label, text) in [("3.", "three"), ("4.", "four"), ("a.", "inner")] {
        assert_eq!(y(label), y(text), "{label}");
    }
    assert!((x("three") - 86.0).abs() < 0.1, "{}", x("three"));
    assert!((x("inner") - 122.0).abs() < 0.1, "{}", x("inner"));
    assert!((y("four") - y("three") - 13.8).abs() < 0.1);
    // The tall cell has its text in the middle of the two rows beside it.
    assert!(y("top") < y("tall") && y("tall") < y("low"), "{svg}");
    assert!(x("tall") < x("top"));
}

#[test]
fn a_table_of_a_page_without_room_between_its_cells_reaches_out_of_the_margin() {
    let start = |style: &str| {
        let page = format!(
            r#"<p>text</p><table style="{style}" cellspacing=0 cellpadding=0 border=0><tr><td style="padding:0 6pt">cell</table>"#
        );
        let svg = holding("page.html", page.as_bytes());
        number(element(&svg, "cell"), "x") - number(element(&svg, "text"), "x")
    };
    assert!(start("border-collapse:collapse").abs() < 0.1);
    assert!((start("") - 6.0).abs() < 0.1, "{}", start(""));
}

#[test]
fn a_web_archive_brings_its_pictures() {
    use base64::Engine;
    let picture = base64::engine::general_purpose::STANDARD.encode(PNG);
    let archive = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"=_x\"\r\n\r\n--=_x\r\nContent-Type: text/html; charset=\"utf-8\"\r\nContent-Transfer-Encoding: quoted-printable\r\nContent-Location: file:///C:/a/page.htm\r\n\r\n<p>caf=C3=A9 <img src=3D\"img/1.png\" width=3D80></p><img src=3D\"lost.png\">\r\n--=_x\r\nContent-Type: image/png\r\nContent-Transfer-Encoding: base64\r\nContent-Location: file:///C:/a/img/1.png\r\n\r\n{picture}\r\n--=_x--\r\n"
    );
    let svg = holding("page.mht", archive.as_bytes());
    assert!(svg.contains("café"), "{svg}");
    let at = svg.find("<image ").unwrap();
    let image = &svg[at..];
    assert_eq!(number(image, "width"), 60.0);
    assert_eq!(number(image, "height"), 30.0);
    assert!(
        svg.contains("a picture that the file does not hold"),
        "{svg}"
    );
}

#[test]
fn a_document_stored_in_a_document_keeps_its_styles_lists_notes_and_pictures() {
    let styled = |text: &str, properties: &str| {
        format!("<w:p><w:pPr>{properties}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>")
    };
    let style = |id: &str| format!(r#"<w:pStyle w:val="{id}"/>"#);
    let item = r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#;
    let noted = |text: &str| {
        format!(
            r#"<w:p><w:r><w:t>{text}</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>"#
        )
    };
    let styles = |name: &str, color: &str| {
        format!(
            r#"<w:styles xmlns:w="w"><w:style w:type="paragraph" w:default="1" w:styleId="N"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Q"><w:name w:val="{name}"/><w:rPr><w:color w:val="{color}"/></w:rPr></w:style></w:styles>"#
        )
    };
    let numbering = |format: &str| {
        format!(
            r#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="{format}"/><w:lvlText w:val="%1)"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
        )
    };
    let notes = |text: &str| {
        format!(
            r#"<w:footnotes xmlns:w="w"><w:footnote w:type="separator" w:id="0"><w:p/></w:footnote><w:footnote w:id="1">{}</w:footnote></w:footnotes>"#,
            paragraph(text)
        )
    };
    let picture = r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="635000" cy="317500"/><wp:docPr id="1" name="p"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="P"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="635000" cy="317500"/></a:xfrm><a:prstGeom prst="rect"/></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let inner = package(
        &(styled("inner style", &style("Q"))
            + &styled("inner item", item)
            + &noted("inner text")
            + picture),
        &[("rId1", "image", "media/i.png")],
        &[
            ("word/media/i.png", PNG),
            ("word/styles.xml", styles("Mine", "00AA00").as_bytes()),
            ("word/numbering.xml", numbering("upperRoman").as_bytes()),
            ("word/footnotes.xml", notes("inner note").as_bytes()),
        ],
    );
    let outer = |chunk: &str, name: &str| {
        pages(&package(
            &(styled("outer item", item)
                + &noted("outer text")
                + chunk
                + &styled("outer style", &style("Q"))
                + &styled("next item", item)),
            &[("rId1", "aFChunk", "held.docx")],
            &[
                ("word/held.docx", &inner),
                ("word/styles.xml", styles(name, "AA0000").as_bytes()),
                ("word/numbering.xml", numbering("decimal").as_bytes()),
                ("word/footnotes.xml", notes("outer note").as_bytes()),
            ],
        ))
        .remove(0)
    };
    let held = r#"<w:altChunk r:id="rId1"/>"#;
    let svg = outer(held, "Other");
    let y = |text: &str| number(element(&svg, text), "y");
    for (label, text) in [
        ("1)", "outer item"),
        ("I)", "inner item"),
        ("2)", "next item"),
    ] {
        assert_eq!(y(label), y(text), "{label}");
    }
    // Two styles of one id but of other names stay apart.
    assert!(element(&svg, "inner style").contains("#00AA00"), "{svg}");
    assert!(element(&svg, "outer style").contains("#AA0000"), "{svg}");
    assert!(y("outer note") < y("inner note"), "{svg}");
    assert!(svg.contains("<image "), "{svg}");

    // Of two styles of one name, Word keeps the document's own, unless the
    // text is to match its source.
    let svg = outer(held, "Mine");
    assert!(element(&svg, "inner style").contains("#AA0000"), "{svg}");
    let held = r#"<w:altChunk r:id="rId1"><w:altChunkPr><w:matchSrc/></w:altChunkPr></w:altChunk>"#;
    let svg = outer(held, "Mine");
    assert!(element(&svg, "inner style").contains("#00AA00"), "{svg}");
    assert!(element(&svg, "outer style").contains("#AA0000"), "{svg}");
}

#[test]
fn plain_text_has_a_paragraph_for_each_line_and_rtf_is_named_as_left_out() {
    let svg = holding("notes.txt", "first\r\nsecond 2 < 3\r\n".as_bytes());
    let y = |text: &str| number(element(&svg, text), "y");
    assert!(y("Before") < y("first") && y("first") < y("second 2 &lt; 3"));
    let svg = holding("notes.rtf", br"{\rtf1 hidden words}");
    assert!(!svg.contains("hidden words"), "{svg}");
    assert!(svg.contains("altChunk"), "{svg}");
}
