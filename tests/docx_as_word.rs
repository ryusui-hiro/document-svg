//! Word documents laid out the way Word lays them out. The positions these
//! tests expect follow from rules checked against PDFs that Word exported
//! from Japanese documents.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// A page of 400 by 300 points with margins of 50 points.
const PAGE: &str = r#"<w:pgSz w:w="8000" w:h="6000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000" w:header="200" w:footer="200"/>"#;

const STYLES: &str = r#"<w:styles xmlns:w="w"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="ＭＳ 明朝" w:eastAsia="ＭＳ 明朝" w:hAnsi="ＭＳ 明朝"/><w:sz w:val="20"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="character" w:styleId="Link"><w:name w:val="Hyperlink"/><w:rPr><w:color w:val="0000FF"/><w:u w:val="single"/></w:rPr></w:style></w:styles>"#;

fn pages_with(body: &str, section: &str, extra: &[(&str, &[u8])]) -> Vec<String> {
    let document = format!(
        r#"<w:document xmlns:w="w" xmlns:wp="wp" xmlns:a="a" xmlns:pic="pic" xmlns:wps="wps" xmlns:mc="mc" xmlns:v="v" xmlns:o="o" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>{body}<w:sectPr>{PAGE}{section}</w:sectPr></w:body></w:document>"#
    );
    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let relationships = format!(
        r#"<Relationships><Relationship Id="rId1" Type="{office}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="{office}/image" Target="media/image1.png"/></Relationships>"#
    );
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("word/document.xml", document.as_bytes()),
        ("word/styles.xml", STYLES.as_bytes()),
        ("word/_rels/document.xml.rels", relationships.as_bytes()),
    ];
    entries.extend(extra);
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("document.docx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    for (name, content) in entries {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    let result = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    (1..=result.pages.len())
        .map(|page| fs::read_to_string(output.join(format!("page-{page:04}.svg"))).unwrap())
        .collect()
}

fn pages(body: &str) -> Vec<String> {
    pages_with(body, "", &[])
}

fn paragraph(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

fn attribute(element: &str, name: &str) -> Option<String> {
    let (_, rest) = element.split_once(&format!(" {name}=\""))?;
    Some(rest.split('"').next()?.to_owned())
}

/// The start of the `<text>` element that holds `text`, and its position.
fn position(svg: &str, text: &str) -> (f64, f64) {
    let at = svg
        .find(&format!(">{text}</tspan>"))
        .unwrap_or_else(|| panic!("no {text}: {svg}"));
    let element = &svg[svg[..at].rfind("<text ").unwrap()..at];
    let number = |name| {
        let value = attribute(element, name).unwrap();
        value.split(' ').next().unwrap().parse::<f64>().unwrap()
    };
    (number("x"), number("y"))
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 0.1
}

fn png() -> Vec<u8> {
    let mut data = Vec::new();
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(
            &mut std::io::Cursor::new(&mut data),
            image::ImageFormat::Png,
        )
        .unwrap();
    data
}

#[test]
fn a_line_of_japanese_is_as_high_as_word_makes_it() {
    let pages = pages(&(paragraph("一行目") + &paragraph("二行目")));
    let (first, second) = (position(&pages[0], "一行目"), position(&pages[0], "二行目"));
    // 1.3 times the size of a font whose ascent and descent make up 1 em.
    assert!(close(second.1 - first.1, 13.0), "{first:?} {second:?}");
}

#[test]
fn a_picture_on_a_line_of_its_own_is_as_high_as_the_line() {
    let picture = r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="508000" cy="508000"/><wp:effectExtent l="0" t="12700" r="0" b="25400"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId2"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let body = paragraph("上") + picture + &paragraph("下");
    let pages = pages_with(&body, "", &[("word/media/image1.png", &png())]);
    let gap = position(&pages[0], "下").1 - position(&pages[0], "上").1;
    // The outline takes a point above and two below.
    assert!(close(gap, 13.0 + 43.0), "{gap}");
}

#[test]
fn a_page_break_at_the_end_of_a_paragraph_leaves_no_line_on_the_next_page() {
    let broken = r#"<w:p><w:r><w:t>前</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>"#;
    let pages = pages(&(broken.to_owned() + &paragraph("後")));
    assert_eq!(pages.len(), 2);
    let (before, after) = (position(&pages[0], "前"), position(&pages[1], "後"));
    assert!(close(before.1, after.1), "{before:?} {after:?}");
}

#[test]
fn a_paragraph_that_only_ends_a_section_takes_no_line() {
    let end = format!(
        r#"<w:p><w:pPr><w:sectPr><w:type w:val="continuous"/>{PAGE}</w:sectPr></w:pPr></w:p>"#
    );
    let body = paragraph("前") + &end + &paragraph("後");
    let pages = pages_with(&body, r#"<w:type w:val="continuous"/>"#, &[]);
    let gap = position(&pages[0], "後").1 - position(&pages[0], "前").1;
    assert!(close(gap, 13.0), "{gap}");
}

#[test]
fn the_character_grid_widens_latin_letters_half_as_much_as_kanji() {
    // In 4096ths of a point: two points for a kanji and one for a letter.
    let start = |text: &str| {
        let line = format!(
            r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
        );
        let grid = r#"<w:docGrid w:type="linesAndChars" w:linePitch="360" w:charSpace="8192"/>"#;
        position(&pages_with(&line, grid, &[])[0], text).0
    };
    let (kanji, letters) = (start("漢字漢字"), start("abcd"));
    assert!(close(kanji, 350.0 - 4.0 * 12.0), "{kanji}");
    assert!(close(letters, 350.0 - 4.0 * 6.0), "{letters}");
}

#[test]
fn a_table_of_contents_does_not_look_like_links() {
    let body = r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> TOC \o "1-3" \h </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:rPr><w:rStyle w:val="Link"/></w:rPr><w:t>目次の行</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p><w:p><w:r><w:rPr><w:rStyle w:val="Link"/></w:rPr><w:t>本文のリンク</w:t></w:r></w:p>"#;
    let svg = pages(body).remove(0);
    let element = |text: &str| {
        let at = svg.find(&format!(">{text}</tspan>")).unwrap();
        svg[svg[..at].rfind("<text ").unwrap()..at].to_uppercase()
    };
    assert!(!element("目次の行").contains("0000FF"), "{svg}");
    assert!(element("本文のリンク").contains("0000FF"), "{svg}");
}

/// A text box 100 by 40 points, 20 points right of the text and below it.
fn text_box(properties: &str, body_properties: &str, content: &str) -> String {
    format!(
        r#"<w:p><w:r><w:drawing><wp:anchor simplePos="0" behindDoc="0"><wp:positionH relativeFrom="column"><wp:posOffset>254000</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>254000</wp:posOffset></wp:positionV><wp:extent cx="1270000" cy="508000"/><wp:wrapNone/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="508000"/></a:xfrm>{properties}</wps:spPr><wps:txbx><w:txbxContent>{content}</w:txbxContent></wps:txbx><wps:bodyPr lIns="0" tIns="0" rIns="0" bIns="0" {body_properties}/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r></w:p>"#
    )
}

#[test]
fn a_text_box_that_does_not_wrap_keeps_its_text_on_one_line() {
    let long = "一行に収まらない長さの文字を入れた枠";
    let body = text_box("", r#"wrap="none""#, &paragraph(long));
    let svg = pages(&body).remove(0);
    let (x, _) = position(&svg, long);
    assert!(close(x, 70.0), "{x}");
    let body = text_box("", r#"wrap="square""#, &paragraph(long));
    assert!(!pages(&body)[0].contains(long));
}

#[test]
fn a_shape_is_drawn_with_its_outline_and_its_text_inside() {
    let body = text_box(
        r#"<a:prstGeom prst="roundRect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="DDEEFF"/></a:solidFill><a:ln w="12700"><a:solidFill><a:srgbClr val="112233"/></a:solidFill></a:ln>"#,
        r#"anchor="ctr""#,
        &paragraph("枠の中"),
    );
    let svg = pages(&body).remove(0);
    assert!(svg.to_uppercase().contains("#DDEEFF"), "{svg}");
    assert!(svg.contains("#112233"), "{svg}");
    let (x, y) = position(&svg, "枠の中");
    // 50 + 20 across and clear of the round corner, 0.29 of its radius; the
    // line's middle is that of the shape, 50 + 20 + 20.
    assert!(close(x, 70.0 + 40.0 / 6.0 * 0.29289), "{x}");
    assert!((90.0..96.0).contains(&y), "{y}");
}

#[test]
fn a_table_row_that_does_not_fit_moves_on_when_it_may_not_split() {
    let filler: String = (0..14).map(|_| paragraph("行")).collect();
    let row = |properties: &str| {
        format!(
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:trPr>{properties}</w:trPr><w:tc>{}{}{}</w:tc></w:tr></w:tbl>"#,
            paragraph("甲"),
            paragraph("乙"),
            paragraph("丙")
        )
    };
    let split = pages(&(filler.clone() + &row("")));
    assert!(split[0].contains(">甲<") && split[1].contains(">丙<"));
    let whole = pages(&(filler + &row("<w:cantSplit/>")));
    assert!(!whole[0].contains(">甲<") && whole[1].contains(">甲<"));
}

#[test]
fn a_repeated_header_row_keeps_room_for_the_line_under_it() {
    let cell = |borders: &str, text: &str| {
        format!(
            "<w:tc><w:tcPr><w:tcBorders>{borders}</w:tcBorders></w:tcPr>{}</w:tc>",
            paragraph(text)
        )
    };
    let header = cell(r#"<w:bottom w:val="double" w:sz="16"/>"#, "見出し");
    let rows: String = (1..=20)
        .map(|row| format!("<w:tr>{}</w:tr>", cell("", &format!("{row}行"))))
        .collect();
    let body = format!(
        r#"<w:tbl><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:trPr><w:tblHeader/></w:trPr>{header}</w:tr>{rows}</w:tbl>"#
    );
    let pages = pages(&body);
    let gap = |page: &str, row: &str| position(page, row).1 - position(page, "見出し").1;
    let next = (1..=20)
        .map(|row| format!("{row}行"))
        .find(|row| pages[1].contains(&format!(">{row}<")))
        .unwrap();
    let (first, second) = (gap(&pages[0], "1行"), gap(&pages[1], &next));
    assert!(close(first, second), "{first} {second}");
    assert!(first > 18.0, "{first}");
}

#[test]
fn the_line_over_a_row_comes_on_top_of_its_least_height() {
    let row = |text: &str| {
        format!(
            r#"<w:tr><w:trPr><w:trHeight w:val="600"/></w:trPr><w:tc><w:tcPr><w:tcBorders><w:top w:val="single" w:sz="16"/></w:tcBorders></w:tcPr>{}</w:tc></w:tr>"#,
            paragraph(text)
        )
    };
    let body = format!(
        r#"<w:tbl><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>{}{}</w:tbl>"#,
        row("甲"),
        row("乙")
    );
    let pages = pages(&body);
    let gap = position(&pages[0], "乙").1 - position(&pages[0], "甲").1;
    assert!(close(gap, 32.0), "{gap}");
}
