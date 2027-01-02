//! Word documents laid out the way Word lays them out. The positions these
//! tests expect follow from rules checked against PDFs that Word exported.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// A page of 400 by 300 points with margins of 50 points.
const PAGE: &str = r#"<w:pgSz w:w="8000" w:h="6000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000" w:header="200" w:footer="200"/>"#;

const STYLES: &str = r#"<w:styles xmlns:w="w"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="ＭＳ 明朝" w:eastAsia="ＭＳ 明朝" w:hAnsi="ＭＳ 明朝"/><w:sz w:val="20"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults><w:style w:type="character" w:styleId="Link"><w:name w:val="Hyperlink"/><w:rPr><w:color w:val="0000FF"/><w:u w:val="single"/></w:rPr></w:style></w:styles>"#;

fn pages_with(body: &str, section: &str, extra: &[(&str, &[u8])]) -> Vec<String> {
    let document = format!(
        r#"<w:document xmlns:w="w" xmlns:wp="wp" xmlns:a="a" xmlns:pic="pic" xmlns:wps="wps" xmlns:mc="mc" xmlns:v="v" xmlns:o="o" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>{body}<w:sectPr>{PAGE}{section}</w:sectPr></w:body></w:document>"#
    );
    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let mut relationships = format!(
        r#"<Relationships><Relationship Id="rId1" Type="{office}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="{office}/image" Target="media/image1.png"/>"#
    );
    for (name, _) in extra {
        let part = name.trim_start_matches("word/").trim_end_matches(".xml");
        if matches!(
            part,
            "settings" | "numbering" | "header" | "footer" | "footnotes" | "fontTable"
        ) {
            relationships += &format!(
                r#"<Relationship Id="{part}" Type="{office}/{part}" Target="{part}.xml"/>"#
            );
        }
    }
    relationships += "</Relationships>";
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("word/document.xml", document.as_bytes()),
        ("word/_rels/document.xml.rels", relationships.as_bytes()),
    ];
    if !extra.iter().any(|(name, _)| *name == "word/styles.xml") {
        entries.push(("word/styles.xml", STYLES.as_bytes()));
    }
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
        let value = attribute(element, name).unwrap_or("0".into());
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
fn the_character_grid_widens_letters_like_kanji_or_half_as_much() {
    // In 4096ths of a point: two points for a kanji.
    let start = |text: &str, more: &str| {
        let line = formatted(r#"<w:jc w:val="right"/>"#, text);
        let grid = r#"<w:docGrid w:type="linesAndChars" w:linePitch="360" w:charSpace="8192"/>"#;
        let settings = settings(15, more);
        let extra: [(&str, &[u8]); 1] = [("word/settings.xml", settings.as_bytes())];
        position(&pages_with(&line, grid, &extra)[0], text).0
    };
    for (more, letter) in [("", 7.0), (BALANCED, 6.0)] {
        let (kanji, letters) = (start("漢字漢字", more), start("abcd", more));
        assert!(close(kanji, 350.0 - 4.0 * 12.0), "{kanji}");
        assert!(close(letters, 350.0 - 4.0 * letter), "{letters}");
    }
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
    // 50 + 20 across and clear of the round corner, 0.29 of its radius, and
    // of half the outline; the
    // line's middle is that of the shape, 50 + 20 + 20.
    assert!(close(x, 70.0 + 40.0 / 6.0 * 0.29289 + 0.5), "{x}");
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

/// Styles with Arial at 10 points, and `more` after the defaults.
fn arial(paragraphs: &str, more: &str) -> String {
    format!(
        r#"<w:styles xmlns:w="w"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:rPrDefault>{paragraphs}</w:docDefaults>{more}</w:styles>"#
    )
}

fn arial_pages(body: &str, extra: &[(&str, &[u8])]) -> Vec<String> {
    let styles = arial("<w:pPrDefault/>", "");
    let mut entries: Vec<(&str, &[u8])> = vec![("word/styles.xml", styles.as_bytes())];
    entries.extend(extra);
    pages_with(body, "", &entries)
}

/// A line of 10 points in Arial: the ascent, the descent and the line gap of
/// the font.
const ARIAL_LINE: f64 = 11.5;

fn formatted(properties: &str, text: &str) -> String {
    format!("<w:p><w:pPr>{properties}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>")
}

#[test]
fn a_line_is_as_high_as_its_font_says() {
    let pages = arial_pages(&(paragraph("one") + &paragraph("two")), &[]);
    let gap = position(&pages[0], "two").1 - position(&pages[0], "one").1;
    assert!(close(gap, ARIAL_LINE), "{gap}");
}

#[test]
fn a_hidden_paragraph_mark_joins_two_paragraphs_on_one_line() {
    for mark in [
        "<w:vanish/><w:specVanish/>",
        r#"<w:del w:id="1" w:author="a"/>"#,
    ] {
        let body = formatted(&format!("<w:rPr>{mark}</w:rPr>"), "Heading.")
            + &paragraph("Text")
            + &paragraph("Next");
        let pages = arial_pages(&body, &[]);
        let svg = &pages[0];
        let gap = position(svg, "Next").1 - position(svg, "Heading.Text").1;
        assert!(close(gap, ARIAL_LINE), "{mark}: {svg}");
    }
}

#[test]
fn a_paragraph_after_a_page_break_starts_at_the_top_of_its_page() {
    let broken = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;
    let body = paragraph("before") + broken + &formatted(r#"<w:spacing w:before="480"/>"#, "after");
    let pages = arial_pages(&body, &[]);
    assert_eq!(pages.len(), 2);
    let (before, after) = (position(&pages[0], "before"), position(&pages[1], "after"));
    assert!(close(before.1, after.1), "{before:?} {after:?}");
}

#[test]
fn a_blank_page_comes_before_an_odd_page_where_odd_and_even_differ() {
    let end = format!(r#"<w:p><w:pPr><w:sectPr>{PAGE}</w:sectPr></w:pPr></w:p>"#);
    let body = paragraph("first") + &end + &paragraph("second");
    let settings: &[u8] = br#"<w:settings xmlns:w="w"><w:evenAndOddHeaders/></w:settings>"#;
    let section = r#"<w:type w:val="oddPage"/>"#;
    let pages = pages_with(&body, section, &[("word/settings.xml", settings)]);
    assert_eq!(pages.len(), 3);
    assert!(!pages[1].contains("<text"), "{}", pages[1]);
}

fn anchored(level: &str, behind: u8, color: &str) -> String {
    format!(
        r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor relativeHeight="{level}" behindDoc="{behind}"><wp:positionH relativeFrom="page"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="1270000" cy="1270000"/><wp:wrapNone/><a:graphic><a:graphicData><wps:wsp><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="1270000"/></a:xfrm><a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="{color}"/></a:solidFill></wps:spPr><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r>"#
    )
}

#[test]
fn floating_objects_are_stacked_in_their_own_order() {
    let body = format!(
        "<w:p>{}{}{}<w:r><w:t>text</w:t></w:r></w:p>",
        anchored("30", 0, "AA0000"),
        anchored("20", 0, "00AA00"),
        anchored("40", 1, "0000AA"),
    );
    let pages = arial_pages(&body, &[]);
    let at = |what: &str| pages[0].find(what).unwrap_or_else(|| panic!("no {what}"));
    let order = [at("#0000AA"), at(">text<"), at("#00AA00"), at("#AA0000")];
    assert!(order.is_sorted(), "{order:?}");
}

fn cell(properties: &str, content: &str) -> String {
    format!(
        r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/>{properties}</w:tcPr>{content}</w:tc>"#
    )
}

fn two_columns(properties: &str, rows: &str) -> String {
    format!(
        r#"<w:tbl><w:tblPr>{properties}<w:tblW w:w="5000" w:type="dxa"/><w:tblBorders><w:top w:val="single" w:sz="8"/><w:left w:val="single" w:sz="8"/><w:bottom w:val="single" w:sz="8"/><w:right w:val="single" w:sz="8"/><w:insideH w:val="single" w:sz="8"/><w:insideV w:val="single" w:sz="8"/></w:tblBorders></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="3000"/></w:tblGrid>{rows}</w:tbl>"#
    )
}

#[test]
fn the_first_column_of_a_right_to_left_table_stands_at_the_right() {
    let row = format!(
        "<w:tr>{}{}</w:tr>",
        cell("", &paragraph("one")),
        cell("", &paragraph("two"))
    );
    let pages = arial_pages(&two_columns("<w:bidiVisual/>", &row), &[]);
    let (one, two) = (position(&pages[0], "one"), position(&pages[0], "two"));
    // Both cells ask for as much of the 250 points up to the margin at 350.
    assert!(close(one.0 - two.0, 125.0), "{one:?} {two:?}");
}

#[test]
fn the_line_between_two_cells_is_drawn_once() {
    let row = format!(
        "<w:tr>{}{}</w:tr>",
        cell("", &paragraph("one")),
        cell("", &paragraph("two"))
    );
    let pages = arial_pages(&two_columns("", &(row.clone() + &row)), &[]);
    let lines = pages[0]
        .matches(r#"data-content-kind="table-border""#)
        .count();
    // Four cells: a line over each of the first two, and under and at the
    // right of all, and one at the left of each row.
    assert_eq!(lines, 12, "{}", pages[0]);
}

#[test]
fn a_cell_that_hides_its_mark_can_be_lower_than_a_line() {
    let height = |properties: &str| {
        let empty = "<w:p/>";
        let row = format!(
            "<w:tr>{}{}</w:tr>",
            cell(properties, empty),
            cell(properties, empty)
        );
        let full = format!(
            "<w:tr>{}{}</w:tr>",
            cell("", &paragraph("one")),
            cell("", &paragraph("two"))
        );
        let body = two_columns("", &(full + &row)) + &paragraph("after");
        let pages = arial_pages(&body, &[]);
        position(&pages[0], "after").1 - position(&pages[0], "one").1
    };
    let (shown, hidden) = (height(""), height("<w:hideMark/>"));
    assert!(shown - hidden > ARIAL_LINE - 3.0, "{shown} {hidden}");
}

#[test]
fn a_header_shows_the_heading_of_its_page() {
    let field = |kind: &str, text: &str| {
        format!(
            r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> {kind} </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>{text}</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#
        )
    };
    let header = format!(
        r#"<w:hdr xmlns:w="w"><w:p>{}</w:p></w:hdr>"#,
        field(r#"STYLEREF "Chapter""#, "Stale")
    );
    let styles = arial(
        "<w:pPrDefault/>",
        r#"<w:style w:type="paragraph" w:styleId="C1"><w:name w:val="Chapter"/></w:style>"#,
    );
    let chapter = |text: &str| formatted(r#"<w:pStyle w:val="C1"/>"#, text);
    let broken = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;
    let body = chapter("Birds") + broken + &chapter("Fish") + broken + &paragraph("more");
    let pages = pages_with(
        &body,
        r#"<w:headerReference w:type="default" r:id="header"/>"#,
        &[
            ("word/styles.xml", styles.as_bytes()),
            ("word/header.xml", header.as_bytes()),
        ],
    );
    assert_eq!(pages.len(), 3);
    for (page, heading) in pages.iter().zip(["Birds", "Fish", "Fish"]) {
        assert!(position(page, heading).1 < 50.0, "{heading}: {page}");
        assert!(!page.contains("Stale"));
    }
}

#[test]
fn a_heading_in_a_header_is_in_the_font_of_the_field() {
    let times = r#"<w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/></w:rPr>"#;
    let field = field(r#"STYLEREF "Chapter""#, "Stale").replace("<w:r>", &format!("<w:r>{times}"));
    let header = format!(r#"<w:hdr xmlns:w="w"><w:p>{field}</w:p></w:hdr>"#);
    let styles = arial(
        "<w:pPrDefault/>",
        r#"<w:style w:type="paragraph" w:styleId="C1"><w:name w:val="Chapter"/></w:style>"#,
    );
    let pages = pages_with(
        &formatted(r#"<w:pStyle w:val="C1"/>"#, "Birds"),
        r#"<w:headerReference w:type="default" r:id="header"/>"#,
        &[
            ("word/styles.xml", styles.as_bytes()),
            ("word/header.xml", header.as_bytes()),
        ],
    );
    let text = &pages[0][pages[0].find("docx-header").unwrap()..];
    let text = &text[..text.find("Birds").unwrap()];
    assert!(text.contains("Times New Roman"), "{text}");
}

#[test]
fn arabic_text_has_the_size_and_weight_for_complex_scripts() {
    let body = r#"<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/><w:bCs/><w:sz w:val="20"/><w:szCs w:val="32"/></w:rPr><w:t>كتاب</w:t></w:r></w:p>"#;
    let pages = arial_pages(body, &[]);
    let svg = &pages[0];
    let at = svg.find("كتاب").unwrap();
    let element = &svg[svg[..at].rfind("<text ").unwrap()..at];
    assert!(element.contains(r#"font-size="16""#), "{element}");
    assert!(element.contains(r#"font-weight="700""#), "{element}");
    assert!(element.contains(r#"text-anchor="end""#), "{element}");
}

#[test]
fn arabic_text_without_a_size_of_its_own_has_ten_points() {
    let body = r#"<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/><w:sz w:val="32"/></w:rPr><w:t>كتاب</w:t></w:r></w:p>"#;
    let svg = arial_pages(body, &[]).remove(0);
    let at = svg.find("كتاب").unwrap();
    let element = &svg[svg[..at].rfind("<text ").unwrap()..at];
    assert!(element.contains(r#"font-size="10""#), "{element}");
}

#[test]
fn a_font_named_by_its_face_is_the_family_in_that_weight() {
    let body = r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="Arial Bold" w:hAnsi="Arial Bold"/></w:rPr><w:t>word</w:t></w:r></w:p>"#;
    let pages = arial_pages(body, &[]);
    let svg = &pages[0];
    let at = svg.find(">word<").unwrap();
    let element = &svg[svg[..at].rfind("<text ").unwrap()..at];
    assert!(element.contains(r#"font-weight="700""#), "{element}");
    assert!(!svg.contains("Arial Bold"), "{svg}");
}

#[test]
fn paragraphs_are_spaced_as_in_a_blank_document_where_the_file_says_nothing() {
    let gap = |settings: &[u8]| {
        let styles = arial("", "");
        let pages = pages_with(
            &(paragraph("one") + &paragraph("two")),
            "",
            &[
                ("word/styles.xml", styles.as_bytes()),
                ("word/settings.xml", settings),
            ],
        );
        position(&pages[0], "two").1 - position(&pages[0], "one").1
    };
    let old = gap(br#"<w:settings xmlns:w="w"/>"#);
    let today = gap(br#"<w:settings xmlns:w="w"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#);
    assert!(close(old, today), "{old}");
    assert!(close(today, ARIAL_LINE * 278.0 / 240.0 + 8.0), "{today}");
}

#[test]
fn a_list_can_change_a_level_of_its_kind() {
    let numbering: &[u8] = br#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:lvl w:ilvl="0"><w:start w:val="3"/><w:numFmt w:val="upperRoman"/><w:lvlText w:val="(%1)"/></w:lvl></w:lvlOverride></w:num></w:numbering>"#;
    let item = formatted(
        r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#,
        "item",
    );
    let pages = arial_pages(&item, &[("word/numbering.xml", numbering)]);
    assert!(pages[0].contains("(III)"), "{}", pages[0]);
}

#[test]
fn tab_stops_of_right_to_left_paragraphs_count_from_the_right() {
    let body = r#"<w:p><w:pPr><w:bidi/><w:tabs><w:tab w:val="left" w:pos="2000"/></w:tabs></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>كتاب</w:t></w:r><w:r><w:tab/></w:r><w:r><w:t>7</w:t></w:r></w:p>"#;
    let pages = arial_pages(body, &[]);
    let (x, _) = position(&pages[0], "\u{202b}7\u{202c}");
    assert!(close(x, 350.0 - 100.0), "{x}");
}

#[test]
fn content_kept_in_another_format_is_reported() {
    let body = paragraph("one") + r#"<w:altChunk r:id="rId9"/>"#;
    let pages = arial_pages(&body, &[]);
    assert!(pages[0].contains("altChunk"), "{}", pages[0]);
}

#[test]
fn a_right_to_left_justified_line_fills_its_room() {
    let words = "كلمات كثيرة تملأ أكثر من سطر واحد في هذه الصفحة الضيقة ".repeat(4);
    let body = format!(
        r#"<w:p><w:pPr><w:bidi/><w:jc w:val="both"/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>{}</w:t></w:r></w:p>"#,
        words.trim()
    );
    let pages = arial_pages(&body, &[]);
    // Every line but the last.
    let lines = pages[0].matches("<text ").count();
    let spread = pages[0].matches(" word-spacing=").count();
    assert!(lines > 1 && spread == lines - 1, "{}", pages[0]);
}

#[test]
fn a_font_of_unknown_widths_is_named_in_a_warning() {
    let body = r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="Made Up Sans" w:hAnsi="Made Up Sans"/></w:rPr><w:t>word</w:t></w:r></w:p>"#;
    let pages = arial_pages(body, &[]);
    assert!(
        pages[0].contains("Made Up Sans\\\" is laid out"),
        "{}",
        pages[0]
    );
    let known = arial_pages(&paragraph("word"), &[]);
    assert!(known[0].contains(r#""warnings":[]"#), "{}", known[0]);
}

#[test]
fn ruby_stands_above_its_text() {
    let ruby = |align: &str, reading: &str, base: &str| {
        format!(
            r#"<w:r><w:ruby><w:rubyPr><w:rubyAlign w:val="{align}"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/></w:rubyPr><w:rt><w:r><w:rPr><w:sz w:val="10"/></w:rPr><w:t>{reading}</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>{base}</w:t></w:r></w:rubyBase></w:ruby></w:r>"#
        )
    };
    let word = |text: &str| format!("<w:r><w:t>{text}</w:t></w:r>");
    let svg = &pages(&format!(
        "{}<w:p>{}{}{}{}{}</w:p>{}",
        paragraph("前の行"),
        word("この"),
        ruby("center", "かん", "漢字"),
        word("と"),
        ruby("center", "こころざし", "志"),
        word("を読む"),
        paragraph("次の行"),
    ))[0];
    // A reading of 10 points stands in the middle over 20 points of text.
    let (x, y) = position(svg, "漢字");
    assert!(close(x, 70.0), "{x}");
    let (over, above) = position(svg, "かん");
    assert!(close(over, 75.0) && close(y - above, 9.0), "{over} {above}");
    // A reading of 25 points makes room for itself, and the text of ten
    // stands in the middle under it.
    assert!(close(position(svg, "志").0, 107.5));
    assert!(close(position(svg, "こころざし").0, 100.0));
    assert!(close(position(svg, "を読む").0, 125.0));
    // Only that line is higher.
    let before = position(svg, "前の行").1;
    let after = position(svg, "次の行").1;
    assert!(y - before > after - y + 1.0, "{before} {y} {after}");
    // Its characters may share the room.
    let spread = &pages(&format!(
        "<w:p>{}</w:p><w:p>{}</w:p>",
        ruby("distributeSpace", "かん", "漢字"),
        ruby("distributeLetter", "よみ", "漢字"),
    ))[0];
    assert!(close(position(spread, "かん").0, 52.5));
    assert!(close(position(spread, "よみ").0, 50.0));
}

#[test]
fn lines_have_their_numbers_in_the_margin() {
    let numbered = |attributes: &str, body: &str| {
        pages_with(body, &format!("<w:lnNumType {attributes}/>"), &[])
    };
    let quiet = "<w:p><w:pPr><w:suppressLineNumbers/></w:pPr><w:r><w:t>静か</w:t></w:r></w:p>";
    let break_page = r#"<w:p><w:r><w:t>四</w:t><w:br w:type="page"/></w:r></w:p>"#;
    let body = [
        paragraph("一"),
        "<w:p/>".into(),
        quiet.into(),
        paragraph("三"),
        break_page.into(),
        paragraph("五"),
    ]
    .concat();
    let numbers = |svg: &str| {
        svg.split("<text ")
            .filter(|element| element.contains("line-number"))
            .map(|element| {
                let (_, text) = element.split_once("<tspan").unwrap();
                let text = text.split_once('>').unwrap().1;
                text.split('<').next().unwrap().to_owned()
            })
            .collect::<Vec<_>>()
    };
    let svg = numbered(r#"w:countBy="1""#, &body);
    // An empty line counts, one of a paragraph that asks for none does not,
    // and each page starts anew.
    assert_eq!(numbers(&svg[0]), ["1", "2", "3", "4"]);
    assert_eq!(numbers(&svg[1]), ["1"]);
    let element = &svg[0][svg[0].find("docx-line-number").unwrap()..];
    assert_eq!(attribute(element, "text-anchor").as_deref(), Some("end"));
    // Word leaves a quarter of an inch.
    assert_eq!(attribute(element, "x").as_deref(), Some("32"));
    let every_other = numbered(
        r#"w:countBy="2" w:start="1" w:distance="200" w:restart="continuous""#,
        &body,
    );
    assert_eq!(numbers(&every_other[0]), ["2", "4"]);
    assert_eq!(numbers(&every_other[1]), ["6"]);
    assert!(every_other[0].contains(r#"x="40""#));
}

#[test]
fn a_right_to_left_table_reaches_out_of_the_right_margin() {
    let table = r#"<w:tbl><w:tblPr><w:bidiVisual/><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:left w:w="108" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>右</w:t></w:r></w:p></w:tc><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>左</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>"#;
    let svg = &pages(table)[0];
    // Two columns of 100 points that end 5.4 points past the margin at 350.
    assert!(close(position(svg, "左").0, 160.8), "{svg}");
    assert!(close(position(svg, "右").0, 260.8));
}

#[test]
fn the_text_of_a_shaded_merged_cell_stays_in_view() {
    let merged =
        |state: &str| format!(r#"<w:vMerge{state}/><w:shd w:val="clear" w:fill="C0D0E0"/>"#);
    let row = |state: &str, left: &str, right: &str| {
        format!(
            "<w:tr>{}{}</w:tr>",
            cell(&merged(state), left),
            cell("", &paragraph(right))
        )
    };
    let tall = paragraph("one") + &paragraph("two") + &paragraph("three");
    let rows = row(r#" w:val="restart""#, &tall, "r1")
        + &row("", "<w:p/>", "r2")
        + &row("", "<w:p/>", "r3");
    let svg = &arial_pages(&two_columns("", &rows), &[])[0];
    // The top cell paints the whole block, once, before its text.
    assert_eq!(svg.matches(r##"fill="#C0D0E0""##).count(), 1, "{svg}");
    assert!(svg.find("#C0D0E0").unwrap() < svg.find(">three<").unwrap());
}

#[test]
fn a_row_with_a_height_does_not_grow_for_text_that_runs_up() {
    let long = "a label longer than its row";
    let height = |properties: &str| {
        let row = format!(
            "<w:tr>{properties}{}{}</w:tr>",
            cell(r#"<w:textDirection w:val="btLr"/>"#, &paragraph(long)),
            cell("", &paragraph("one"))
        );
        let svg = &arial_pages(&(two_columns("", &row) + &paragraph("after")), &[])[0];
        position(svg, "after").1 - position(svg, "one").1
    };
    let given = height(r#"<w:trPr><w:trHeight w:val="1000"/></w:trPr>"#);
    assert!((50.0..54.0).contains(&given), "{given}");
    assert!(height("") > 100.0);
}

#[test]
fn the_bottom_margin_of_a_cell_comes_on_top_of_an_exact_row_height() {
    let height = |margins: &str| {
        let row = format!(
            r#"<w:tr><w:trPr><w:trHeight w:val="800" w:hRule="exact"/></w:trPr>{}{}</w:tr>"#,
            cell(&format!("<w:tcMar>{margins}</w:tcMar>"), &paragraph("one")),
            cell("", &paragraph("two"))
        );
        let svg = &arial_pages(&(two_columns("", &row) + &paragraph("after")), &[])[0];
        position(svg, "after").1
    };
    let plain = height("");
    assert!(close(height(r#"<w:top w:w="100" w:type="dxa"/>"#), plain));
    assert!(close(
        height(r#"<w:bottom w:w="100" w:type="dxa"/>"#),
        plain + 5.0
    ));
}

#[test]
fn a_shaded_row_does_not_hide_the_line_over_it() {
    let line =
        r#"<w:tcBorders><w:bottom w:val="single" w:sz="12" w:color="0000FF"/></w:tcBorders>"#;
    let shading = r#"<w:shd w:val="clear" w:fill="FFFF00"/>"#;
    let rows = "<w:tr>".to_owned()
        + &cell(line, "<w:p/>").repeat(2)
        + "</w:tr><w:tr>"
        + &cell(shading, "<w:p/>").repeat(2)
        + "</w:tr>";
    let svg = &arial_pages(&two_columns("", &rows), &[])[0];
    // The fill starts below the line, whose middle is 0.75 further up.
    let down = |sign: &str| {
        let end = svg.find(sign).unwrap();
        let path = attribute(&svg[svg[..end].rfind("<path ").unwrap()..], "d").unwrap();
        let place = path.split([' ', 'h', 'H']).nth(1).unwrap();
        place.parse::<f64>().unwrap()
    };
    let gap = down(r##"fill="#FFFF00""##) - down(r##"stroke="#0000FF""##);
    assert!(close(gap, 0.75), "{gap}");
}

#[test]
fn what_two_kinds_of_style_make_bold_is_not() {
    let styles = arial(
        "<w:pPrDefault/>",
        r#"<w:style w:type="paragraph" w:styleId="Head"><w:rPr><w:b/></w:rPr></w:style><w:style w:type="character" w:styleId="Strong"><w:rPr><w:b/></w:rPr></w:style><w:style w:type="table" w:styleId="Grid"><w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr></w:tblStylePr></w:style>"#,
    );
    let text = |style: &str, run: &str, text: &str| {
        format!(
            r#"<w:p><w:pPr>{style}</w:pPr><w:r><w:rPr>{run}</w:rPr><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let head = r#"<w:pStyle w:val="Head"/>"#;
    let strong = r#"<w:rStyle w:val="Strong"/>"#;
    let row = "<w:tr>".to_owned()
        + &cell("", &(text("", "", "one") + &text(head, "", "two")))
        + &cell("", &text(head, strong, "three"))
        + "</w:tr>";
    let look = r#"<w:tblStyle w:val="Grid"/><w:tblLook w:firstRow="1"/>"#;
    let body = text(head, "", "four")
        + &text("", strong, "five")
        + &text(head, strong, "six")
        + &text(head, &format!("{strong}<w:b/>"), "seven")
        + &two_columns(look, &row);
    let svg = &pages_with(&body, "", &[("word/styles.xml", styles.as_bytes())])[0];
    for (text, bold) in [
        ("one", true),
        ("two", false),
        ("three", true),
        ("four", true),
        ("five", true),
        ("six", false),
        ("seven", true),
    ] {
        let end = svg.find(&format!(">{text}</tspan>")).unwrap();
        let start = svg[..end].rfind("<text ").unwrap();
        let is = svg[start..end].contains(r#"font-weight="700""#);
        assert_eq!(is, bold, "{text}");
    }
}

#[test]
fn the_first_column_of_a_table_style_has_its_own_line_on_the_right() {
    let styles = arial(
        "<w:pPrDefault/>",
        r#"<w:style w:type="table" w:styleId="Grid"><w:tblStylePr w:type="firstCol"><w:tcPr><w:tcBorders><w:right w:val="single" w:sz="8" w:color="0000FF"/></w:tcBorders></w:tcPr></w:tblStylePr><w:tblStylePr w:type="band1Horz"><w:tcPr><w:tcBorders><w:right w:val="single" w:sz="8" w:color="FF0000"/><w:insideV w:val="nil"/></w:tcBorders></w:tcPr></w:tblStylePr></w:style>"#,
    );
    let row = "<w:tr>".to_owned() + &cell("", "<w:p/>").repeat(2) + "</w:tr>";
    let look =
        r#"<w:tblStyle w:val="Grid"/><w:tblLook w:firstRow="0" w:firstColumn="1" w:noHBand="0"/>"#;
    let body = two_columns(look, &row);
    let svg = &pages_with(&body, "", &[("word/styles.xml", styles.as_bytes())])[0];
    for color in ["#0000FF", "#FF0000"] {
        assert_eq!(
            svg.matches(&format!(r#"stroke="{color}""#)).count(),
            1,
            "{svg}"
        );
    }
}

#[test]
fn a_horizontal_line_stands_on_a_line_of_its_own() {
    let rule = |attributes: &str| {
        format!(
            r##"<w:pict><v:rect style="width:0;height:3pt" o:hr="t" {attributes} fillcolor="#112233" stroked="f"/></w:pict>"##
        )
    };
    let body = format!(
        "<w:p><w:r><w:t>one</w:t></w:r><w:r>{}</w:r><w:r><w:t>two</w:t></w:r></w:p><w:p><w:r>{}</w:r></w:p>{}",
        rule(r#"o:hralign="center" o:hrstd="t""#),
        rule(r#"o:hrpct="500" o:hralign="right" o:hrnoshade="t""#),
        paragraph("three"),
    );
    let svg = &arial_pages(&body, &[])[0];
    let y = |text: &str| position(svg, text).1;
    assert!(close(y("two") - y("one"), 2.0 * ARIAL_LINE), "{svg}");
    assert!(close(y("three") - y("two"), 2.0 * ARIAL_LINE), "{svg}");
    let rules = svg
        .split("<path ")
        .filter(|element| element.contains("horizontal-rule"))
        .collect::<Vec<_>>();
    // The first has lighter edges below and at the right.
    assert_eq!(rules.len(), 4, "{rules:?}");
    assert!(rules[0].contains(r##"fill="#112233""##), "{rules:?}");
    // From margin to margin, and half as wide at the right.
    let across = |element: &str| {
        let d = attribute(element, "d").unwrap();
        let numbers = d
            .split(|c: char| !(c.is_ascii_digit() || c == '.'))
            .filter_map(|number| number.parse::<f64>().ok())
            .collect::<Vec<_>>();
        (numbers[0], numbers[2])
    };
    assert_eq!(across(rules[0]), (50.0, 300.0));
    assert_eq!(across(rules[3]), (200.0, 150.0));
}

#[test]
fn a_list_can_take_its_levels_from_a_list_style() {
    let numbering: &[u8] = br#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:styleLink w:val="Clauses"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="Clause %1"/></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId="2"><w:numStyleLink w:val="Clauses"/></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num></w:numbering>"#;
    let styles = arial(
        "<w:pPrDefault/>",
        r#"<w:style w:type="numbering" w:styleId="Clauses"><w:name w:val="Clauses"/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style>"#,
    );
    let item = |number: u32| {
        formatted(
            &format!(r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="{number}"/></w:numPr>"#),
            "item",
        )
    };
    let pages = pages_with(
        &(item(1) + &item(1) + &item(2)),
        "",
        &[
            ("word/styles.xml", styles.as_bytes()),
            ("word/numbering.xml", numbering),
        ],
    );
    // It counts by itself.
    let count = |text: &str| pages[0].matches(text).count();
    assert_eq!((count("Clause 1"), count("Clause 2")), (2, 1));
    assert_eq!(count("Clause 3"), 0);
}

#[test]
fn the_indents_of_a_list_beat_those_of_the_style_under_its_heading() {
    let numbering: &[u8] = br#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1"/><w:pPr><w:ind w:left="1000" w:hanging="600"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
    let styles = arial(
        "<w:pPrDefault/>",
        r#"<w:style w:type="paragraph" w:styleId="Base"><w:name w:val="Base"/><w:pPr><w:ind w:left="2000" w:firstLine="0"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Head"><w:name w:val="Head"/><w:basedOn w:val="Base"/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Own"><w:name w:val="Own"/><w:basedOn w:val="Head"/><w:pPr><w:ind w:left="3000"/></w:pPr></w:style>"#,
    );
    let body = formatted(r#"<w:pStyle w:val="Head"/>"#, "list")
        + &formatted(r#"<w:pStyle w:val="Own"/>"#, "own");
    let pages = pages_with(
        &body,
        "",
        &[
            ("word/styles.xml", styles.as_bytes()),
            ("word/numbering.xml", numbering),
        ],
    );
    assert!(close(position(&pages[0], "list").0, 100.0), "{}", pages[0]);
    assert!(close(position(&pages[0], "own").0, 200.0), "{}", pages[0]);
}

#[test]
fn a_justified_russian_line_is_spread_between_its_words() {
    let body = format!(
        r#"<w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t>{}</w:t></w:r></w:p>"#,
        "Много слов на русском языке заполняют строку "
            .repeat(5)
            .trim()
    );
    let svg = &arial_pages(&body, &[])[0];
    let lines = svg.matches("<text ").count();
    // Every line but the last, and nothing between the letters.
    assert_eq!(svg.matches(" word-spacing=").count(), lines - 1, "{svg}");
    assert!(!svg.contains(" letter-spacing="), "{svg}");
}

#[test]
fn the_empty_paragraph_after_a_table_in_a_cell_takes_no_room() {
    let row = |left: &str| format!("<w:tr>{}{}</w:tr>", cell("", left), cell("", "<w:p/>"));
    let inner = two_columns("", &row(&paragraph("inner")));
    let height = |end: &str| {
        let body = two_columns("", &row(&(inner.clone() + end))) + &paragraph("after");
        let svg = &arial_pages(&body, &[])[0];
        position(svg, "after").1 - position(svg, "inner").1
    };
    let (empty, full) = (height("<w:p/>"), height(&paragraph("text")));
    assert!(close(full - empty, ARIAL_LINE), "{full} {empty}");
}

/// The left edges and widths of the cells of a page, in the order drawn.
fn cells(svg: &str) -> Vec<(f64, f64)> {
    svg.split("<path ")
        .filter(|element| element.contains(r#"data-content-kind="table-cell""#))
        .map(|element| {
            let d = attribute(&format!(" {element}"), "d").unwrap();
            let numbers = d
                .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
                .filter_map(|number| number.parse::<f64>().ok())
                .collect::<Vec<_>>();
            (numbers[0], numbers[2])
        })
        .collect()
}

/// A table without lines, and a row whose cells ask for the given widths.
fn sized(properties: &str, grid: &[u32], cells: &[(&str, &str)]) -> String {
    let grid = grid
        .iter()
        .map(|width| format!(r#"<w:gridCol w:w="{width}"/>"#))
        .collect::<String>();
    let cells = cells
        .iter()
        .map(|(width, text)| format!("<w:tc><w:tcPr>{width}</w:tcPr>{}</w:tc>", paragraph(text)))
        .collect::<String>();
    format!(
        r#"<w:tbl><w:tblPr>{properties}<w:tblCellMar><w:left w:w="100" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid>{grid}</w:tblGrid><w:tr>{cells}</w:tr></w:tbl><w:p/>"#
    )
}

/// How far apart the texts of the cells of a row start.
fn steps(svg: &str, texts: &[&str]) -> Vec<f64> {
    let starts = texts
        .iter()
        .map(|text| position(svg, text).0)
        .collect::<Vec<_>>();
    starts.windows(2).map(|pair| pair[1] - pair[0]).collect()
}

const MODERN: &[u8] = br#"<w:settings xmlns:w="w"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#;

#[test]
fn columns_are_as_wide_as_their_cells_ask_and_not_as_the_file_last_had_them() {
    let width = |width: &str| format!(r#"<w:tcW w:w="{width}" w:type="dxa"/>"#);
    let page = |table: &str| arial_pages(table, &[("word/settings.xml", MODERN)])[0].clone();
    // No width of its own: the widths of the cells.
    let (small, large) = (width("1000"), width("2000"));
    let row = [(&*small, "aa"), (&*large, "bb"), (&*small, "cc")];
    let svg = page(&sized("", &[3000, 1500, 1500], &row));
    let found = steps(&svg, &["aa", "bb", "cc"]);
    assert!(close(found[0], 50.0) && close(found[1], 100.0), "{found:?}");
    // A wider table spreads them all by as much of themselves.
    let whole = r#"<w:tblW w:w="5000" w:type="pct"/>"#;
    let svg = page(&sized(whole, &[3000, 1500, 1500], &row));
    let found = steps(&svg, &["aa", "bb", "cc"]);
    assert!(close(found[0], 75.0) && close(found[1], 150.0), "{found:?}");
    // A column is at least as wide as its longest word.
    let row = [(&*small, "Unbreakable"), (&*large, "bb")];
    let svg = page(&sized("", &[1000, 2000], &row));
    let word = steps(&svg, &["Unbreakable", "bb"])[0];
    assert!((60.0..70.0).contains(&word), "{word}");
    // In a fixed table it is not.
    let fixed = r#"<w:tblLayout w:type="fixed"/>"#;
    let svg = page(&sized(fixed, &[1000, 2000], &row));
    let (start, _) = position(&svg, "bb");
    assert!(close(start, 50.0 + 50.0 + 5.0), "{start}");
}

#[test]
fn columns_that_ask_for_nothing_share_the_room_by_their_text() {
    let whole = r#"<w:tblW w:w="5000" w:type="pct"/>"#;
    let page = |cells: &[(&str, &str)]| {
        let table = sized(whole, &[2000, 2000, 2000], cells);
        arial_pages(&table, &[("word/settings.xml", MODERN)])[0].clone()
    };
    let svg = page(&[("", "mm"), ("", "mmmmmmmm"), ("", "mmmm")]);
    let found = steps(&svg, &["mm", "mmmmmmmm", "mmmm"]);
    // Each letter is 8.33 points wide, and each cell has margins of ten.
    let sum = 14.0 * 8.33 + 30.0;
    let expected = [(2.0 * 8.33 + 10.0) / sum, (8.0 * 8.33 + 10.0) / sum].map(|part| part * 300.0);
    for (found, expected) in found.iter().zip(expected) {
        assert!((found - expected).abs() < 0.5, "{found} {expected}");
    }
    // One that asks for a share gets it.
    let half = r#"<w:tcW w:w="2500" w:type="pct"/>"#;
    let svg = page(&[(half, "mm"), ("", "mmmmmmmm"), ("", "mmmm")]);
    assert!(close(steps(&svg, &["mm", "mmmmmmmm"])[0], 150.0));
}

#[test]
fn cells_stand_apart_where_the_table_asks_for_it() {
    let row = format!(
        "<w:tr>{}{}</w:tr>",
        cell("", &paragraph("one")),
        cell("", &paragraph("two"))
    );
    let table = two_columns(
        r#"<w:tblCellSpacing w:w="40" w:type="dxa"/>"#,
        &(row.clone() + &row.replace("one", "three").replace("two", "four")),
    );
    let svg = &arial_pages(
        &(table + &paragraph("after")),
        &[("word/settings.xml", MODERN)],
    )[0];
    let cells = cells(svg);
    // Four points from the edge of the table and between the cells, which
    // share what is left of the 250 points, past half the line at the edge.
    assert!(close(cells[0].0, 54.5), "{cells:?}");
    assert!(
        close(cells[1].0 - cells[0].0 - cells[0].1, 4.0),
        "{cells:?}"
    );
    assert!(close(cells[1].0 + cells[1].1, 296.5), "{cells:?}");
    // A row is the line, the lines over and under its cells, and the gap.
    let gap = position(svg, "three").1 - position(svg, "one").1;
    assert!(close(gap, ARIAL_LINE + 2.0 + 4.0), "{gap}");
    // Each cell has its own four lines, and the table its outline.
    let lines = svg.matches(r#"data-content-kind="table-border""#).count();
    assert_eq!(lines, 4 * 4 + 6, "{svg}");
}

#[test]
fn cells_with_no_room_between_them_have_lines_of_their_own() {
    let rows = ["one", "two"].map(|text| {
        let cells = [text, "beside"].map(|text| cell("", &paragraph(text)));
        format!("<w:tr>{}</w:tr>", cells.concat())
    });
    let step = |properties: &str| {
        let svg = arial_pages(&two_columns(properties, &rows.concat()), &[]).remove(0);
        position(&svg, "two").1 - position(&svg, "one").1
    };
    let (shared, own) = (
        step(""),
        step(r#"<w:tblCellSpacing w:w="0" w:type="dxa"/>"#),
    );
    assert!(close(own - shared, 1.0), "{shared} {own}");
}

#[test]
fn a_table_reaches_out_by_the_margins_of_its_first_row_up_to_word_2010() {
    let own = r#"<w:tcMar><w:left w:w="200" w:type="dxa"/></w:tcMar>"#;
    let row = format!(
        "<w:tr>{}{}</w:tr>",
        cell(own, &paragraph("one")),
        cell("", &paragraph("two"))
    );
    let place = |mode: u32| {
        let settings = settings(mode, "");
        let extra: [(&str, &[u8]); 1] = [("word/settings.xml", settings.as_bytes())];
        let indent = r#"<w:tblInd w:w="0" w:type="dxa"/>"#;
        let svg = arial_pages(&two_columns(indent, &row), &extra).remove(0);
        position(&svg, "one").0
    };
    // The text stands at the margin of the page.
    assert!(close(place(14), 50.0), "{}", place(14));
    assert!(place(15) > 59.0, "{}", place(15));
}

#[test]
fn a_table_in_a_cell_does_not_reach_out_of_it() {
    let margins = r#"<w:tblCellMar><w:left w:w="100" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tblCellMar>"#;
    let table = |text: &str| {
        format!(
            r#"<w:tbl><w:tblPr><w:tblInd w:w="0" w:type="dxa"/>{margins}</w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{text}</w:tc></w:tr></w:tbl><w:p/>"#
        )
    };
    let body = table(&(paragraph("outer") + &table(&paragraph("inner"))));
    let svg = &arial_pages(&body, &[])[0];
    // Up to Word 2010 the text of a table stands at the margin.
    assert!(close(position(svg, "outer").0, 50.0), "{svg}");
    assert!(close(position(svg, "inner").0, 55.0));
}

/// Settings that ask for the layout of a version of Word.
fn settings(mode: u32, more: &str) -> String {
    format!(
        r#"<w:settings xmlns:w="w">{more}<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{mode}"/></w:compat></w:settings>"#
    )
}

/// The places of the characters of the `<tspan>` that holds `text`.
fn places(svg: &str, text: &str) -> Vec<f64> {
    let at = svg
        .find(&format!(">{text}<"))
        .unwrap_or_else(|| panic!("no {text}: {svg}"));
    let element = &svg[svg[..at].rfind('<').unwrap()..at];
    let places = attribute(element, "x").unwrap_or_else(|| panic!("no places: {element}"));
    places
        .split(' ')
        .map(|place| place.parse().unwrap())
        .collect()
}

/// The top left corners and sizes of the boxes of a kind that a page draws.
fn drawn(svg: &str, id: &str) -> Vec<String> {
    svg.split("<path ")
        .skip(1)
        .filter(|path| path.starts_with(&format!("id=\"{id}")))
        .map(|path| attribute(&format!(" {path}"), "d").unwrap())
        .collect()
}

#[test]
fn a_document_that_says_nothing_is_set_as_a_blank_one() {
    let pages = pages_with(
        &(paragraph("one") + &paragraph("two")),
        "",
        &[("word/styles.xml", br#"<w:styles xmlns:w="w"/>"#)],
    );
    let svg = &pages[0];
    let gap = position(svg, "two").1 - position(svg, "one").1;
    // 12 points of Aptos at 278 / 240 of its line, and 8 points after it.
    assert!(
        close(gap, 12.0 * 2500.0 / 2048.0 * 278.0 / 240.0 + 8.0),
        "{gap}"
    );
}

#[test]
fn lines_closer_than_single_move_up_by_their_ascent_too() {
    let near = r#"<w:spacing w:line="192" w:lineRule="auto"/>"#;
    let pages = arial_pages(&(formatted(near, "one") + &formatted(near, "two")), &[]);
    let (one, two) = (position(&pages[0], "one"), position(&pages[0], "two"));
    assert!(close(two.1 - one.1, 0.8 * ARIAL_LINE), "{one:?} {two:?}");
    // The line gap of Arial stands above its ascent.
    assert!(close(one.1, 50.0 + 0.8 * 9.38), "{one:?}");
}

#[test]
fn spaces_at_the_end_do_not_move_a_centred_line() {
    let line = |properties: &str, text: &str| {
        format!(
            r#"<w:p><w:pPr>{properties}</w:pPr><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#
        )
    };
    let centred = r#"<w:jc w:val="center"/>"#;
    let right = r#"<w:jc w:val="right"/>"#;
    let body = line(centred, "one") + &line(centred, "two  ") + &line(right, "end  ");
    let pages = arial_pages(&body, &[]);
    // A space of Arial at 10 points is 2.78 points wide.
    assert!(close(position(&pages[0], "one").0, 200.0));
    assert!(close(position(&pages[0], "two  ").0, 202.78));
    assert!(close(position(&pages[0], "end  ").0, 355.56));
}

#[test]
fn a_line_may_end_after_a_dash_in_a_word() {
    let narrow = r#"<w:ind w:right="4800"/>"#;
    for (text, first) in [
        ("aaaaaaa–bbbbbbb", "aaaaaaa–"),
        ("aaaaaaa—bbbbbbb", "aaaaaaa—"),
        ("aaaaaaa-bbbbbbb", "aaaaaaa-"),
    ] {
        let pages = arial_pages(&formatted(narrow, text), &[]);
        position(&pages[0], first);
        position(&pages[0], "bbbbbbb");
    }
}

/// A line of six letters `n` in five words that comes `over` a line of
/// 100 points, justified.
fn tight(mode: u32, more: &str, justify: &str, right: u32) -> Vec<String> {
    let settings = settings(mode, more);
    let body = formatted(
        &format!(r#"{justify}<w:ind w:right="{right}"/>"#),
        "nnnnnn nnnnnn nnnnnn zzzzzz tail",
    );
    arial_pages(&body, &[("word/settings.xml", settings.as_bytes())])
}

#[test]
fn a_justified_line_sets_its_spaces_closer_to_take_a_word() {
    // Three words of 33.37 points, one of 30 and three spaces of 2.78 are
    // 138.4 points wide. The line has 137.
    let both = r#"<w:jc w:val="both"/>"#;
    let right = 6000 - 137 * 20;
    let taken = tight(15, "", both, right);
    assert!(
        taken[0].contains(r#"word-spacing="-0.48"#) && taken[0].contains(">tail<"),
        "{taken:?}"
    );
    // Word 2010 and earlier did so only where punctuation is set closer,
    // and then in any line.
    let compress = r#"<w:characterSpacingControl w:val="compressPunctuation"/>"#;
    let not = r#"<w:characterSpacingControl w:val="doNotCompress"/>"#;
    let ends = |pages: &[String]| pages[0].contains(">zzzzzz tail<");
    assert!(ends(&tight(14, not, both, right)));
    assert!(!ends(&tight(14, compress, both, right)));
    assert!(!ends(&tight(14, compress, "", right)));
    assert!(ends(&tight(15, compress, "", right)));
    // The spaces would lose more than a quarter of their width.
    assert!(ends(&tight(15, "", both, right + 40)));
}

#[test]
fn a_box_around_text_takes_room_in_its_line() {
    let run = |properties: &str, text: &str| {
        format!("<w:r><w:rPr>{properties}</w:rPr><w:t>{text}</w:t></w:r>")
    };
    let line = |border: &str| {
        let body = format!(
            "<w:p>{}{}</w:p>",
            run(border, "nn"),
            run(r#"<w:color w:val="FF0000"/>"#, "oo") + "<w:r><w:tab/><w:t>end</w:t></w:r>"
        );
        arial_pages(&body, &[]).remove(0)
    };
    let boxed = line(r#"<w:bdr w:val="single" w:sz="8" w:space="2" w:color="000000"/>"#);
    let places = places(&boxed, "oo");
    // The line and its distance to the text, before and after it.
    assert!(
        close(places[0], 50.0 + 2.0 * 5.56 + 2.0 * 3.0),
        "{places:?}"
    );
}

#[test]
fn a_missing_font_has_the_widths_of_the_one_word_shows() {
    let run = |font: &str| {
        format!(
            r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"/><w:spacing w:val="20"/></w:rPr><w:t>nmn</w:t></w:r></w:p>"#
        )
    };
    let width = |font: &str| {
        let pages = arial_pages(&run(font), &[]);
        let places = places(&pages[0], "nmn");
        places[2] - places[0]
    };
    assert!(close(width("No Such Font"), width("Calibri")));
    assert!(close(width("HelveticaNeueLT Std"), width("Arial")));
}

#[test]
fn signs_of_both_scripts_are_as_wide_as_in_the_latin_font() {
    let run = |hint: &str| {
        format!(
            r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="ＭＳ 明朝"{hint}/><w:sz w:val="20"/><w:spacing w:val="20"/></w:rPr><w:t>№5</w:t></w:r></w:p>"#
        )
    };
    let width = |hint: &str| {
        let pages = arial_pages(&run(hint), &[]);
        let places = places(&pages[0], "№5");
        places[1] - places[0]
    };
    assert!(close(width(""), 1.0 + 9.54), "{}", width(""));
    assert!(close(width(r#" w:hint="eastAsia""#), 11.0));
}

#[test]
fn a_form_shows_its_check_boxes() {
    let form = |properties: &str| {
        format!(
            r#"<w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:checkBox>{properties}</w:checkBox></w:ffData></w:fldChar></w:r><w:r><w:instrText> FORMCHECKBOX </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#
        )
    };
    let body = format!(
        "<w:p>{}<w:r><w:t>yes</w:t></w:r>{}<w:r><w:t>no</w:t></w:r></w:p>{}",
        form(r#"<w:sizeAuto/><w:default w:val="0"/><w:checked/>"#),
        form(r#"<w:size w:val="40"/><w:default w:val="0"/>"#),
        paragraph("next")
    );
    let pages = arial_pages(&body, &[]);
    let svg = &pages[0];
    let boxes = drawn(svg, "docx-check-box");
    assert_eq!(boxes.len(), 2, "{svg}");
    // The first one is ticked with a cross, the second empty.
    assert!(boxes[0].contains("Zm0 0"), "{boxes:?}");
    assert!(boxes[1].ends_with('Z'), "{boxes:?}");
    // A box is as wide as its line is tall, and as tall as text of its size.
    assert!(close(position(svg, "yes").0, 50.0 + ARIAL_LINE));
    let gap = position(svg, "next").1 - position(svg, "no").1;
    assert!(
        gap > ARIAL_LINE && close(position(svg, "no").1, 50.0 + 18.76),
        "{svg}"
    );
}

#[test]
fn a_page_break_in_a_cell_does_nothing() {
    let broken = r#"<w:p><w:r><w:t>one</w:t></w:r><w:r><w:br w:type="page"/></w:r><w:r><w:t>two</w:t></w:r></w:p>"#;
    let rows = format!(
        "<w:tr>{}{}</w:tr>",
        cell("", broken),
        cell("", &paragraph("side"))
    );
    let pages = arial_pages(&(two_columns("", &rows) + &paragraph("after")), &[]);
    assert_eq!(pages.len(), 1);
    assert!(close(
        position(&pages[0], "onetwo").1,
        position(&pages[0], "side").1
    ));
}

fn filled(count: usize) -> String {
    (0..count)
        .map(|line| paragraph(&format!("fill {line}")))
        .collect()
}

/// Where the lines across a table stand.
fn rules(svg: &str) -> Vec<f64> {
    let mut rules = drawn(svg, "docx-table-border")
        .iter()
        .filter_map(|d| {
            let (start, rest) = d.strip_prefix('M')?.split_once('h')?;
            rest.parse::<f64>().ok()?;
            start.split(' ').nth(1)?.parse::<f64>().ok()
        })
        .collect::<Vec<_>>();
    rules.sort_by(f64::total_cmp);
    rules.dedup();
    rules
}

#[test]
fn the_part_of_a_split_row_ends_with_its_text() {
    let settings = settings(15, "");
    let lines = (0..6)
        .map(|line| paragraph(&format!("line {line}")))
        .collect::<String>();
    let rows = format!(
        r#"<w:tr><w:trPr><w:trHeight w:val="600"/></w:trPr>{}{}</w:tr>"#,
        cell("", &lines),
        cell(r#"<w:vAlign w:val="bottom"/>"#, &paragraph("low"))
    );
    let body = filled(12) + &two_columns("", &rows) + &paragraph("after");
    let pages = arial_pages(&body, &[("word/settings.xml", settings.as_bytes())]);
    assert_eq!(pages.len(), 2);
    let last = |svg: &str| *rules(svg).last().unwrap();
    // Five lines fit; the line under them stands right there, and text at
    // the bottom of its cell stands by the last of them.
    let fifth = position(&pages[0], "line 4").1;
    assert!(last(&pages[0]) - fifth < 5.0, "{} {fifth}", last(&pages[0]));
    assert!(close(position(&pages[0], "low").1, fifth));
    // The rest is as tall as the row asks to be once more.
    let rest = rules(&pages[1]);
    assert!(rest.last().unwrap() - rest[0] >= 30.0, "{rest:?}");
}

#[test]
fn a_row_whose_height_does_not_fit_moves_with_its_heading() {
    let rows = |height: u32| {
        format!(
            r#"<w:tr><w:trPr><w:trHeight w:val="{height}"/></w:trPr>{}{}</w:tr>"#,
            cell("", &paragraph("left")),
            cell("", &paragraph("right"))
        )
    };
    let body = |height: u32| {
        filled(14) + &formatted("<w:keepNext/>", "heading") + &two_columns("", &rows(height))
    };
    // 200 points hold 17 lines; the heading is the 15th.
    let pages = arial_pages(&body(400), &[]);
    assert!(pages[0].contains(">heading<") && pages[0].contains(">left<"));
    let pages = arial_pages(&body(800), &[]);
    assert!(!pages[0].contains(">heading<"));
    assert!(pages[1].contains(">heading<") && pages[1].contains(">left<"));
}

#[test]
fn a_heading_row_goes_with_a_row_of_empty_cells() {
    let heading = format!(
        "<w:tr>{}{}</w:tr>",
        cell("", &formatted("<w:keepNext/>", "heading")),
        cell("", &formatted("<w:keepNext/>", "beside"))
    );
    let empty = format!("<w:tr>{0}{0}</w:tr>", cell("", "<w:p/>"));
    let body = |lines: usize| filled(lines) + &two_columns("", &(heading.clone() + &empty));
    // 200 points hold 17 lines.
    assert!(arial_pages(&body(14), &[])[0].contains(">heading<"));
    let pages = arial_pages(&body(16), &[]);
    assert!(!pages[0].contains(">heading<") && pages[1].contains(">heading<"));
}

#[test]
fn no_text_stands_beside_a_frame_that_forbids_it() {
    let framed =
        |frame: &str, text: &str| formatted(&format!(r#"<w:framePr w:w="2000" {frame}/>"#), text);
    let beside = framed(
        r#"w:h="800" w:vAnchor="text" w:hAnchor="text" w:wrap="around""#,
        "frame",
    );
    let pages = arial_pages(&(beside + &paragraph("text")), &[]);
    let (frame, text) = (position(&pages[0], "frame"), position(&pages[0], "text"));
    assert!(close(frame.1, text.1) && close(text.0, 150.0), "{text:?}");
    // `h` without a rule is a least height.
    let alone = framed(
        r#"w:h="800" w:vAnchor="text" w:hAnchor="text" w:wrap="notBeside""#,
        "frame",
    );
    let pages = arial_pages(&(alone.clone() + &paragraph("text")), &[]);
    let (frame, text) = (position(&pages[0], "frame"), position(&pages[0], "text"));
    assert!(
        close(text.1 - frame.1, 40.0) && close(text.0, 50.0),
        "{frame:?} {text:?}"
    );
    // One that does not fit goes to the next page, a heading with it.
    let body = filled(14) + &formatted("<w:keepNext/>", "heading") + &alone + &paragraph("text");
    let pages = arial_pages(&body, &[]);
    assert!(!pages[0].contains(">heading<") && !pages[0].contains(">frame<"));
    let (heading, frame) = (position(&pages[1], "heading"), position(&pages[1], "frame"));
    assert!(
        close(frame.1 - heading.1, ARIAL_LINE),
        "{heading:?} {frame:?}"
    );
}

#[test]
fn a_page_break_before_a_section_on_the_same_page_does_nothing() {
    let section = |more: &str| {
        format!(
            r#"<w:p><w:pPr><w:sectPr>{more}{PAGE}</w:sectPr></w:pPr><w:r><w:t>one</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>"#
        )
    };
    let body = section("") + &paragraph("two");
    let count = |section: &str| {
        let styles = arial("<w:pPrDefault/>", "");
        pages_with(&body, section, &[("word/styles.xml", styles.as_bytes())]).len()
    };
    assert_eq!(count(r#"<w:type w:val="continuous"/>"#), 1);
    assert_eq!(count(""), 2);
}

#[test]
fn fields_count_the_pages_of_the_document_and_the_section() {
    let field = |code: &str| {
        format!(
            r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> {code} </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>9</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#
        )
    };
    let break_page = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;
    let body = format!(
        "<w:p>{}</w:p>{break_page}<w:p><w:pPr><w:sectPr>{PAGE}</w:sectPr></w:pPr><w:r><w:t>end</w:t></w:r></w:p><w:p>{}</w:p>{break_page}{}",
        field(r"NUMPAGES \* roman"),
        field("SECTIONPAGES"),
        paragraph("x")
    );
    let pages = arial_pages(&body, &[]);
    assert_eq!(pages.len(), 4);
    assert!(pages[0].contains(">iv<"), "{}", pages[0]);
    assert!(pages[2].contains(">2<"), "{}", pages[2]);
}

#[test]
fn a_list_number_stands_by_its_justification() {
    let numbering = |side: &str| {
        format!(
            r#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1"/><w:lvlJc w:val="{side}"/><w:pPr><w:ind w:left="1000" w:hanging="400"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
        )
    };
    let item = formatted(r#"<w:numPr><w:numId w:val="1"/></w:numPr>"#, "item");
    // The number, 5.56 points wide, starts, is centred or ends at 80 points.
    for (side, x) in [("left", 80.0), ("center", 77.22), ("right", 74.44)] {
        let numbering = numbering(side);
        let pages = arial_pages(&item, &[("word/numbering.xml", numbering.as_bytes())]);
        assert!(close(position(&pages[0], "1").0, x), "{side}: {}", pages[0]);
        assert!(close(position(&pages[0], "item").0, 100.0), "{side}");
    }
}

/// The text of paragraphs at the levels of one list, whose first two levels
/// have `first` and `second` for more properties.
fn leveled(first: &str, second: &str, levels: &[u8]) -> String {
    let level = |index: usize, more: &str| {
        format!(
            r#"<w:lvl w:ilvl="{index}"><w:start w:val="1"/><w:numFmt w:val="decimal"/>{more}</w:lvl>"#
        )
    };
    let plain = r#"<w:lvlText w:val="p%2-"/><w:suff w:val="nothing"/>"#;
    let numbering = format!(
        r#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1">{}{}{}</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#,
        level(0, first),
        level(1, plain),
        level(2, second)
    );
    let body = levels
        .iter()
        .map(|level| {
            let properties =
                format!(r#"<w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="1"/></w:numPr>"#);
            formatted(&properties, "x")
        })
        .collect::<String>();
    let pages = arial_pages(&body, &[("word/numbering.xml", numbering.as_bytes())]);
    let mut text = String::new();
    for run in pages[0].split("<tspan").skip(1) {
        text += run.split('>').nth(1).unwrap().split('<').next().unwrap();
    }
    text
}

#[test]
fn a_level_of_a_list_starts_anew_only_where_it_asks_to() {
    let first = r#"<w:lvlText w:val="s%1-"/><w:suff w:val="nothing"/>"#;
    let inner = r#"<w:lvlText w:val="%3."/><w:suff w:val="nothing"/>"#;
    let order = [0, 1, 2, 2, 1, 2, 0, 2];
    assert_eq!(
        leveled(first, inner, &order),
        "s1-xp1-x1.x2.xp2-x1.xs2-x1.x"
    );
    let restart = |level: u8| format!(r#"<w:lvlRestart w:val="{level}"/>{inner}"#);
    assert_eq!(
        leveled(first, &restart(1), &order),
        "s1-xp1-x1.x2.xp2-x3.xs2-x1.x"
    );
    assert_eq!(
        leveled(first, &restart(0), &order),
        "s1-xp1-x1.x2.xp2-x3.xs2-x4.x"
    );
}

#[test]
fn a_list_number_can_be_hidden_or_in_capitals() {
    let first = |look: &str| {
        format!(r#"<w:lvlText w:val="Part %1:"/><w:suff w:val="nothing"/><w:rPr>{look}</w:rPr>"#)
    };
    let inner = r#"<w:lvlText w:val="%1.%3:"/><w:suff w:val="nothing"/>"#;
    let order = [0, 2, 0, 2];
    assert_eq!(
        leveled(&first("<w:caps/>"), inner, &order),
        "PART 1:x1.1:xPART 2:x2.1:x"
    );
    assert_eq!(
        leveled(&first("<w:vanish/>"), inner, &order),
        "x1.1:xx2.1:x"
    );
}

#[test]
fn a_section_on_the_same_page_counts_its_pages_from_there() {
    let section = r#"<w:p><w:pPr><w:sectPr><w:headerReference w:type="default" r:id="header"/><w:pgSz w:w="8000" w:h="6000"/><w:pgMar w:top="1000" w:bottom="1000" w:left="1000" w:right="1000" w:header="200"/></w:sectPr></w:pPr></w:p>"#;
    let broken = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;
    let body = paragraph("one")
        + broken
        + &paragraph("two")
        + section
        + &paragraph("three")
        + broken
        + &paragraph("four");
    let header = format!(
        r#"<w:hdr xmlns:w="w"><w:p>{}</w:p></w:hdr>"#,
        field("PAGE", "0")
    );
    let styles = arial("<w:pPrDefault/>", "");
    let pages = pages_with(
        &body,
        r#"<w:headerReference w:type="default" r:id="header"/><w:type w:val="continuous"/><w:pgNumType w:start="5"/>"#,
        &[
            ("word/styles.xml", styles.as_bytes()),
            ("word/header.xml", header.as_bytes()),
        ],
    );
    assert!(pages[1].contains(">two<") && pages[1].contains(">three<"));
    // The page where it starts is number 5, but still shows the other one.
    for (page, number) in pages.iter().zip(["1", "2", "6"]) {
        assert!(position(page, number).1 < 50.0, "{number}: {page}");
    }
}

#[test]
fn a_header_finds_a_style_by_all_of_its_names() {
    let field = field(r#"STYLEREF "Chapter,Ch""#, "Stale");
    let styles = r#"<w:style w:type="paragraph" w:styleId="C1"><w:name w:val="Chapter"/><w:aliases w:val="Ch"/></w:style>"#;
    let body = formatted(r#"<w:pStyle w:val="C1"/>"#, "Birds");
    let page = headed_pages(&body, &format!("<w:p>{field}</w:p>"), styles).remove(0);
    assert!(
        position(&page, "Birds").1 < 50.0 && !page.contains("Stale"),
        "{page}"
    );
}

#[test]
fn a_list_starts_again_where_its_number_says_so() {
    let level = |index: usize| {
        format!(
            r#"<w:lvl w:ilvl="{index}"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="L{index}-%{}"/></w:lvl>"#,
            index + 1
        )
    };
    let numbering = format!(
        r#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1">{}{}</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="1"/></w:lvlOverride><w:lvlOverride w:ilvl="1"><w:startOverride w:val="1"/></w:lvlOverride></w:num></w:numbering>"#,
        level(0),
        level(1)
    );
    let item = |number: u32, level: u32| {
        formatted(
            &format!(r#"<w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{number}"/></w:numPr>"#),
            "item",
        )
    };
    let body = item(1, 0) + &item(1, 0) + &item(2, 1) + &item(2, 1) + &item(2, 0) + &item(2, 0);
    let svg = &arial_pages(&body, &[("word/numbering.xml", numbering.as_bytes())])[0];
    let numbers = svg
        .split(">L")
        .skip(1)
        .map(|rest| rest.split('<').next().unwrap())
        .collect::<Vec<_>>();
    // Each level begins anew once, where the second number first uses it.
    assert_eq!(numbers, ["0-1", "0-2", "1-1", "1-2", "0-1", "0-2"], "{svg}");
}

#[test]
fn spaces_before_the_next_tab_do_not_move_text_at_a_tab_in_the_middle() {
    let line = |middle: &str, right: u32| {
        format!(
            r#"<w:p><w:pPr><w:tabs><w:tab w:val="center" w:pos="2000"/><w:tab w:val="right" w:pos="{right}"/></w:tabs></w:pPr><w:r><w:tab/></w:r><w:r><w:t xml:space="preserve">{middle}</w:t></w:r><w:r><w:tab/><w:t>last</w:t></w:r></w:p>"#
        )
    };
    let place = |middle: &str, right: u32| {
        let svg = &arial_pages(&line(middle, right), &[])[0];
        (position(svg, middle).0, position(svg, "last"))
    };
    let (near, far) = (place("word", 4000), place("word  ", 4000));
    // The text is anchored in its middle with its spaces.
    assert!(
        close(far.0 - near.0, 2.0 * 2.77832 / 2.0),
        "{near:?} {far:?}"
    );
    assert_eq!(near.1, far.1);
    // Where the next text has no room, it stands behind those spaces.
    let (near, far) = (place("word", 2500), place("word  ", 2500));
    assert!(close(far.1.0 - near.1.0, 2.0 * 2.77832), "{near:?} {far:?}");
}

#[test]
fn the_grid_of_a_table_with_gaps_holds_those_gaps() {
    let cell = |text: &str| {
        format!(
            r#"<w:tc><w:tcPr><w:tcW w:w="0" w:type="auto"/></w:tcPr>{}</w:tc>"#,
            paragraph(text)
        )
    };
    // Word wrote the widths that it came to: 15 twips at each side of a cell,
    // twice that at the edges, and the margins of 10.
    let long = "a ".repeat(200);
    let body = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/><w:tblCellSpacing w:w="15" w:type="dxa"/><w:tblCellMar><w:left w:w="10" w:type="dxa"/><w:right w:w="10" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="400"/><w:gridCol w:w="5600"/></w:tblGrid><w:tr>{}{}</w:tr></w:tbl>"#,
        cell("first"),
        cell(&long)
    );
    let svg = &arial_pages(&body, &[])[0];
    let first = position(svg, "first").0;
    let second = svg
        .split("<text ")
        .find(|text| text.contains(">a a a"))
        .unwrap();
    let second = attribute(second, "x").unwrap().parse::<f64>().unwrap();
    assert!(close(second - first, 20.0 - 0.75), "{first} {second}");
}

#[test]
fn the_indent_of_a_first_line_does_not_widen_a_column() {
    let cell = |properties: &str, text: &str| {
        format!(
            r#"<w:tc><w:tcPr><w:tcW w:w="100" w:type="dxa"/></w:tcPr>{}</w:tc>"#,
            formatted(properties, text)
        )
    };
    let second = |indent: &str| {
        let body = format!(
            r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="100"/><w:gridCol w:w="100"/></w:tblGrid><w:tr>{}{}</w:tr></w:tbl>"#,
            cell(indent, "first"),
            cell("", "second")
        );
        position(&arial_pages(&body, &[])[0], "second").0
    };
    let plain = second("");
    assert!(close(
        second(r#"<w:ind w:left="200" w:firstLine="600"/>"#),
        plain + 10.0
    ));
}

#[test]
fn an_emoji_makes_its_line_taller() {
    let next = |text: &str| {
        let body = paragraph(text) + &paragraph("next");
        position_of(&arial_pages(&body, &[])[0], "next")
    };
    // Segoe UI Symbol takes 1.33 ems, and Arial 1.15.
    let taller = next("\u{1f582}") - next("x");
    assert!(close(taller, 1.8), "{taller}");
}

#[test]
fn a_sign_of_a_symbol_font_that_is_not_there_makes_its_line_taller() {
    let sign = |font: &str| {
        let sign = format!(
            r#"<w:p><w:r><w:sym w:font="{font}" w:char="F070"/></w:r><w:r><w:t>sign</w:t></w:r></w:p>"#
        );
        position_of(&arial_pages(&(sign + &paragraph("next")), &[])[0], "next")
    };
    // A line of Arial Unicode MS is 1.34 ems tall here, and one of Arial 1.15.
    let taller = sign("Monotype Sorts") - sign("Arial");
    assert!(close(taller, 1.9), "{taller}");
}

#[test]
fn tabs_lead_on_in_a_centred_line() {
    let body = r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>one</w:t></w:r><w:r><w:tab/><w:t>two</w:t></w:r></w:p>"#;
    let svg = &arial_pages(body, &[])[0];
    let (one, two) = (position(svg, "one").0, position(svg, "two").0);
    // From the left the tab would lead to 36 points; the line of that and
    // 15.56 points for `two` is centred as a whole.
    assert!(close(two - one, 36.0), "{one} {two}");
    assert!(close(one, 200.0 - (36.0 + 15.56) / 2.0), "{one}");
}

#[test]
fn small_capitals_are_smaller_than_capitals() {
    let body = r#"<w:p><w:r><w:rPr><w:smallCaps/></w:rPr><w:t>Word</w:t></w:r></w:p>"#;
    let svg = &arial_pages(body, &[])[0];
    assert!(
        svg.contains(">W<") && svg.contains(r#"font-size="8""#),
        "{svg}"
    );
    assert!(svg.contains(">ORD<"), "{svg}");
}

#[test]
fn raised_and_lowered_text_makes_its_line_taller() {
    let line = |shift: &str| {
        format!(
            r#"<w:p><w:r><w:t>a</w:t></w:r><w:r><w:rPr><w:position w:val="{shift}"/></w:rPr><w:t>b</w:t></w:r></w:p>"#
        )
    };
    for (shift, first, second) in [("10", 5.0, 0.0), ("-10", 0.0, 5.0)] {
        let svg = &arial_pages(&(line(shift) + &paragraph("c")), &[])[0];
        let (a, c) = (position(svg, "a").1, position(svg, "c").1);
        assert!(close(a, 50.0 + 9.38 + first), "{shift}: {a}");
        assert!(close(c - a, ARIAL_LINE + second), "{shift}: {c}");
    }
}

#[test]
fn a_font_goes_by_its_other_name() {
    let fonts: &[u8] = br#"<w:fonts xmlns:w="w"><w:font w:name="Schrift"><w:altName w:val="Verdana"/></w:font></w:fonts>"#;
    let run = |font: &str| {
        format!(
            r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"/><w:spacing w:val="20"/></w:rPr><w:t>nmn</w:t></w:r></w:p>"#
        )
    };
    let width = |font: &str| {
        let pages = arial_pages(&run(font), &[("word/fontTable.xml", fonts)]);
        let places = places(&pages[0], "nmn");
        places[2] - places[0]
    };
    assert!(close(width("Schrift"), width("Verdana")));
    assert!(!close(width("Schrift"), width("Arial")));
}

#[test]
fn an_underline_without_a_kind_is_none() {
    let run = |line: &str| format!(r#"<w:p><w:r><w:rPr>{line}</w:rPr><w:t>word</w:t></w:r></w:p>"#);
    let svg = arial_pages(&run(r#"<w:u w:color="000000"/>"#), &[]).remove(0);
    assert!(!svg.contains("underline"), "{svg}");
    let svg = arial_pages(&run(r#"<w:u w:val="single"/>"#), &[]).remove(0);
    assert!(svg.contains("underline"), "{svg}");
}

#[test]
fn the_line_under_a_text_ends_before_the_spaces_at_its_end() {
    let body = r#"<w:p><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t xml:space="preserve">one two   </w:t></w:r></w:p>"#;
    let svg = arial_pages(body, &[]).remove(0);
    let line = &svg[svg.find("underline").unwrap()..];
    assert!(line.contains(">one two</tspan>"), "{svg}");
    let settings = r#"<w:settings xmlns:w="w"><w:compat><w:ulTrailSpace/></w:compat></w:settings>"#;
    let extra: [(&str, &[u8]); 1] = [("word/settings.xml", settings.as_bytes())];
    let svg = arial_pages(body, &extra).remove(0);
    let line = &svg[svg.find("underline").unwrap()..];
    assert!(line.contains("one two  "), "{svg}");
}

#[test]
fn text_that_runs_up_a_cell_may_be_a_hair_too_long() {
    // Four characters of 11 points in a cell 43.6 or 43 points high.
    for (height, lines) in [(872, 1), (860, 2)] {
        let body = format!(
            r#"<w:tbl><w:tblPr><w:tblW w:w="2000" w:type="dxa"/><w:tblCellMar><w:left w:w="0" w:type="dxa"/><w:right w:w="0" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:trPr><w:trHeight w:val="{height}" w:hRule="exact"/></w:trPr><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/><w:textDirection w:val="tbRlV"/></w:tcPr><w:p><w:r><w:rPr><w:sz w:val="22"/></w:rPr><w:t>申込機関</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>"#
        );
        let svg = arial_pages(&body, &[]).remove(0);
        // Each column starts with a character half its height down.
        let columns = svg.matches(r#" x="5.5""#).count();
        assert_eq!(columns, lines, "{svg}");
    }
}

#[test]
fn dashes_with_small_gaps_stand_close() {
    let body = r#"<w:tbl><w:tblPr><w:tblW w:w="2000" w:type="dxa"/><w:tblBorders><w:bottom w:val="dashSmallGap" w:sz="8" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p/></w:tc></w:tr></w:tbl><w:p/>"#;
    let svg = arial_pages(body, &[]).remove(0);
    assert!(svg.contains(r#"stroke-dasharray="4 1""#), "{svg}");
}

#[test]
fn pairs_of_letters_are_kerned_from_the_size_on_that_the_text_names() {
    let width = |from: u32| {
        let body = format!(
            r#"<w:p><w:r><w:rPr><w:kern w:val="{from}"/><w:spacing w:val="20"/></w:rPr><w:t>AVAV</w:t></w:r></w:p>"#
        );
        let pages = arial_pages(&body, &[]);
        let places = places(&pages[0], "AVAV");
        places[3] - places[0]
    };
    // Arial sets `AV` and `VA` 152 / 2048 of the size closer.
    let closer = width(22) - width(20);
    assert!(close(closer, 3.0 * 10.0 * 152.0 / 2048.0), "{closer}");
}

#[test]
fn a_letter_with_an_accent_is_kerned_as_without_it_where_its_font_says_so() {
    let width = |font: &str, text: &str| {
        let body = format!(
            r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"/><w:spacing w:val="20"/><w:kern w:val="2"/></w:rPr><w:t>{text}</w:t></w:r></w:p>"#
        );
        let places = places(&arial_pages(&body, &[])[0], text);
        places[1] - places[0]
    };
    let closer = |font: &str, text: &str| width(font, "TT") - width(font, text);
    // The fonts of Google have classes of letters, and Arial has pairs.
    assert!(closer("Work Sans", "To") > 0.5);
    assert!(close(closer("Work Sans", "Tó"), closer("Work Sans", "To")));
    assert!(closer("Arial", "To") > 0.5);
    assert!(close(closer("Arial", "Tó"), 0.0));
}

#[test]
fn a_long_footnote_goes_on_at_the_foot_of_the_next_page() {
    let lines = (0..8)
        .map(|line| paragraph(&format!("note {line}")))
        .collect::<String>();
    let notes = format!(
        r#"<w:footnotes xmlns:w="w"><w:footnote w:id="1">{lines}</w:footnote></w:footnotes>"#
    );
    let reference =
        r#"<w:p><w:r><w:t>text</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>"#;
    let body = filled(11) + reference + &filled(9);
    let pages = arial_pages(&body, &[("word/footnotes.xml", notes.as_bytes())]);
    assert!(pages.len() >= 2);
    assert!(pages[0].contains(">text<") && pages[0].contains("note 0"));
    assert!(!pages[0].contains("note 7"), "{}", pages[0]);
    assert!(pages[1].contains("note 7"), "{}", pages[1]);
    // It stands under the text of that page, at its foot.
    assert!(position(&pages[1], "note 7").1 > 235.0);
}

#[test]
fn a_table_beside_text_that_does_not_fit_goes_on_over_the_page() {
    let rows = (0..12)
        .map(|row| {
            format!(
                "<w:tr>{}</w:tr>",
                cell("", &paragraph(&format!("row {row}")))
            )
        })
        .collect::<String>();
    let table = format!(
        r#"<w:tbl><w:tblPr><w:tblpPr w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="1"/><w:tblW w:w="5000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="5000"/></w:tblGrid>{rows}</w:tbl>"#
    );
    let pages = arial_pages(&(filled(10) + &table + &paragraph("after")), &[]);
    assert_eq!(pages.len(), 2);
    assert!(pages[0].contains(">row 0<") && !pages[0].contains(">row 11<"));
    assert!(pages[1].contains(">row 11<"));
}

#[test]
fn a_paragraph_without_a_list_leaves_the_indents_of_its_style() {
    let numbering: &[u8] = br#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="-"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
    let styles = arial(
        "<w:pPrDefault/>",
        r#"<w:style w:type="paragraph" w:styleId="Item"><w:name w:val="Item"/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr><w:ind w:left="800" w:hanging="400"/></w:pPr></w:style>"#,
    );
    let body = formatted(
        r#"<w:pStyle w:val="Item"/><w:numPr><w:numId w:val="0"/></w:numPr>"#,
        "plain",
    );
    let pages = pages_with(
        &body,
        "",
        &[
            ("word/styles.xml", styles.as_bytes()),
            ("word/numbering.xml", numbering),
        ],
    );
    assert!(close(position(&pages[0], "plain").0, 50.0), "{}", pages[0]);
}

#[test]
fn a_frame_takes_what_it_leaves_out_from_its_style() {
    let styles = arial(
        "<w:pPrDefault/>",
        r#"<w:style w:type="paragraph" w:styleId="Side"><w:name w:val="Side"/><w:pPr><w:framePr w:w="2000" w:hAnchor="page" w:vAnchor="page" w:x="3000" w:y="4000"/></w:pPr></w:style>"#,
    );
    let body = formatted(
        r#"<w:pStyle w:val="Side"/><w:framePr w:y="2000"/>"#,
        "frame",
    ) + &paragraph("text");
    let pages = pages_with(&body, "", &[("word/styles.xml", styles.as_bytes())]);
    let (x, y) = position(&pages[0], "frame");
    assert!(close(x, 150.0) && close(y, 100.0 + 9.38), "{x} {y}");
}

#[test]
fn a_paragraph_of_hidden_text_leaves_nothing() {
    let hidden = r#"<w:p><w:pPr><w:rPr><w:vanish/></w:rPr></w:pPr><w:r><w:rPr><w:vanish/></w:rPr><w:t>secret</w:t></w:r></w:p>"#;
    let svg = &arial_pages(&(paragraph("one") + hidden + &paragraph("two")), &[])[0];
    let gap = position(svg, "two").1 - position(svg, "one").1;
    assert!(close(gap, ARIAL_LINE) && !svg.contains("secret"), "{svg}");
}

#[test]
fn a_heading_field_passes_over_text_that_shows_nothing() {
    let field = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> STYLEREF "Mark" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Stale</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
    let header = format!(
        r#"<w:hdr xmlns:w="w"><w:p><w:r><w:t>[</w:t></w:r>{field}<w:r><w:t>]</w:t></w:r></w:p></w:hdr>"#
    );
    let styles = arial(
        "<w:pPrDefault/>",
        r#"<w:style w:type="character" w:styleId="M"><w:name w:val="Mark"/></w:style>"#,
    );
    let marked = |text: &str| {
        format!(
            r#"<w:p><w:r><w:rPr><w:rStyle w:val="M"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r><w:r><w:t>text</w:t></w:r></w:p>"#
        )
    };
    let broken = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;
    // A space in the style clears what the header shows.
    let body = marked("Part 1") + broken + &marked(" ");
    let pages = pages_with(
        &body,
        r#"<w:headerReference w:type="default" r:id="header"/>"#,
        &[
            ("word/styles.xml", styles.as_bytes()),
            ("word/header.xml", header.as_bytes()),
        ],
    );
    assert!(pages[0].contains(">[Part 1]<"), "{}", pages[0]);
    let header = &pages[1][pages[1].find("docx-header").unwrap()..];
    let header = &header[..header.find("</text>").unwrap()];
    assert!(
        !header.contains("Part 1") && header.contains("[]"),
        "{header}"
    );
}

#[test]
fn text_goes_on_below_floating_objects_after_a_clearing_break() {
    let shape = r#"<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" relativeHeight="1" behindDoc="0"><wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="1270000" cy="635000"/><wp:wrapSquare wrapText="bothSides"/><a:graphic><a:graphicData><wps:wsp><wps:spPr><a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></wps:spPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#;
    let body = format!(
        r#"<w:p>{shape}<w:r><w:t>beside</w:t></w:r><w:r><w:br w:clear="all"/><w:t>below</w:t></w:r></w:p>"#
    );
    let svg = &arial_pages(&body, &[])[0];
    let (beside, below) = (position(svg, "beside"), position(svg, "below"));
    assert!(
        close(beside.0, 150.0) && close(beside.1, 59.38),
        "{beside:?}"
    );
    assert!(close(below.0, 50.0) && below.1 > 100.0, "{below:?}");
}

#[test]
fn a_cell_that_hides_its_mark_drops_a_last_line_that_holds_only_it() {
    let step = |properties: &str| {
        let text = r#"<w:p><w:pPr><w:spacing w:after="200"/></w:pPr><w:r><w:t>one</w:t><w:br/></w:r></w:p>"#;
        let row = |content: &str| format!("<w:tr>{}</w:tr>", cell(properties, content));
        let rows = row(text) + &row(&paragraph("two"));
        let svg = &arial_pages(&two_columns("", &rows), &[])[0];
        position(svg, "two").1 - position(svg, "one").1
    };
    // The line itself, and the 10 points below it.
    let gone = step("") - step("<w:hideMark/>");
    assert!(close(gone, ARIAL_LINE + 10.0), "{gone}");
}

#[test]
fn a_spaced_line_takes_the_lines_of_the_grid_once() {
    // Lines of 13 points at one and a half times the grid of 18 points.
    let line = |text: &str| formatted(r#"<w:spacing w:line="360" w:lineRule="auto"/>"#, text);
    let grid = r#"<w:docGrid w:type="lines" w:linePitch="360"/>"#;
    let pages = pages_with(&(line("一") + &line("二")), grid, &[]);
    let gap = position(&pages[0], "二").1 - position(&pages[0], "一").1;
    assert!(close(gap, 27.0), "{gap}");
    // One of 26 points takes two lines of the grid, and those are enough.
    let large = |text: &str| {
        format!(
            r#"<w:p><w:pPr><w:spacing w:line="360" w:lineRule="auto"/></w:pPr><w:r><w:rPr><w:sz w:val="40"/></w:rPr><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let pages = pages_with(&(large("一") + &large("二")), grid, &[]);
    let gap = position(&pages[0], "二").1 - position(&pages[0], "一").1;
    assert!(close(gap, 36.0), "{gap}");
}

#[test]
fn a_hidden_empty_item_counts_in_its_list_and_shows_nothing() {
    let numbering: &[u8] = br#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="N%1"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
    let list = r#"<w:numPr><w:numId w:val="1"/></w:numPr>"#;
    let hidden = format!("<w:p><w:pPr>{list}<w:rPr><w:vanish/></w:rPr></w:pPr></w:p>");
    let body = formatted(list, "one") + &hidden + &formatted(list, "two");
    let svg = &arial_pages(&body, &[("word/numbering.xml", numbering)])[0];
    assert!(svg.contains(">N1<") && svg.contains(">N3<"), "{svg}");
    assert!(!svg.contains(">N2<"), "{svg}");
    let gap = position(svg, "two").1 - position(svg, "one").1;
    assert!(close(gap, ARIAL_LINE), "{gap}");
}

#[test]
fn word_2010_sets_the_punctuation_of_centred_lines_closer_too() {
    // The line is 300 points wide and the text 310. The bracket may start no
    // line, so the character before it would go with it.
    let text = "あ".repeat(12) + "「" + &"あ".repeat(17) + "」";
    let body = formatted(r#"<w:jc w:val="center"/>"#, &text);
    let compress = r#"<w:characterSpacingControl w:val="compressPunctuation"/>"#;
    let lines = |mode: u32| {
        let settings = settings(mode, compress);
        let svg = pages_with(&body, "", &[("word/settings.xml", settings.as_bytes())]).remove(0);
        svg.split("<text ").skip(1).count()
    };
    assert_eq!(lines(14), 1);
    assert_eq!(lines(15), 2);
}

#[test]
fn a_small_picture_does_not_make_its_line_lower_than_one_of_text() {
    let picture = r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="25400" cy="25400"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId2"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let body = paragraph("one") + picture + &paragraph("two");
    let svg = &arial_pages(&body, &[("word/media/image1.png", &png())])[0];
    let gap = position(svg, "two").1 - position(svg, "one").1;
    assert!(close(gap, 2.0 * ARIAL_LINE), "{gap}");
}

#[test]
fn text_goes_on_behind_a_tab_past_the_margin_up_to_word_2010() {
    // The text is 300 points wide, and the tab stops at 320.
    let body = r#"<w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="6400"/></w:tabs></w:pPr><w:r><w:t>one</w:t></w:r><w:r><w:tab/><w:t>two</w:t></w:r></w:p>"#;
    let place = |mode: u32| {
        let settings = settings(mode, "");
        let svg = arial_pages(body, &[("word/settings.xml", settings.as_bytes())]).remove(0);
        let ((_, one), (x, two)) = (position(&svg, "one"), position(&svg, "two"));
        (x, close(one, two))
    };
    let (x, same) = place(14);
    assert!(close(x, 370.0) && same, "{x} {same}");
    let (x, _) = place(15);
    assert!(x < 350.0, "{x}");
}

#[test]
fn text_goes_on_behind_a_tab_past_the_indent_up_to_word_2010() {
    // The text is 300 points wide; its indent leaves 200, and the tab stops
    // at 220.
    let body = r#"<w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="4400"/></w:tabs><w:ind w:right="2000"/></w:pPr><w:r><w:t>one</w:t></w:r><w:r><w:tab/><w:t>two</w:t></w:r></w:p>"#;
    let settings = settings(14, "");
    let svg = arial_pages(body, &[("word/settings.xml", settings.as_bytes())]).remove(0);
    let ((_, one), (x, two)) = (position(&svg, "one"), position(&svg, "two"));
    assert!(close(x, 270.0) && close(one, two), "{x} {one} {two}");
}

#[test]
fn text_behind_a_page_break_at_the_start_is_the_first_line() {
    let place = |before: &str| {
        let body = format!(
            r#"<w:p><w:pPr><w:ind w:left="1000" w:hanging="1000"/></w:pPr>{before}<w:r><w:br w:type="page"/></w:r><w:r><w:t>text</w:t></w:r></w:p>"#
        );
        position(&arial_pages(&body, &[])[1], "text").0
    };
    assert!(close(place(""), 50.0), "{}", place(""));
    let behind = place("<w:r><w:t>more</w:t></w:r>");
    assert!(close(behind, 100.0), "{behind}");
}

#[test]
fn the_cells_of_a_row_share_their_widest_margins_above_and_below() {
    let margins =
        r#"<w:tcMar><w:top w:w="100" w:type="dxa"/><w:bottom w:w="200" w:type="dxa"/></w:tcMar>"#;
    let tall = paragraph("one") + &paragraph("two") + &paragraph("three");
    let row = |first: &str, second: &str| {
        format!(
            "<w:tr>{}{}</w:tr>",
            cell("", first),
            cell(margins, &paragraph(second))
        )
    };
    let svg = &arial_pages(
        &two_columns("", &(row(&tall, "a") + &row("<w:p/>", "b"))),
        &[],
    )[0];
    assert!(close(position(svg, "one").1, position(svg, "a").1));
    // The 10 points below the short text are left below the tall one, and
    // the 5 above it stand over the next row, with the line between them.
    let gap = position(svg, "b").1 - position(svg, "three").1;
    assert!(close(gap, ARIAL_LINE + 10.0 + 5.0 + 1.0), "{gap}");
}

#[test]
fn a_table_whose_text_is_in_a_frame_stands_in_that_frame() {
    let frame = r#"<w:framePr w:hSpace="100" w:wrap="around" w:vAnchor="page" w:hAnchor="page" w:x="4000" w:y="3000"/>"#;
    let row = format!(
        "<w:tr>{}{}</w:tr>",
        cell("", &formatted(frame, "one")),
        cell("", &formatted(frame, "two"))
    );
    let body = two_columns("", &row) + &paragraph("text");
    let svg = &arial_pages(&body, &[])[0];
    let (one, two, text) = (
        position(svg, "one"),
        position(svg, "two"),
        position(svg, "text"),
    );
    assert!((200.0..207.0).contains(&one.0), "{one:?}");
    assert!((150.0..162.0).contains(&one.1), "{one:?}");
    assert!(close(two.0 - one.0, 125.0) && close(two.1, one.1));
    assert!(close(text.0, 50.0) && close(text.1, 59.38), "{text:?}");
}

#[test]
fn a_large_list_number_makes_room_above_its_line_alone() {
    let numbering: &[u8] = br#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1"/><w:rPr><w:sz w:val="40"/></w:rPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
    let body = formatted(r#"<w:numPr><w:numId w:val="1"/></w:numPr>"#, "item") + &paragraph("next");
    let svg = &arial_pages(&body, &[("word/numbering.xml", numbering)])[0];
    let (item, next) = (position(svg, "item").1, position(svg, "next").1);
    assert!(close(item, 50.0 + 18.76), "{item}");
    assert!(close(next - item, ARIAL_LINE), "{next}");
}

#[test]
fn a_cell_that_keeps_its_line_is_as_wide_as_its_longest_word() {
    let narrow = r#"<w:tcW w:w="400" w:type="dxa"/><w:noWrap/>"#;
    let wide = r#"<w:tcW w:w="2000" w:type="dxa"/>"#;
    let table = sized("", &[400, 2000], &[(narrow, "Unbreakable"), (wide, "bb")]);
    let svg = &arial_pages(&table, &[("word/settings.xml", MODERN)])[0];
    let word = steps(svg, &["Unbreakable", "bb"])[0];
    assert!((60.0..70.0).contains(&word), "{word}");
}

#[test]
fn the_indents_of_an_empty_paragraph_ask_for_no_width() {
    let indented = format!(
        r#"<w:tc><w:tcPr><w:tcW w:w="400" w:type="dxa"/></w:tcPr>{}<w:p><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr><w:ind w:left="1000"/></w:pPr></w:p></w:tc>"#,
        paragraph("a")
    );
    let body = format!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="400"/><w:gridCol w:w="2000"/></w:tblGrid><w:tr>{indented}{}</w:tr></w:tbl><w:p/>"#,
        cell("", &paragraph("b"))
    );
    let svg = &arial_pages(&body, &[("word/settings.xml", MODERN)])[0];
    assert!(close(steps(svg, &["a", "b"])[0], 20.0), "{svg}");
}

#[test]
fn aptos_display_has_widths_of_its_own() {
    let width = |font: &str| {
        let body = format!(
            r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"/><w:spacing w:val="20"/></w:rPr><w:t>nno</w:t></w:r></w:p>"#
        );
        let places = places(&arial_pages(&body, &[])[0], "nno");
        places[2] - places[0] - 2.0
    };
    assert!(close(width("Aptos"), 11.0), "{}", width("Aptos"));
    assert!(
        close(width("Aptos Display"), 10.1),
        "{}",
        width("Aptos Display")
    );
}

/// A table at a place of its own `from` twentieths of a point below the text,
/// with rows of `height`.
fn floating(from: u32, rows: &str) -> String {
    format!(
        r#"<w:tbl><w:tblPr><w:tblpPr w:leftFromText="100" w:rightFromText="100" w:vertAnchor="text" w:horzAnchor="margin" w:tblpX="1" w:tblpY="{from}"/><w:tblW w:w="2000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="1000"/></w:tblGrid>{rows}</w:tbl>"#
    )
}

#[test]
fn a_narrow_floating_table_goes_on_over_the_page_where_its_first_row_fits() {
    let rows = |properties: &str| {
        (0..4)
            .map(|row| {
                format!(
                    "<w:tr><w:trPr>{properties}</w:trPr>{}</w:tr>",
                    cell("", &paragraph(&format!("row {row}")))
                )
            })
            .collect::<String>()
    };
    // Two lines and a half are left on the page.
    let page = |table: &str| arial_pages(&(filled(15) + table + &paragraph("after")), &[]);
    let pages = page(&floating(1, &rows("")));
    assert!(pages[0].contains(">row 1<") && !pages[0].contains(">row 2<"));
    // The text goes on beside the rest, from the top of the page.
    let (row, after) = (position(&pages[1], "row 2"), position(&pages[1], "after"));
    assert!(
        close(row.1, after.1) && after.0 > 150.0,
        "{row:?} {after:?}"
    );
    // Rows of 40 points do not fit there: the table moves as a whole, and
    // stands as far below the top as it asks to stand below its text.
    let pages = page(&floating(360, &rows(r#"<w:trHeight w:val="800"/>"#)));
    assert!(!pages[0].contains(">row 0<"), "{}", pages[0]);
    let (row, after) = (position(&pages[1], "row 0"), position(&pages[1], "after"));
    assert!(
        close(row.1 - after.1, 18.0) && close(after.0, 50.0),
        "{row:?} {after:?}"
    );
}

#[test]
fn a_merged_cell_goes_on_beside_the_last_of_its_rows() {
    let lines = (0..9)
        .map(|line| paragraph(&format!("line {line}")))
        .collect::<String>();
    let row = |merge: &str, content: &str, text: &str| {
        format!(
            "<w:tr>{}{}</w:tr>",
            cell(merge, content),
            cell("", &paragraph(text))
        )
    };
    let rows = row(r#"<w:vMerge w:val="restart"/>"#, &lines, "a")
        + &row("<w:vMerge/>", "<w:p/>", "b")
        + &row("<w:vMerge/>", "<w:p/>", "c");
    let body = filled(12) + &two_columns("", &rows) + &paragraph("after");
    let pages = arial_pages(&body, &[("word/settings.xml", MODERN)]);
    assert_eq!(pages.len(), 2);
    // All rows stand on the first page, and the merged text runs down to
    // its foot, once.
    for text in ["a", "b", "c", "line 0", "line 3"] {
        position(&pages[0], text);
    }
    let (three, four) = (position(&pages[0], "line 3"), position(&pages[0], "line 4"));
    assert!(close(four.1 - three.1, ARIAL_LINE), "{three:?} {four:?}");
    assert!(!pages[0].contains(">line 5<"), "{}", pages[0]);
    let (five, after) = (position(&pages[1], "line 5"), position(&pages[1], "after"));
    assert!(five.1 < 65.0 && after.1 > five.1 + 4.0 * ARIAL_LINE - 0.1);
}

#[test]
fn a_table_in_the_text_starts_below_what_floats_there() {
    let shape = r#"<w:p><w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" relativeHeight="1" behindDoc="0"><wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="1270000" cy="635000"/><wp:wrapSquare wrapText="bothSides"/><a:graphic><a:graphicData><wps:wsp><wps:spPr><a:prstGeom prst="rect"/></wps:spPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r><w:r><w:t>beside</w:t></w:r></w:p>"#;
    let row = format!("<w:tr>{}</w:tr>", cell("", &paragraph("row")));
    let svg = &arial_pages(&(shape.to_owned() + &two_columns("", &row)), &[])[0];
    let (beside, row) = (position(svg, "beside"), position(svg, "row"));
    assert!(close(beside.0, 150.0), "{beside:?}");
    // The shape ends 50 points below the margin.
    assert!((109.0..111.0).contains(&row.1), "{row:?}");
}

/// Narrow and wide characters are balanced, as Word sets Japanese files up.
const BALANCED: &str = "<w:compat><w:balanceSingleByteDoubleByteWidth/></w:compat>";
const COMPRESSED: &str = r#"<w:characterSpacingControl w:val="compressPunctuation"/>"#;

/// The lines of text of a page in MS Mincho, `more` in the settings.
fn mincho_lines(mode: u32, more: &str, section: &str, properties: &str, text: &str) -> Vec<String> {
    let settings = settings(mode, more);
    let extra: [(&str, &[u8]); 1] = [("word/settings.xml", settings.as_bytes())];
    let svg = pages_with(&formatted(properties, text), section, &extra).remove(0);
    svg.split("<text ")
        .skip(1)
        .map(|line| {
            let line = line.split("</text>").next().unwrap();
            line.split("</tspan>")
                .filter_map(|piece| piece.rsplit('>').next())
                .collect()
        })
        .collect()
}

const JUSTIFIED: &str = r#"<w:jc w:val="both"/>"#;

#[test]
fn a_justified_line_takes_room_from_dots_and_from_beside_letters() {
    let (ten, nine) = ("あ".repeat(10), "あ".repeat(9));
    let more = "ん".repeat(10);
    // Five points over a line of 300: a letter of 5 and 30 kana.
    let apart = format!(r#"<w:autoSpaceDE w:val="0"/>{JUSTIFIED}"#);
    let dots = format!("a{ten}・{ten}・ああああああああ");
    let lines = |properties: &str, text: &str| {
        let text = text.to_owned() + &more;
        mincho_lines(15, COMPRESSED, "", properties, &text)
    };
    assert_eq!(lines(&apart, &dots)[1], more);
    let kana = dots.replace('・', "い");
    assert_eq!(lines(&apart, &kana)[1], "あ".to_owned() + &more);
    // Letters stand a quarter of an em off the kana, and half as far here.
    let letters = format!("{nine}aa{nine}aaa{nine}");
    assert_eq!(lines(JUSTIFIED, &letters)[1], more);
    let not = r#"<w:characterSpacingControl w:val="doNotCompress"/>"#;
    let loose = mincho_lines(15, not, "", JUSTIFIED, &(letters + &more));
    assert_eq!(loose[1], "あ".to_owned() + &more);
    // A full stop hangs out of a line that is set closer.
    let stop = format!("a{ten}、{ten}、ああああああああ。");
    assert_eq!(lines(&apart, &stop)[1], more);
}

#[test]
fn marks_share_an_em_where_the_text_is_kerned() {
    // Where the next run starts, which the page says only where the marks
    // before it stand closer.
    let end = |more: &str, kern: &str, text: &str| {
        let fonts = r#"<w:rFonts w:ascii="ＭＳ 明朝" w:eastAsia="ＭＳ 明朝" w:hAnsi="ＭＳ 明朝"/>"#;
        let body = format!(
            r#"<w:p><w:r><w:rPr>{fonts}{kern}</w:rPr><w:t>{text}</w:t></w:r><w:r><w:rPr><w:color w:val="FF0000"/></w:rPr><w:t>終</w:t></w:r></w:p>"#
        );
        let settings = settings(15, more);
        let extra: [(&str, &[u8]); 1] = [("word/settings.xml", settings.as_bytes())];
        let svg = pages_with(&body, "", &extra).remove(0);
        let run = svg
            .split("<tspan")
            .find(|run| run.contains(">終<"))
            .unwrap();
        let place = run.split(" x=\"").nth(1)?;
        place.split('"').next()?.parse::<f64>().ok()
    };
    let (kerned, not) = (r#"<w:kern w:val="2"/>"#, r#"<w:kern w:val="0"/>"#);
    let never = format!("<w:noPunctuationKerning/>{COMPRESSED}");
    for (text, shared) in [
        ("甲」「乙", 1.0),
        ("甲。」乙", 1.0),
        ("甲」・「乙", 2.0),
        ("甲（「乙", 1.0),
    ] {
        let place = 50.0 + text.chars().count() as f64 * 10.0 - shared * 5.0;
        for more in [COMPRESSED, ""] {
            assert!(close(end(more, kerned, text).unwrap(), place), "{text}");
        }
        assert_eq!(end(COMPRESSED, not, text), None, "{text}");
        assert_eq!(end(&never, kerned, text), None, "{text}");
    }
    for text in ["甲「」乙", "甲・・乙", "甲！」乙"] {
        assert_eq!(end(COMPRESSED, kerned, text), None, "{text}");
    }
    // Each language has its own pairs.
    for (language, shared) in [
        ("ja-JP", [true, true, true]),
        ("zh-CN", [true, true, true]),
        ("zh-TW", [false, true, true]),
        ("en-US", [false, false, true]),
        ("ko-KR", [false, false, false]),
    ] {
        let kerned = format!(r#"{kerned}<w:lang w:eastAsia="{language}"/>"#);
        let found =
            ["甲。」乙", "甲」、乙", "甲」「乙"].map(|text| end("", &kerned, text).is_some());
        assert_eq!(found, shared, "{language}");
    }
}

#[test]
fn a_style_says_whether_punctuation_may_stand_past_the_end_of_a_line() {
    let more = "ん".repeat(10);
    let second = |overflows: &str, mark: char| {
        let properties = format!("{overflows}{JUSTIFIED}");
        let text = format!("{}{mark}{more}", "あ".repeat(30));
        let not = r#"<w:characterSpacingControl w:val="doNotCompress"/>"#;
        mincho_lines(15, not, "", &properties, &text).remove(1)
    };
    let off = r#"<w:overflowPunct w:val="0"/>"#;
    assert_eq!(second("", '。'), more);
    assert_eq!(second(off, '。'), format!("あ。{more}"));
    // Those of Latin text only where the file asks for it.
    assert_eq!(second("", ','), format!("あ,{more}"));
    assert_eq!(second("<w:overflowPunct/>", ','), more);
}

#[test]
fn characters_set_closer_by_the_file_leave_a_line_more_to_give() {
    // Characters of 9 points, 299.5 points of room: the 34th is 6.5 over,
    // and the line before it 2.5 short.
    let text = "あ".repeat(10) + "、" + &"あ".repeat(10) + "、" + &"あ".repeat(10) + "、あ";
    let line = |spacing: i32, right: u32, text: &str| {
        let body = format!(
            r#"<w:p><w:pPr>{JUSTIFIED}<w:ind w:right="{right}"/></w:pPr><w:r><w:rPr><w:spacing w:val="{spacing}"/></w:rPr><w:t>{text}んんんんん</w:t></w:r></w:p>"#
        );
        let settings = settings(15, COMPRESSED);
        let extra: [(&str, &[u8]); 1] = [("word/settings.xml", settings.as_bytes())];
        pages_with(&body, "", &extra).remove(0)
    };
    let svg = line(-20, 10, &text);
    assert!(svg.contains(">んんんんん<"), "{svg}");
}

#[test]
fn small_kana_may_start_a_line_unless_the_file_is_strict() {
    let line = |mark: &str, more: &str| {
        let text = "あ".repeat(30) + mark + "ん";
        mincho_lines(15, more, "", "", &text).remove(1)
    };
    for mark in ["ょ", "ー", "…"] {
        assert_eq!(line(mark, ""), mark.to_owned() + "ん");
    }
    let strict = "<w:strictFirstAndLastChars/>";
    assert_eq!(line("ょ", strict), "あょん");
    assert_eq!(line("℃", ""), "あ℃ん");
}

#[test]
fn a_line_of_the_grid_may_leave_its_room_past_the_foot() {
    // Ten lines of 20.2 points on 200.
    let body = (0..11).map(|_| paragraph("行")).collect::<String>();
    let grid = r#"<w:docGrid w:type="lines" w:linePitch="404"/>"#;
    let pages = pages_with(&body, grid, &[]);
    assert_eq!(pages[0].matches(">行<").count(), 10);
}

#[test]
fn an_empty_line_off_the_grid_is_as_tall_as_its_latin_font() {
    let styles = STYLES.replace(r#"w:ascii="ＭＳ 明朝""#, r#"w:ascii="Arial""#);
    let gap = |snap: u8| {
        let empty = format!(r#"<w:p><w:pPr><w:snapToGrid w:val="{snap}"/></w:pPr></w:p>"#);
        let line = |text: &str| formatted(r#"<w:snapToGrid w:val="0"/>"#, text);
        let body = line("上") + &empty + &line("下");
        let grid = r#"<w:docGrid w:type="lines" w:linePitch="200"/>"#;
        let extra: [(&str, &[u8]); 1] = [("word/styles.xml", styles.as_bytes())];
        let svg = pages_with(&body, grid, &extra).remove(0);
        position(&svg, "下").1 - position(&svg, "上").1
    };
    assert!(close(gap(0), 13.0 + ARIAL_LINE), "{}", gap(0));
}

#[test]
fn a_continuous_section_takes_over_a_page_that_is_still_empty() {
    let end = format!(
        r#"<w:p><w:pPr><w:rPr><w:vanish/></w:rPr><w:sectPr>{PAGE}</w:sectPr></w:pPr></w:p>"#
    );
    let pages = pages_with(
        &(end + &paragraph("後")),
        r#"<w:type w:val="continuous"/>"#,
        &[],
    );
    assert_eq!(pages.len(), 1);
}

#[test]
fn each_script_of_a_run_has_the_font_that_the_file_names_for_it() {
    let line = |fonts: &str, text: &str| {
        let body =
            format!(r#"<w:p><w:r><w:rPr><w:rFonts {fonts}/></w:rPr><w:t>{text}</w:t></w:r></w:p>"#);
        arial_pages(&body, &[]).remove(0)
    };
    let font = |svg: &str, text: &str| {
        let at = svg.find(&format!(">{text}</tspan>")).unwrap();
        attribute(&svg[svg[..at].rfind('<').unwrap()..at], "font-family").unwrap()
    };
    let svg = line(r#"w:ascii="Calibri" w:hAnsi="Times New Roman""#, "ab éè");
    assert!(font(&svg, "ab ").starts_with("Calibri"), "{svg}");
    assert!(font(&svg, "éè").contains("Times New Roman"), "{svg}");
    let svg = line(
        r#"w:ascii="ＭＳ 明朝" w:hAnsi="ＭＳ 明朝" w:eastAsia="ＭＳ Ｐ明朝""#,
        "abかな",
    );
    assert!(font(&svg, "ab").starts_with("ＭＳ 明朝"), "{svg}");
    assert!(font(&svg, "かな").starts_with("ＭＳ Ｐ明朝"), "{svg}");
}

#[test]
fn a_no_break_hyphen_is_as_wide_as_a_hyphen() {
    let body = r#"<w:p><w:r><w:rPr><w:spacing w:val="20"/></w:rPr><w:t>n</w:t><w:noBreakHyphen/><w:t>n</w:t></w:r></w:p>"#;
    let places = places(&arial_pages(body, &[])[0], "n\u{2011}n");
    assert!(close(places[2] - places[1], 3.33 + 1.0), "{places:?}");
}

#[test]
fn word_2010_ends_lines_at_whole_cells_of_the_character_grid() {
    // 31 cells of 9.5 points take 294.5 of 300: 30 kana, two letters and,
    // in the rest, one more.
    let text = "aa".to_owned() + &"あ".repeat(30) + "aんん";
    let grid = r#"<w:docGrid w:type="linesAndChars" w:linePitch="360" w:charSpace="-2048"/>"#;
    let apart = r#"<w:autoSpaceDE w:val="0"/>"#;
    let second = |mode: u32| mincho_lines(mode, "", grid, apart, &text).remove(1);
    assert_eq!(second(14), "aんん");
    assert_eq!(second(15), "んん");
}

#[test]
fn balanced_spaces_beside_japanese_are_half_an_em_wide() {
    let line = |text: &str| {
        let body = format!(
            r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:eastAsia="ＭＳ 明朝"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#
        );
        let settings = settings(15, BALANCED);
        arial_pages(&body, &[("word/settings.xml", settings.as_bytes())]).remove(0)
    };
    // Those between letters are as wide as the font has them.
    let svg = line("あ  bc d");
    let first = places(&svg, "bc d");
    assert!(close(first[0], 50.0 + 10.0 + 2.0 * 5.0), "{first:?}");
    assert!(close(first[3] - first[2], 2.78), "{first:?}");
    // The start of a paragraph counts as Japanese.
    let svg = line(" bcd");
    assert!(close(places(&svg, "bcd")[0], 55.0), "{svg}");
}

#[test]
fn balanced_character_spacing_counts_twice_for_wide_characters() {
    let widths = |more: &str| {
        let body =
            r#"<w:p><w:r><w:rPr><w:spacing w:val="20"/></w:rPr><w:t>漢字abc</w:t></w:r></w:p>"#;
        let settings = settings(15, more);
        let extra: [(&str, &[u8]); 1] = [("word/settings.xml", settings.as_bytes())];
        let places = places(&pages_with(body, "", &extra)[0], "漢字abc");
        (places[1] - places[0], places[4] - places[3])
    };
    let (wide, narrow) = widths("");
    assert!(close(wide, 11.0) && close(narrow, 6.0), "{wide} {narrow}");
    let (wide, narrow) = widths(BALANCED);
    assert!(close(wide, 12.0) && close(narrow, 6.0), "{wide} {narrow}");
}

#[test]
fn the_character_grid_is_not_for_headers() {
    let header = format!(
        r#"<w:hdr xmlns:w="w">{}</w:hdr>"#,
        formatted(r#"<w:jc w:val="right"/>"#, "漢字漢字")
    );
    let section = r#"<w:headerReference w:type="default" r:id="header"/><w:docGrid w:type="linesAndChars" w:linePitch="360" w:charSpace="8192"/>"#;
    let extra: [(&str, &[u8]); 1] = [("word/header.xml", header.as_bytes())];
    let svg = pages_with(&paragraph("本文"), section, &extra).remove(0);
    assert!(close(position(&svg, "漢字漢字").0, 350.0), "{svg}");
}

#[test]
fn the_space_around_a_paragraph_stays_where_a_row_splits() {
    // Two lines and a half, 27 points, are left on the page.
    let page = |first: &str, second: &str| {
        let text = formatted(first, "one") + &formatted(second, "two");
        let row = format!(
            "<w:tr>{}{}</w:tr>",
            cell("", &text),
            cell("", &text.replace("one", "side"))
        );
        arial_pages(&(filled(15) + &two_columns("", &row)), &[])
    };
    let after = |points: u32| format!(r#"<w:spacing w:after="{}"/>"#, points * 20);
    assert!(page(&after(10), "")[0].contains(">one<"));
    let pages = page(&after(25), "");
    assert!(!pages[0].contains(">one<") && pages[1].contains(">one<"));
    let top = |before: u32| {
        let before = format!(r#"<w:spacing w:before="{}"/>"#, before * 20);
        let pages = page("", &before);
        assert!(pages[0].contains(">one<"));
        position(&pages[1], "two").1
    };
    assert!(close(top(20) - top(16), 4.0), "{} {}", top(20), top(16));
    // The space after the last paragraph needs room too.
    let pages = page("", &after(10));
    assert!(!pages[0].contains(">two<") && pages[1].contains(">two<"));
    assert!(page("", &after(2))[0].contains(">two<"));
}

#[test]
fn an_indent_in_characters_counts_up_to_the_number_of_a_list() {
    let numbering: &[u8] = br#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1"/><w:pPr><w:ind w:left="420" w:hanging="420"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
    let item = formatted(
        r#"<w:numPr><w:numId w:val="1"/></w:numPr><w:ind w:leftChars="100" w:left="620"/>"#,
        "項目",
    );
    let svg = &pages_with(&item, "", &[("word/numbering.xml", numbering)])[0];
    assert!(close(position(svg, "項目").0, 50.0 + 10.0 + 21.0), "{svg}");
}

#[test]
fn a_row_of_a_table_in_a_cell_splits_where_the_page_ends() {
    let lines = (0..5)
        .map(|line| paragraph(&format!("line {line}")))
        .collect::<String>();
    let row = |content: &str| format!("<w:tr>{}</w:tr>", cell("", content));
    let nested = two_columns("", &row(&lines)) + "<w:p/>";
    let settings = settings(14, "");
    let body = filled(14) + &two_columns("", &row(&nested)) + &paragraph("after");
    let pages = arial_pages(&body, &[("word/settings.xml", settings.as_bytes())]);
    assert_eq!(pages.len(), 2);
    let on = |page: usize| pages[page].matches(">line ").count();
    assert_eq!((on(0), on(1)), (3, 2), "{}", pages[0]);
    assert!(position(&pages[1], "line 3").1 < 65.0);
}

/// A page break.
const BREAK: &str = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;

#[test]
fn the_margins_of_even_pages_change_sides_where_they_are_mirrored() {
    let margins = r#"<w:pgMar w:top="1000" w:right="600" w:bottom="1000" w:left="2000" w:header="200" w:footer="200"/>"#;
    let frame = |text: &str, align: &str| {
        formatted(
            &format!(
                r#"<w:framePr w:w="400" w:h="400" w:hRule="exact" w:wrap="around" w:hAnchor="page" w:vAnchor="page" w:xAlign="{align}" w:y="200"/>"#
            ),
            text,
        )
    };
    let body = frame("in", "inside")
        + &paragraph("one")
        + BREAK
        + &frame("out", "outside")
        + &paragraph("two");
    let show = |size: &str, more: &str| {
        let settings = settings(15, more);
        let section = format!("{size}{margins}");
        let extra: [(&str, &[u8]); 1] = [("word/settings.xml", settings.as_bytes())];
        pages_with(&body, &section, &extra)
    };
    let high = r#"<w:pgSz w:w="8000" w:h="10000"/>"#;
    let mirror = "<w:mirrorMargins/>";
    let (plain, mirrored) = (show(high, ""), show(high, mirror));
    assert!(close(position(&plain[0], "one").0, 100.0));
    assert!(close(position(&plain[1], "two").0, 100.0));
    assert!(close(position(&mirrored[0], "one").0, 100.0));
    assert!(close(position(&mirrored[1], "two").0, 30.0));
    // The left edge is the inner one of the first page and the outer one of
    // the second.
    assert!(close(position(&mirrored[0], "in").0, 0.0));
    assert!(close(position(&mirrored[1], "out").0, 0.0));
    // Pages that are wider than high have it the other way round.
    let wide = show("", mirror);
    assert!(close(position(&wide[0], "one").0, 30.0));
    assert!(close(position(&wide[1], "two").0, 100.0));
}

#[test]
fn sections_that_start_on_odd_pages_leave_the_back_of_a_mirrored_sheet_blank() {
    let end = format!("<w:p><w:pPr><w:sectPr>{PAGE}</w:sectPr></w:pPr></w:p>");
    let body = paragraph("first") + &end + &paragraph("second");
    let settings = settings(15, "<w:mirrorMargins/>");
    let extra: [(&str, &[u8]); 1] = [("word/settings.xml", settings.as_bytes())];
    let pages = pages_with(&body, r#"<w:pgNumType w:start="1"/>"#, &extra);
    assert_eq!(pages.len(), 3);
    assert!(!pages[1].contains("<text"), "{}", pages[1]);
}

#[test]
fn a_text_box_stands_on_the_lines_of_the_page() {
    let body = text_box("", "", &(paragraph("上") + &paragraph("下")));
    let grid = r#"<w:docGrid w:type="lines" w:linePitch="400"/>"#;
    let gap = |svg: &str| position(svg, "下").1 - position(svg, "上").1;
    assert!(close(gap(&pages_with(&body, grid, &[])[0]), 20.0));
    // Not where it hangs in a header.
    let header =
        format!(r#"<w:hdr xmlns:w="w" xmlns:wp="wp" xmlns:a="a" xmlns:wps="wps">{body}</w:hdr>"#);
    let section = format!(r#"<w:headerReference w:type="default" r:id="header"/>{grid}"#);
    let extra: [(&str, &[u8]); 1] = [("word/header.xml", header.as_bytes())];
    let pages = pages_with(&paragraph("本文"), &section, &extra);
    assert!(close(gap(&pages[0]), 13.0), "{}", gap(&pages[0]));
}

#[test]
fn the_text_of_a_box_keeps_clear_of_its_outline() {
    let left = |outline: &str| {
        let body = text_box(outline, "", &paragraph("枠の中"));
        position(&pages(&body)[0], "枠の中").0
    };
    assert!(close(left(""), 70.0));
    let black = r#"<a:ln w="50800"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln>"#;
    assert!(close(left(black), 72.0), "{}", left(black));
    // An outline that is not painted still has its width.
    let none = r#"<a:ln w="50800"><a:noFill/></a:ln>"#;
    assert!(close(left(none), 72.0), "{}", left(none));
}

#[test]
fn an_empty_bracket_is_not_left_behind_at_the_end_of_a_line() {
    // 300 points hold thirty characters.
    let text = "あ".repeat(27) + "（　　　）い";
    let lines = mincho_lines(15, "", "", "", &text);
    assert_eq!(lines[0], "あ".repeat(27));
    assert_eq!(lines[1], "（　　　）い");
}

#[test]
fn signs_are_as_wide_as_in_the_font_that_draws_them() {
    // A picture stands right after the sign.
    let width = |font: &str, text: &str| {
        let body = format!(
            r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"/></w:rPr><w:t>{text}</w:t><w:drawing><wp:inline><wp:extent cx="127000" cy="127000"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId2"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#
        );
        let svg = arial_pages(&body, &[("word/media/image1.png", &png())]).remove(0);
        let image = &svg[svg.find("<image ").unwrap()..];
        attribute(image, "x").unwrap().parse::<f64>().unwrap() - 50.0
    };
    // A tick in Wingdings, and the bullet of Symbol.
    let (tick, bullet) = (width("Wingdings", "\u{f0fc}"), width("Symbol", "\u{f0b7}"));
    assert!(close(tick, 7.9) && close(bullet, 4.6), "{tick} {bullet}");
    // Word takes a box to tick from Segoe UI Symbol where the font lacks it,
    // and an arrow of mathematics from Cambria Math.
    for (font, sign, expected) in [
        ("Segoe UI Symbol", "☐", 8.6),
        ("Arial", "☐", 8.6),
        ("Arial", "⇒", 8.7),
    ] {
        let width = width(font, sign);
        assert!(close(width, expected), "{font} {sign}: {width}");
    }
}

#[test]
fn spaces_at_the_end_stand_past_a_right_tab() {
    let x = |text: &str| {
        let body = format!(
            r#"<w:p><w:pPr><w:tabs><w:tab w:val="right" w:pos="4000"/></w:tabs></w:pPr><w:r><w:tab/><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#
        );
        let svg = arial_pages(&body, &[]).remove(0);
        let at = svg.find(">end").unwrap();
        let element = &svg[svg[..at].rfind("<text ").unwrap()..at];
        let number = |text: String| text.split(' ').next().unwrap().parse::<f64>().unwrap();
        let x = number(attribute(element, "x").unwrap());
        // Three spaces of 2.78 points are part of what ends there.
        x - text.matches(' ').count() as f64 * 2.78
    };
    assert!(close(x("end"), x("end   ")), "{} {}", x("end"), x("end   "));
}

#[test]
fn letters_in_a_symbol_font_are_its_pictures() {
    let run = |font: &str, text: &str| {
        format!(
            r#"<w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"/></w:rPr><w:t>{text}</w:t></w:r>"#
        )
    };
    // As letters, as codes of the font, and in an element of their own.
    let body = format!(
        "<w:p>{}</w:p><w:p>{}</w:p><w:p>{}</w:p><w:p>{}</w:p>",
        run("Symbol", "abg"),
        run("Wingdings", "\u{f0fc}"),
        r#"<w:r><w:sym w:font="Symbol" w:char="F0B4"/></w:r>"#,
        run("Arial", "abg")
    );
    let svg = &arial_pages(&body, &[])[0];
    for shown in ["αβγ", "✓", "×", "abg"] {
        assert!(svg.contains(&format!(">{shown}<")), "no {shown}: {svg}");
    }
}

fn field(instruction: &str, result: &str) -> String {
    format!(
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve">{instruction}</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>{result}</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#
    )
}

#[test]
fn a_header_works_out_its_conditions_and_shows_the_properties() {
    let header = |content: &str| format!(r#"<w:hdr xmlns:w="w"><w:p>{content}</w:p></w:hdr>"#);
    let nested = format!(
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> IF </w:instrText></w:r>{}<w:r><w:instrText xml:space="preserve"> = 1 "opening" "later" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>stale</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#,
        field(" PAGE ", "1")
    );
    let condition = header(&nested);
    let property = header(&field(r#" DOCPROPERTY "Status" "#, "stale"));
    let properties: &[u8] = br#"<Properties xmlns:vt="vt"><property name="Status"><vt:lpwstr>Draft</vt:lpwstr></property></Properties>"#;
    let show = |header: &str| {
        pages_with(
            &(paragraph("one") + BREAK + &paragraph("two")),
            r#"<w:headerReference w:type="default" r:id="header"/>"#,
            &[
                ("word/header.xml", header.as_bytes()),
                ("docProps/custom.xml", properties),
            ],
        )
    };
    let pages = show(&condition);
    assert!(pages[0].contains(">opening<"), "{}", pages[0]);
    assert!(pages[1].contains(">later<"), "{}", pages[1]);
    assert!(show(&property)[0].contains(">Draft<"));
}

#[test]
fn a_long_paragraph_kept_with_the_next_ends_the_page_inside() {
    // 200 points hold 17 lines; fourteen come before.
    let long = "word ".repeat(150);
    let kept = formatted("<w:keepNext/>", long.trim());
    let pages = arial_pages(&(filled(14) + &kept + &paragraph("after")), &[]);
    assert_eq!(pages[0].matches("<text ").count(), 17, "{}", pages[0]);
    let whole = formatted("<w:keepNext/><w:keepLines/>", long.trim());
    let pages = arial_pages(&(filled(14) + &whole + &paragraph("after")), &[]);
    assert!(!pages[0].contains("word word"));
}

#[test]
fn a_row_under_a_repeated_header_is_no_taller_in_word_2013() {
    let line = |text: &str, edge: &str, size: u32| {
        format!(
            r#"<w:tc><w:tcPr><w:tcBorders><w:{edge} w:val="single" w:sz="{size}"/></w:tcBorders></w:tcPr>{}</w:tc>"#,
            paragraph(text)
        )
    };
    let rows = (1..=20)
        .map(|row| format!("<w:tr>{}</w:tr>", line(&format!("row {row}"), "bottom", 4)))
        .collect::<String>();
    let body = format!(
        r#"<w:tbl><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:trPr><w:tblHeader/></w:trPr>{}</w:tr>{rows}</w:tbl>"#,
        line("head", "bottom", 48)
    );
    let step = |mode: u32| {
        let settings = settings(mode, "");
        let pages = arial_pages(&body, &[("word/settings.xml", settings.as_bytes())]);
        let first = (1..=20)
            .find(|row| pages[1].contains(&format!(">row {row}<")))
            .unwrap();
        let y = |row: usize| position(&pages[1], &format!("row {row}")).1;
        y(first + 1) - y(first)
    };
    // The line under the header is 5.5 points thicker.
    assert!(close(step(14) - step(15), 0.0), "{} {}", step(14), step(15));
}

#[test]
fn a_part_of_a_split_row_is_as_tall_as_the_row_asks() {
    let lines = (0..4)
        .map(|line| paragraph(&format!("line {line}")))
        .collect::<String>();
    let row = format!(
        r#"<w:tr><w:trPr><w:trHeight w:val="800"/></w:trPr>{}{}</w:tr>"#,
        cell("", &lines),
        cell(
            r#"<w:vAlign w:val="bottom"/>"#,
            &lines.replace("line", "side")
        )
    );
    let settings = settings(15, "");
    let body = filled(13)
        + &formatted(
            r#"<w:spacing w:before="160" w:line="20" w:lineRule="exact"/>"#,
            "",
        )
        + &two_columns("", &row);
    let pages = arial_pages(&body, &[("word/settings.xml", settings.as_bytes())]);
    assert_eq!(pages.len(), 2);
    // Three of the four lines fit, in 40 points.
    let (line, side) = (position(&pages[0], "line 2"), position(&pages[0], "side 2"));
    assert!(side.1 - line.1 > 3.0, "{line:?} {side:?}");
    // The rest stands at the top on both sides.
    let (line, side) = (position(&pages[1], "line 3"), position(&pages[1], "side 3"));
    assert!(close(line.1, side.1), "{line:?} {side:?}");
}

#[test]
fn a_cell_leaves_out_the_space_after_its_last_paragraph_beside_its_style() {
    let step = |more: &str| {
        let text = formatted(&format!(r#"<w:spacing w:after="200"/>{more}"#), "one");
        let row = format!("<w:tr>{}</w:tr>", cell("", &text));
        let body = two_columns("", &(row.clone() + &row.replace("one", "two")));
        let svg = arial_pages(&body, &[]).remove(0);
        position(&svg, "two").1 - position(&svg, "one").1
    };
    let (plain, left_out) = (step(""), step("<w:contextualSpacing/>"));
    assert!(close(plain - left_out, 10.0), "{plain} {left_out}");
}

#[test]
fn the_edge_of_a_box_takes_room_before_a_space_too() {
    // Each box is 4 points wider than its text, and a space follows it.
    let boxed = r#"<w:r><w:rPr><w:bdr w:val="single" w:sz="16" w:space="0"/></w:rPr><w:t>boxed</w:t></w:r><w:r><w:t xml:space="preserve"> text </w:t></w:r>"#;
    let wraps = |runs: &str, right: u32| {
        let body = format!(
            r#"<w:p><w:pPr><w:ind w:right="{right}"/></w:pPr>{}<w:r><w:t>end</w:t></w:r></w:p>"#,
            runs.repeat(4)
        );
        arial_pages(&body, &[])[0].contains(">end<")
    };
    let plain = boxed.replace(r#"<w:bdr w:val="single" w:sz="16" w:space="0"/>"#, "");
    // The text is 212 points wide, and 16 more with its boxes.
    let right = (300 - 224) * 20;
    assert!(!wraps(&plain, right) && wraps(boxed, right));
}

#[test]
fn a_table_in_a_footer_starts_below_the_frame_before_it() {
    let frame = r#"<w:p><w:pPr><w:framePr w:wrap="around" w:vAnchor="text" w:hAnchor="margin" w:xAlign="right" w:y="1"/></w:pPr></w:p>"#;
    let wide = cell("", &paragraph("right")).replace("2000", "4000");
    let row = format!("<w:tr>{}{wide}</w:tr>", cell("", &paragraph("foot")));
    let table = two_columns("", &row)
        .replace(r#"w:w="5000""#, r#"w:w="6000""#)
        .replace(r#"w:w="3000""#, r#"w:w="4000""#);
    let lines = |before: &str| {
        let footer = format!(r#"<w:ftr xmlns:w="w">{before}{table}<w:p/></w:ftr>"#);
        let styles = arial("<w:pPrDefault/>", "");
        let pages = pages_with(
            &filled(20),
            r#"<w:footerReference w:type="default" r:id="footer"/><w:pgMar w:top="1000" w:right="1000" w:bottom="200" w:left="1000" w:header="200" w:footer="1000"/>"#,
            &[
                ("word/styles.xml", styles.as_bytes()),
                ("word/footer.xml", footer.as_bytes()),
            ],
        );
        pages[0].matches(">fill ").count()
    };
    // The frame is a line high, which the body goes without.
    assert_eq!(lines("") - lines(frame), 1);
}

#[test]
fn letters_are_kerned_where_word_split_a_run_for_itself() {
    let run = |more: &str, text: &str| {
        format!(r#"<w:r><w:rPr><w:kern w:val="2"/>{more}</w:rPr><w:t>{text}</w:t></w:r>"#)
    };
    let width = |runs: &str| {
        let body = format!(
            r#"<w:p>{runs}<w:r><w:drawing><wp:inline><wp:extent cx="127000" cy="127000"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId2"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#
        );
        let svg = arial_pages(&body, &[("word/media/image1.png", &png())]).remove(0);
        let image = &svg[svg.find("<image ").unwrap()..];
        attribute(image, "x").unwrap().parse::<f64>().unwrap() - 50.0
    };
    let whole = width(&run("", "AVA"));
    // Arial sets A and V closer, by 0.074 of the size.
    assert!(close(whole, 20.01 - 1.48), "{whole}");
    assert!(close(width(&(run("", "AV") + &run("", "A"))), whole));
    // Another colour makes it another run.
    let apart = width(&(run("", "AV") + &run(r#"<w:color w:val="FF0000"/>"#, "A")));
    assert!(close(apart, 20.01 - 0.74), "{apart}");
}

/// A red shape 100 by 50 points, `place` points below the paragraph that it
/// hangs on, with `wrap` around it.
fn shape_below(place: u32, wrap: &str) -> String {
    let place = place * 12700;
    format!(
        r#"<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" relativeHeight="1" behindDoc="0"><wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>{place}</wp:posOffset></wp:positionV><wp:extent cx="1270000" cy="635000"/>{wrap}<a:graphic><a:graphicData><wps:wsp><wps:spPr><a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></wps:spPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#
    )
}

/// The pages of `body` in Arial under `header`.
fn headed_pages(body: &str, header: &str, styles: &str) -> Vec<String> {
    let styles = arial("<w:pPrDefault/>", styles);
    let header =
        format!(r#"<w:hdr xmlns:w="w" xmlns:wp="wp" xmlns:a="a" xmlns:wps="wps">{header}</w:hdr>"#);
    pages_with(
        body,
        r#"<w:headerReference w:type="default" r:id="header"/>"#,
        &[
            ("word/styles.xml", styles.as_bytes()),
            ("word/header.xml", header.as_bytes()),
        ],
    )
}

#[test]
fn a_first_row_that_hides_its_marks_is_empty_where_its_cells_stand_apart() {
    let height = |spacing: &str| {
        let empty = "<w:tr>".to_owned() + &cell("<w:hideMark/>", "<w:p/>").repeat(2) + "</w:tr>";
        let text = "<w:tr>".to_owned() + &cell("", &paragraph("in")).repeat(2) + "</w:tr>";
        let table = two_columns(spacing, &(empty + &text));
        let svg = arial_pages(&(table + &paragraph("after")), &[]).remove(0);
        position(&svg, "in").1
    };
    let apart = r#"<w:tblCellSpacing w:w="0" w:type="dxa"/>"#;
    let wider = r#"<w:tblCellSpacing w:w="15" w:type="dxa"/>"#;
    assert!(
        height(apart) > height(wider),
        "{} {}",
        height(apart),
        height(wider)
    );
}

#[test]
fn text_goes_round_what_floats_in_a_header_and_a_header_past_the_page_before() {
    let square = r#"<wp:wrapSquare wrapText="bothSides"/>"#;
    let header = format!("<w:p>{}</w:p>", shape_below(45, square));
    let pages = headed_pages(&paragraph("text"), &header, "");
    // The shape stands from 55 to 105 points.
    assert!(close(position(&pages[0], "text").0, 150.0), "{}", pages[0]);

    // One in the text leaves the header of the next page alone.
    let body = format!("<w:p>{}</w:p>{BREAK}", shape_below(0, square)) + &paragraph("text");
    let pages = headed_pages(&body, &paragraph("head"), "");
    assert!(close(position(&pages[1], "head").0, 50.0), "{}", pages[1]);
    assert!(close(position(&pages[1], "text").0, 50.0), "{}", pages[1]);
}

#[test]
fn a_font_that_is_missing_is_as_high_as_the_one_shown_for_it() {
    let step = |description: &str| {
        let fonts = format!(
            r#"<w:fonts xmlns:w="w"><w:font w:name="Nowhere Sans">{description}</w:font></w:fonts>"#
        );
        let line = |text: &str| {
            format!(
                r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="Nowhere Sans" w:hAnsi="Nowhere Sans"/></w:rPr><w:t>{text}</w:t></w:r></w:p>"#
            )
        };
        let body = line("one") + &line("two");
        let pages = arial_pages(&body, &[("word/fontTable.xml", fonts.as_bytes())]);
        position(&pages[0], "two").1 - position(&pages[0], "one").1
    };
    // Calibri stands in for a font that the file describes.
    let described = step(r#"<w:panose1 w:val="020B0604020202020204"/>"#);
    assert!(close(described, 12.21), "{described}");
    let (unknown, printer) = (
        step(""),
        step(r#"<w:panose1 w:val="020B0604020202020204"/><w:notTrueType/>"#),
    );
    assert!(
        close(unknown, 11.5) && close(printer, 11.5),
        "{unknown} {printer}"
    );
}

#[test]
fn half_the_line_at_its_edge_moves_a_table_into_the_page() {
    let start = |mode: u32, width: &str| {
        let row = format!(
            "<w:tr>{}{}</w:tr>",
            cell("", &paragraph("in")),
            cell("", &paragraph("next"))
        );
        let table = two_columns("", &row).replace(
            r#"<w:left w:val="single" w:sz="8"/>"#,
            r#"<w:left w:val="single" w:sz="48"/>"#,
        );
        let table = table.replace(r#"w:w="5000" w:type="dxa""#, width);
        let settings = settings(mode, "");
        let extra: [(&str, &[u8]); 1] = [("word/settings.xml", settings.as_bytes())];
        let svg = arial_pages(&table, &extra).remove(0);
        (position(&svg, "in").0, position(&svg, "next").0)
    };
    let points = r#"w:w="5000" w:type="dxa""#;
    let (old, new) = (start(14, points), start(15, points));
    assert!(
        close(new.0 - old.0, 3.0) && close(new.1 - old.1, 3.0),
        "{old:?} {new:?}"
    );
    // A table over the whole width ends as far inside of the other margin.
    let whole = r#"w:w="5000" w:type="pct""#;
    let (old, new) = (start(14, whole), start(15, whole));
    assert!(
        close(new.0 - old.0, 3.0) && new.1 - old.1 < 1.0,
        "{old:?} {new:?}"
    );
}

#[test]
fn what_a_shadow_adds_to_a_shape_keeps_text_away() {
    let place = |wrap: &str| {
        let body = format!("<w:p>{}</w:p>", shape_below(0, wrap)) + &paragraph("text");
        position(&arial_pages(&body, &[])[0], "text")
    };
    let shadow = r#"<wp:effectExtent l="0" t="0" r="127000" b="254000"/>"#;
    let square = r#"<wp:wrapSquare wrapText="bothSides"/>"#;
    let beside = place(&format!("{shadow}{square}")).0 - place(square).0;
    assert!(close(beside, 10.0), "{beside}");
    let over = "<wp:wrapTopAndBottom/>";
    let below = place(&format!("{shadow}{over}")).1 - place(over).1;
    assert!(close(below, 20.0), "{below}");
    // Where the text follows the shape, the shape alone counts.
    let tight = r#"<wp:wrapTight wrapText="bothSides"/>"#;
    assert_eq!(place(&format!("{shadow}{tight}")), place(tight));
}

#[test]
fn a_tab_to_the_centre_does_not_make_its_line_taller() {
    let step = |tab: &str| {
        let body = format!(
            r#"<w:p><w:r><w:rPr><w:sz w:val="60"/></w:rPr>{tab}</w:r><w:r><w:t>one</w:t></w:r></w:p>"#
        ) + &paragraph("two");
        let svg = arial_pages(&body, &[]).remove(0);
        position(&svg, "two").1 - position(&svg, "one").1
    };
    let centre = r#"<w:ptab w:relativeTo="margin" w:alignment="center" w:leader="none"/>"#;
    assert!(close(step(centre), ARIAL_LINE), "{}", step(centre));
}

#[test]
fn a_page_break_before_the_end_of_a_section_leaves_no_page_with_a_header_alone() {
    let section = |text: &str| {
        format!(
            r#"{text}<w:p><w:pPr><w:sectPr><w:headerReference w:type="default" r:id="header"/>{PAGE}</w:sectPr></w:pPr></w:p>"#
        )
    };
    let count = |body: &str| headed_pages(body, &paragraph("head"), "").len();
    let text = paragraph("one");
    assert_eq!(
        count(&(section(&(text.clone() + BREAK)) + &paragraph("two"))),
        2
    );
    // A section of nothing else has its page.
    assert_eq!(
        count(&(section(&text) + &section("") + &paragraph("two"))),
        3
    );
}

#[test]
fn a_header_takes_the_end_of_the_heading_along() {
    let styles = r#"<w:style w:type="character" w:styleId="N"><w:name w:val="Name"/></w:style>"#;
    let header = format!(
        "<w:p>{}</w:p>{}",
        field(r#"STYLEREF "Name""#, "Stale"),
        paragraph("under")
    );
    let place = |mark: &str| {
        let body = format!(
            r#"<w:p><w:pPr><w:rPr>{mark}</w:rPr></w:pPr><w:r><w:rPr><w:rStyle w:val="N"/></w:rPr><w:t>Part&#xA0;1</w:t></w:r></w:p>"#
        );
        let svg = headed_pages(&body, &header, styles).remove(0);
        // Its spaces break lines there.
        assert!(svg.contains(">Part 1</tspan>"), "{svg}");
        position(&svg, "under").1
    };
    let more = place(r#"<w:rStyle w:val="N"/>"#) - place("");
    assert!(close(more, ARIAL_LINE), "{more}");
}

#[test]
fn an_empty_part_of_a_table_style_does_not_hide_the_styles_after_it() {
    let more = r#"<w:style w:type="table" w:styleId="T"><w:name w:val="T"/><w:tblStylePr w:type="firstRow"/></w:style><w:style w:type="paragraph" w:styleId="Big"><w:name w:val="Big"/><w:rPr><w:sz w:val="40"/></w:rPr></w:style>"#;
    let styles = arial("<w:pPrDefault/>", more);
    let big = |text: &str| formatted(r#"<w:pStyle w:val="Big"/>"#, text);
    let body = big("one") + &big("two");
    let pages = pages_with(&body, "", &[("word/styles.xml", styles.as_bytes())]);
    let step = position(&pages[0], "two").1 - position(&pages[0], "one").1;
    assert!(close(step, 2.0 * ARIAL_LINE), "{step}");
}

#[test]
fn the_text_of_a_table_counts_as_the_next_paragraph_of_the_same_style() {
    let place = |properties: &str| {
        let spaced = format!(r#"<w:spacing w:after="400"/>{properties}"#);
        let row = format!(
            "<w:tr>{}{}</w:tr>",
            cell("", &paragraph("in")),
            cell("", &paragraph("next"))
        );
        let body = formatted(&spaced, "before") + &two_columns("", &row);
        position(&arial_pages(&body, &[])[0], "in").1
    };
    let closer = place("") - place("<w:contextualSpacing/>");
    assert!(close(closer, 20.0), "{closer}");
}

#[test]
fn space_left_out_between_paragraphs_of_a_style_still_counts_for_the_next() {
    let step = |before: u32| {
        let upper = r#"<w:spacing w:after="400"/><w:contextualSpacing/>"#;
        let lower = format!(r#"<w:spacing w:before="{before}"/>"#);
        let body = formatted(upper, "one") + &formatted(&lower, "two");
        let svg = arial_pages(&body, &[]).remove(0);
        position(&svg, "two").1 - position(&svg, "one").1
    };
    assert!(close(step(0), ARIAL_LINE), "{}", step(0));
    assert!(close(step(300), ARIAL_LINE), "{}", step(300));
    assert!(close(step(500), ARIAL_LINE + 5.0), "{}", step(500));
}

#[test]
fn a_row_moves_on_where_the_line_under_it_does_not_fit() {
    let rows = |thick: u32| {
        // 160 points of text leave 40 for the row.
        let lead = r#"<w:p><w:pPr><w:spacing w:line="3200" w:lineRule="exact"/></w:pPr></w:p>"#;
        let text = formatted(r#"<w:spacing w:line="760" w:lineRule="exact"/>"#, "in");
        let row = format!("<w:tr>{}{}</w:tr>", cell("", &text), cell("", "<w:p/>"));
        let table = two_columns("", &row).replace(
            r#"<w:bottom w:val="single" w:sz="8"/>"#,
            &format!(r#"<w:bottom w:val="single" w:sz="{thick}"/>"#),
        );
        arial_pages(&(lead.to_owned() + &table), &[]).len()
    };
    assert_eq!((rows(4), rows(16)), (1, 2));
}

#[test]
fn a_long_row_of_paragraphs_stays_with_the_one_after_it() {
    let body = filled(5)
        + &(0..12)
            .map(|line| formatted("<w:keepNext/><w:keepLines/>", &format!("kept {line}")))
            .collect::<String>()
        + &paragraph("last");
    let pages = arial_pages(&body, &[]);
    assert!(!pages[0].contains(">kept") && pages[1].contains(">last<"));
}

#[test]
fn a_thin_space_does_not_break_a_line() {
    let body = paragraph(&format!("{} one&#x2009;two", "word ".repeat(11).trim()));
    let narrow = body.replace("<w:p>", r#"<w:p><w:pPr><w:ind w:right="100"/></w:pPr>"#);
    let svg = arial_pages(&narrow, &[]).remove(0);
    assert!(svg.contains(">one\u{2009}two<"), "{svg}");
}

#[test]
fn a_table_above_its_paragraph_keeps_its_distance_on_the_next_page() {
    // The table stands 30 points above its paragraph and does not fit.
    let table = |up: i32| {
        let position = format!(
            r#"<w:tblpPr w:vertAnchor="text" w:horzAnchor="margin" w:tblpX="1" w:tblpY="{up}"/>"#
        );
        let row = format!(
            r#"<w:tr><w:trPr><w:cantSplit/><w:trHeight w:val="1600"/></w:trPr>{}{}</w:tr>"#,
            cell("", &paragraph("in")),
            cell("", "<w:p/>")
        );
        let body = filled(13) + &two_columns(&position, &row) + &paragraph("anchor");
        let pages = arial_pages(&body, &[]);
        position_on(&pages, "in")
    };
    let (page, at) = table(1);
    let (higher_page, higher) = table(-200);
    assert_eq!((page, higher_page), (1, 1));
    assert!(close(at - higher, 10.0), "{at} {higher}");
}

/// The page that holds a text, and how far down it stands.
fn position_on(pages: &[String], text: &str) -> (usize, f64) {
    let page = pages
        .iter()
        .position(|page| page.contains(&format!(">{text}</tspan>")))
        .unwrap();
    (page, position(&pages[page], text).1)
}

/// A paragraph that holds a picture, `down` points below its start and
/// `width` by 50 points in size, with the text beside it as `wrap` says.
fn beside(width: u32, down: u32, wrap: &str, text: &str) -> String {
    format!(
        r#"<w:p><w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" relativeHeight="1" behindDoc="0"><wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>{}</wp:posOffset></wp:positionV><wp:extent cx="{}" cy="635000"/>{wrap}<a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r><w:r><w:t>{text}</w:t></w:r></w:p>"#,
        down * 12_700,
        width * 12_700
    )
}

/// A tight wrap along an outline with the given corners.
fn outlined(corners: &[(u32, u32)]) -> String {
    let corners = corners
        .iter()
        .map(|(x, y)| format!(r#"<wp:lineTo x="{x}" y="{y}"/>"#))
        .collect::<String>();
    format!(
        r#"<wp:wrapTight wrapText="bothSides"><wp:wrapPolygon edited="0"><wp:start x="0" y="0"/>{corners}</wp:wrapPolygon></wp:wrapTight>"#
    )
}

#[test]
fn text_follows_the_outline_of_a_tightly_wrapped_picture() {
    // A triangle whose right edge runs from the whole width to nothing.
    let slope = outlined(&[(21_600, 0), (0, 21_600)]);
    let words = (0..24)
        .map(|word| format!("w{word:02} "))
        .collect::<String>();
    let svg = arial_pages(&beside(200, 0, &slope, words.trim()), &[]).remove(0);
    let starts = svg
        .split("<text ")
        .filter(|element| element.contains(">w"))
        .filter_map(|element| attribute(&format!(" {element}"), "x")?.parse::<f64>().ok())
        .collect::<Vec<_>>();
    assert!(starts.len() >= 2, "{starts:?}");
    assert!(starts[0] > 240.0 && starts[0] < 251.0, "{starts:?}");
    // 11.5 of 50 points further down, the edge is as much of 200 to the left.
    assert!(close(starts[0] - starts[1], 46.0), "{starts:?}");
}

#[test]
fn text_steps_past_an_outline_line_by_line() {
    let whole = [(0, 21_600), (21_600, 21_600), (21_600, 0)];
    let place = |wrap: &str| {
        let body = beside(300, 20, wrap, "anchor") + &paragraph("after");
        let svg = arial_pages(&body, &[]).remove(0);
        position(&svg, "after").1 - position(&svg, "anchor").1
    };
    // The picture ends 70 points down. Past a square one the text goes on
    // right there, past an outline after as many whole lines as it takes.
    let square = place(r#"<wp:wrapSquare wrapText="bothSides"/>"#);
    assert!(close(square, 70.0), "{square}");
    let outline = place(&outlined(&whole));
    assert!(close(outline, 7.0 * ARIAL_LINE), "{outline}");
}

#[test]
fn a_drawing_over_the_text_can_run_off_the_page() {
    let text = formatted(r#"<w:spacing w:line="3600" w:lineRule="exact"/>"#, "lead");
    let drawing =
        text_box("", r#"wrap="square""#, &paragraph("boxed")).replace("508000", "1524000");
    let svg = arial_pages(&(text + &drawing), &[]).remove(0);
    // 50 + 180 + 20 down, though 120 points do not fit there.
    let (_, y) = position(&svg, "boxed");
    assert!((250.0..262.0).contains(&y), "{y}");
}

#[test]
fn a_right_tab_stop_holds_in_a_justified_line() {
    let line = |align: &str| {
        let properties = format!(
            r#"<w:tabs><w:tab w:val="center" w:pos="2000"/><w:tab w:val="right" w:pos="5000"/></w:tabs>{align}"#
        );
        let body = format!(
            r#"<w:p><w:pPr>{properties}</w:pPr><w:r><w:rPr><w:spacing w:val="-3"/></w:rPr><w:tab/><w:tab/><w:t>two words</w:t></w:r></w:p>"#
        );
        let svg = arial_pages(&body, &[]).remove(0);
        let at = svg.find("two words").unwrap();
        svg[svg[..at].rfind("<text ").unwrap()..at].to_owned()
    };
    assert_eq!(line(r#"<w:jc w:val="both"/>"#), line(""));
}

#[test]
fn spaces_before_the_next_tab_stand_past_a_right_tab_stop() {
    let place = |text: &str| {
        let body = format!(
            r#"<w:p><w:pPr><w:tabs><w:tab w:val="right" w:pos="1000"/><w:tab w:val="left" w:pos="1400"/></w:tabs></w:pPr><w:r><w:tab/><w:t xml:space="preserve">{text}</w:t><w:tab/><w:t>item</w:t></w:r></w:p>"#
        );
        let svg = arial_pages(&body, &[]).remove(0);
        (
            svg.clone(),
            position(&svg, text).0,
            position(&svg, "item").0,
        )
    };
    let (_, plain, item) = place("(a)");
    let (svg, spaced, same) = place("(a) ");
    // The text ends at the stop, so the space ends 2.78 points past it.
    assert!(close(spaced - plain, 2.78), "{svg}");
    assert!(close(item, same), "{svg}");
}

#[test]
fn a_text_box_knows_no_frames() {
    let framed = formatted(
        r#"<w:framePr w:hSpace="187" w:wrap="notBeside" w:vAnchor="text" w:hAnchor="page" w:x="546" w:y="141"/>"#,
        "framed",
    );
    let place = |content: &str| {
        let body = text_box("", r#"wrap="square""#, content);
        position(&arial_pages(&body, &[])[0], "framed")
    };
    assert_eq!(place(&framed), place(&paragraph("framed")));
}

#[test]
fn a_style_taken_off_the_list_below_it_loses_the_indents_too() {
    let numbering: &[u8] = br#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
    let more = r#"<w:style w:type="paragraph" w:styleId="Item"><w:name w:val="Item"/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr><w:ind w:left="1000" w:hanging="400"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Note"><w:name w:val="Note"/><w:basedOn w:val="Item"/><w:pPr><w:numPr><w:numId w:val="0"/></w:numPr><w:ind w:left="600"/></w:pPr></w:style>"#;
    let styles = arial("<w:pPrDefault/>", more);
    let body = formatted(r#"<w:pStyle w:val="Note"/>"#, "note");
    let pages = pages_with(
        &body,
        "",
        &[
            ("word/styles.xml", styles.as_bytes()),
            ("word/numbering.xml", numbering),
        ],
    );
    // 30 points in, and no first line that hangs out.
    let (x, _) = position(&pages[0], "note");
    assert!(close(x, 80.0), "{x}");
}

/// A line with a shape of 60 by 20 points between two words, raised by
/// `position` half points and turned by `turn` degrees.
fn line_with_shape(position: i32, turn: i32) -> String {
    format!(
        r#"<w:p><w:r><w:t xml:space="preserve">before </w:t></w:r><w:r><w:rPr><w:position w:val="{position}"/></w:rPr><w:drawing><wp:inline><wp:extent cx="762000" cy="254000"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:spPr><a:xfrm rot="{}"><a:off x="0" y="0"/><a:ext cx="762000" cy="254000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="AA5500"/></a:solidFill></wps:spPr><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r><w:r><w:t>after</w:t></w:r></w:p>"#,
        turn * 60_000
    )
}

#[test]
fn a_raised_or_lowered_picture_moves_and_its_line_grows_with_it() {
    let places = |position: i32| {
        let body = line_with_shape(position, 0) + &paragraph("next");
        let svg = arial_pages(&body, &[]).remove(0);
        (position_of(&svg, "after"), position_of(&svg, "next"))
    };
    let (plain, next) = places(0);
    assert!(close(plain, 50.0 + 20.0), "{plain}");
    // Raised by 5 points, it needs as much more room over the line.
    let (raised, after) = places(10);
    assert!(close(raised, plain + 5.0) && close(after, next + 5.0));
    // Lowered by 8, less over the line and 8 points under it, where the text
    // reached 2.1.
    let (lowered, after) = places(-16);
    assert!(close(lowered, plain - 8.0), "{lowered}");
    assert!(close(after, next - 2.12), "{after} {next}");
}

#[test]
fn a_picture_on_its_side_takes_the_room_it_needs() {
    let places = |turn: i32, mode: u32| {
        let svg = arial_pages(
            &line_with_shape(0, turn),
            &[("word/settings.xml", settings(mode, "").as_bytes())],
        )
        .remove(0);
        let (x, _) = position(&svg, "after");
        (x, position_of(&svg, "after"))
    };
    let (x, y) = places(0, 15);
    let (turned_x, turned_y) = places(90, 15);
    assert!(close(turned_x, x - 40.0) && close(turned_y, y + 40.0));
    // Up to Word 2010, the room stayed that of the picture upright.
    assert_eq!(places(90, 14), (x, y));
}

/// How far down a text stands.
fn position_of(svg: &str, text: &str) -> f64 {
    position(svg, text).1
}

/// The element that holds `text`, up to it.
fn start_of<'a>(svg: &'a str, text: &str) -> &'a str {
    let at = svg.find(text).unwrap_or_else(|| panic!("no {text}: {svg}"));
    &svg[svg[..at].rfind("<text ").unwrap()..at]
}

#[test]
fn a_right_to_left_paragraph_is_indented_from_the_right() {
    let numbering = "<w:numbering xmlns:w=\"w\"><w:abstractNum w:abstractNumId=\"1\"><w:lvl w:ilvl=\"0\"><w:start w:val=\"1\"/><w:numFmt w:val=\"bullet\"/><w:lvlText w:val=\"•\"/><w:pPr><w:ind w:left=\"720\" w:hanging=\"360\"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId=\"1\"><w:abstractNumId w:val=\"1\"/></w:num></w:numbering>";
    let body = formatted(r#"<w:bidi/><w:ind w:left="400" w:right="1000"/>"#, "نص")
        + &formatted(
            r#"<w:bidi/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#,
            "بند",
        );
    let svg = arial_pages(&body, &[("word/numbering.xml", numbering.as_bytes())]).remove(0);
    let end = |text: &str| {
        let element = start_of(&svg, text);
        assert_eq!(attribute(element, "text-anchor").as_deref(), Some("end"));
        attribute(element, "x").unwrap().parse::<f64>().unwrap()
    };
    // The text ends at the right margin, at 350.
    assert!(close(end("نص"), 330.0), "{svg}");
    assert!(close(end("•"), 332.0), "{svg}");
    assert!(close(end("بند"), 314.0), "{svg}");
}

#[test]
fn joined_letters_stay_together_in_a_justified_line() {
    let words = "كلمة\u{a0}أخرى ".repeat(12);
    let body = formatted(r#"<w:bidi/><w:jc w:val="both"/>"#, words.trim_end());
    let svg = arial_pages(&body, &[]).remove(0);
    let element = start_of(&svg, "كلمة");
    assert_eq!(attribute(element, "x").as_deref(), Some("350"), "{svg}");
    assert!(svg.contains("word-spacing="), "{svg}");
}

#[test]
fn an_empty_right_to_left_line_has_the_size_of_its_script() {
    let gap = |bidi: &str| {
        let empty = format!(
            r#"<w:p><w:pPr>{bidi}<w:rPr><w:sz w:val="20"/><w:szCs w:val="40"/></w:rPr></w:pPr></w:p>"#
        );
        let svg = arial_pages(&(paragraph("one") + &empty + &paragraph("two")), &[]).remove(0);
        position_of(&svg, "two") - position_of(&svg, "one")
    };
    // Arial's line is 1.15 times its size high.
    assert!(close(gap("<w:bidi/>") - gap(""), 11.5));
}

#[test]
fn a_tab_passes_a_right_stop_where_the_hanging_indent_ends() {
    let place = |stop: &str| {
        let body = format!(
            r#"<w:p><w:pPr><w:tabs>{stop}</w:tabs><w:ind w:left="540" w:hanging="360"/></w:pPr><w:r><w:t>1</w:t><w:tab/><w:t>item</w:t></w:r></w:p>"#
        );
        position(&arial_pages(&body, &[])[0], "item").0
    };
    let x = place(r#"<w:tab w:val="right" w:pos="540"/>"#);
    assert!(close(x, 77.0) && close(x, place("")), "{x}");
}

#[test]
fn striped_shading_is_drawn_as_stripes() {
    let table = |pattern: &str| {
        let body = format!(
            r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:shd w:val="{pattern}" w:color="auto" w:fill="auto"/></w:tcPr><w:p/></w:tc></w:tr></w:tbl><w:p/>"#
        );
        pages(&body).remove(0)
    };
    let svg = table("thinDiagStripe");
    // Eight dots of a quarter of a point, two of them black, which rise to
    // the right.
    let pattern = &svg[svg.find("<pattern ").expect(&svg)..];
    assert_eq!(attribute(pattern, "width").as_deref(), Some("2"));
    assert!(pattern.contains("M1.5 0H2v.25h-.5Zm-.25.25h.5"));
    assert!(svg.contains(r#"fill="url(#docx-hatch-"#), "{svg}");
    assert!(!table("clear").contains("<pattern "));
}

#[test]
fn a_camera_turns_a_picture_the_other_way_round() {
    let turned = |view: &str| {
        let body = format!(
            r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="1016000" cy="254000"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId2"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm{view}</pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#
        );
        let svg = pages_with(&body, "", &[("word/media/image1.png", &png())]).remove(0);
        let at = svg.find("<image ").unwrap();
        attribute(&svg[at..], "transform")
    };
    let size = r#"<a:off x="0" y="0"/><a:ext cx="1016000" cy="254000"/></a:xfrm><a:prstGeom prst="rect"/>"#;
    let camera = |angle: i32| {
        format!(
            r#">{size}<a:scene3d><a:camera prst="orthographicFront"><a:rot lat="0" lon="0" rev="{angle}"/></a:camera></a:scene3d>"#
        )
    };
    assert_eq!(
        turned(&camera(5_400_000)),
        turned(&format!(r#" rot="16200000">{size}"#))
    );
    assert_ne!(turned(&camera(5_400_000)), turned(&camera(0)));
}

#[test]
fn a_line_at_least_nothing_high_keeps_off_the_grid() {
    let gap = |line: u32| {
        let spacing = format!(r#"<w:spacing w:line="{line}" w:lineRule="atLeast"/>"#);
        let body = formatted(&spacing, "一行目") + &formatted(&spacing, "二行目");
        let pages = pages_with(
            &body,
            r#"<w:docGrid w:type="lines" w:linePitch="360"/>"#,
            &[],
        );
        position_of(&pages[0], "二行目") - position_of(&pages[0], "一行目")
    };
    assert!(close(gap(0), 13.0), "{}", gap(0));
    assert!(close(gap(1), 18.0), "{}", gap(1));
}

#[test]
fn a_line_above_a_floating_table_needs_no_room_for_its_line_spacing() {
    let place = |down: u32| {
        let table = format!(
            r#"<w:tbl><w:tblPr><w:tblpPr w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="{down}"/><w:tblW w:w="6000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr><w:tblGrid><w:gridCol w:w="6000"/></w:tblGrid><w:tr><w:trPr><w:trHeight w:val="1000"/></w:trPr><w:tc><w:p/></w:tc></w:tr></w:tbl>"#
        );
        let line = formatted(r#"<w:spacing w:line="480" w:lineRule="auto"/>"#, "above");
        position_of(&arial_pages(&(table + &line), &[])[0], "above")
    };
    // The text is 11.5 points high, and its line twice that.
    assert!(place(300) < 65.0, "{}", place(300));
    assert!(place(200) > 110.0, "{}", place(200));
}

#[test]
fn a_chinese_font_that_windows_has_no_more_is_as_high_as_what_word_shows_for_it() {
    let gap = |fonts: &str| {
        let run = r#"<w:rPr><w:rFonts w:eastAsia="仿宋_GB2312"/></w:rPr>"#;
        let line = |text: &str| format!("<w:p><w:r>{run}<w:t>{text}</w:t></w:r></w:p>");
        let table = format!(r#"<w:fonts xmlns:w="w">{fonts}</w:fonts>"#);
        let svg = arial_pages(
            &(line("第一") + &line("第二")),
            &[("word/fontTable.xml", table.as_bytes())],
        )
        .remove(0);
        position_of(&svg, "第二") - position_of(&svg, "第一")
    };
    // SimSun where the document tells nothing of the font, or else Microsoft
    // YaHei or the font that it names beside it.
    assert!(close(gap(""), 13.0), "{}", gap(""));
    let listed = r#"<w:font w:name="仿宋_GB2312"><w:charset w:val="86"/><w:family w:val="modern"/></w:font>"#;
    assert!(close(gap(listed), 17.16), "{}", gap(listed));
    let other = r#"<w:font w:name="仿宋_GB2312"><w:altName w:val="仿宋"/></w:font>"#;
    assert!(close(gap(other), 13.0), "{}", gap(other));
}

#[test]
fn a_floating_table_without_a_vertical_anchor_stands_at_the_margin() {
    let table = r#"<w:tbl><w:tblPr><w:tblpPr w:horzAnchor="margin" w:tblpY="2000"/><w:tblW w:w="2000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
    let place = |lines: usize| {
        let body = paragraph("line").repeat(lines) + table + &paragraph("after");
        position_of(&arial_pages(&body, &[])[0], "cell")
    };
    // 100 points below the margin, whatever stands before the table.
    assert!(place(1) > 150.0, "{}", place(1));
    assert!(close(place(1), place(3)));
}

#[test]
fn a_paragraph_can_leave_the_frame_of_its_style() {
    let framed = r#"<w:style w:type="paragraph" w:styleId="Framed"><w:name w:val="Framed"/><w:pPr><w:framePr w:w="3000" w:h="400" w:wrap="auto" w:vAnchor="page" w:hAnchor="page" w:x="2000" w:y="4000"/></w:pPr></w:style>"#;
    let styles = arial("<w:pPrDefault/>", framed);
    let place = |more: &str| {
        let body = formatted(&format!(r#"<w:pStyle w:val="Framed"/>{more}"#), "text");
        position(
            &pages_with(&body, "", &[("word/styles.xml", styles.as_bytes())])[0],
            "text",
        )
    };
    let (x, y) = place("");
    assert!(close(x, 100.0) && y > 200.0, "{x} {y}");
    let (x, y) = place(
        r#"<w:framePr w:w="0" w:hRule="auto" w:wrap="auto" w:vAnchor="margin" w:hAnchor="text" w:xAlign="left" w:yAlign="inline"/>"#,
    );
    assert!(close(x, 50.0) && y < 65.0, "{x} {y}");
}

#[test]
fn text_goes_round_an_object_that_hangs_on_a_later_paragraph() {
    let picture = |from: &str| {
        format!(
            r#"<w:p><w:r><w:drawing><wp:anchor simplePos="0" behindDoc="0"><wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="{from}"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="1270000" cy="508000"/><wp:wrapTopAndBottom/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId2"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r><w:r><w:t>anchor</w:t></w:r></w:p>"#
        )
    };
    let places = |from: &str| {
        let body = paragraph("first") + &paragraph("second") + &picture(from);
        let svg = arial_pages(&body, &[("word/media/image1.png", &png())]).remove(0);
        ["first", "second", "anchor"].map(|text| position_of(&svg, text))
    };
    let [first, second, anchor] = places("paragraph");
    // The picture is 40 points high and stands at the top of the page.
    let [moved, second_moved, anchor_moved] = places("margin");
    assert!(close(moved, first + 40.0), "{first} {moved}");
    assert!(close(second_moved, second + 40.0));
    assert!(close(anchor_moved, anchor), "{anchor} {anchor_moved}");
}

#[test]
fn a_picture_wider_than_its_room_starts_at_the_left() {
    let left = |width: u32| {
        let body = format!(
            r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:drawing><wp:inline><wp:extent cx="{}" cy="254000"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId2"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#,
            width * 12_700
        );
        let svg = pages_with(&body, "", &[("word/media/image1.png", &png())]).remove(0);
        let at = svg.find("<image ").unwrap();
        attribute(&svg[at..], "x").unwrap().parse::<f64>().unwrap()
    };
    // The text is 300 points wide.
    assert!(close(left(200), 100.0), "{}", left(200));
    assert!(close(left(340), 50.0), "{}", left(340));
}

#[test]
fn a_word_that_finds_no_room_beside_an_object_goes_below_it() {
    let place = |text: &str| {
        let body = format!(
            r#"<w:p><w:r><w:drawing><wp:anchor simplePos="0" behindDoc="0"><wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="2540000" cy="508000"/><wp:wrapSquare wrapText="bothSides"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId2"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r><w:r><w:t>{text}</w:t></w:r></w:p>"#
        );
        let svg = arial_pages(&body, &[("word/media/image1.png", &png())]).remove(0);
        position(&svg, text)
    };
    // The picture is 200 points wide and 40 high.
    let (x, y) = place("short");
    assert!(close(x, 250.0) && y < 65.0, "{x} {y}");
    let (x, y) = place(&"long".repeat(8));
    assert!(close(x, 50.0) && y > 90.0, "{x} {y}");
}

#[test]
fn proportional_digits_are_as_wide_as_they_look() {
    let width = |more: &str| {
        let body = format!(
            r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:highlight w:val="yellow"/>{more}</w:rPr><w:t>11</w:t></w:r></w:p>"#
        );
        let svg = arial_pages(&body, &[]).remove(0);
        let at = svg.find(r##"fill="#FFFF00""##).expect(&svg);
        let mark = &svg[svg[..at].rfind('<').unwrap()..];
        attribute(mark, "width")
            .or_else(|| {
                let path = attribute(mark, "d")?;
                let (_, rest) = path.split_once('h')?;
                Some(rest.split('v').next()?.to_owned())
            })
            .unwrap()
            .parse::<f64>()
            .unwrap()
    };
    assert!(close(width(""), 10.0), "{}", width(""));
    let narrow = width(r#"<w14:numSpacing w14:val="proportional"/>"#);
    assert!((narrow - 7.07).abs() < 0.05, "{narrow}");
    assert!(close(width(r#"<w14:numSpacing w14:val="tabular"/>"#), 10.0));
}

#[test]
fn highlights_and_boxes_are_as_high_as_the_text_of_their_line() {
    let run = |look: &str, text: &str| {
        format!(r#"<w:r><w:rPr>{look}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
    };
    let yellow = r#"<w:highlight w:val="yellow"/>"#;
    let line = |spacing: &str, runs: &str| {
        let body = format!(r#"<w:p><w:pPr><w:spacing {spacing}/></w:pPr>{runs}</w:p><w:p/><w:p/>"#);
        arial_pages(&body, &[]).remove(0)
    };
    let heights = |svg: &str| {
        svg.split(r#"<path id="docx-highlight"#)
            .skip(1)
            .map(|mark| {
                let path = attribute(mark, "d").unwrap();
                let (_, rest) = path.split_once('v').unwrap();
                let height = rest.split(|c: char| c.is_ascii_alphabetic()).next();
                height.unwrap().parse::<f64>().unwrap()
            })
            .collect::<Vec<_>>()
    };
    // The room between the lines stays white.
    let double = line(r#"w:line="480""#, &run(yellow, "text"));
    assert!(close(heights(&double)[0], ARIAL_LINE), "{double}");
    // All of the line is as high as its largest text, marked or not.
    let mixed = [run(yellow, "small"), run(r#"<w:sz w:val="40"/>"#, "large")].concat();
    let mixed = line(r#"w:line="480""#, &mixed);
    assert!(close(heights(&mixed)[0], 2.0 * ARIAL_LINE), "{mixed}");
    // A line of a set height has no room for more.
    let exact = line(r#"w:line="160" w:lineRule="exact""#, &run(yellow, "text"));
    assert!(close(heights(&exact)[0], 8.0), "{exact}");
    // One box goes around runs that differ in something else.
    let border = r#"<w:bdr w:val="single" w:sz="8" w:space="0" w:color="auto"/>"#;
    let boxed = [
        run(border, "one"),
        run(&format!("{border}{yellow}"), "box"),
        run("", "after"),
    ]
    .concat();
    let boxed = line(r#"w:line="240""#, &boxed);
    let edges = boxed.matches(r#"data-content-kind="text-border""#);
    assert_eq!(edges.count(), 4, "{boxed}");
}

#[test]
fn a_number_that_fits_nowhere_loses_its_sign_first() {
    let table = r#"<w:tbl><w:tblPr><w:tblW w:w="440" w:type="dxa"/><w:tblLayout w:type="fixed"/><w:tblCellMar><w:left w:w="0" w:type="dxa"/><w:right w:w="0" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="440"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>-2.16</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>"#;
    let svg = arial_pages(table, &[]).remove(0);
    // The cell is 22 points wide, and the number 22.79.
    let (_, y) = position(&svg, "2.16");
    assert!(close(y, 59.4 + ARIAL_LINE), "{svg}");
}

#[test]
fn shares_that_add_up_to_less_than_a_table_divide_it() {
    let cell = |text: &str| {
        format!(
            r#"<w:tc><w:tcPr><w:tcW w:w="50" w:type="pct"/></w:tcPr>{}</w:tc>"#,
            paragraph(text)
        )
    };
    let body = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="5000" w:type="pct"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr>{}{}</w:tr></w:tbl><w:p/>"#,
        cell("a"),
        cell(&"word".repeat(4))
    );
    let svg = arial_pages(&body, &[]).remove(0);
    let (left, _) = position(&svg, "a");
    let (right, _) = position(&svg, &"word".repeat(4));
    assert!((right - left - 150.0).abs() < 7.0, "{left} {right}");
}

#[test]
fn a_shape_is_as_large_as_its_frame() {
    let body = r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="1270000" cy="635000"/><a:graphic><a:graphicData><wps:wsp><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="5080000" cy="127000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="123456"/></a:solidFill></wps:spPr><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let svg = pages(body).remove(0);
    let at = svg.find(r##"fill="#123456""##).expect(&svg);
    let shape = &svg[svg[..at].rfind('<').unwrap()..];
    let path = attribute(shape, "d").expect(&svg);
    assert!(path.contains("h100v50"), "{path}");
}

/// A picture of 40 points in the text.
const PICTURE: &str = r#"<w:r><w:drawing><wp:inline><wp:extent cx="508000" cy="508000"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId2"/></pic:blipFill><pic:spPr><a:xfrm><a:ext cx="508000" cy="508000"/></a:xfrm></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#;

#[test]
fn a_line_at_least_so_high_is_so_with_a_picture_too() {
    let next = |least: u32| {
        let spacing = format!(
            r#"<w:pPr><w:spacing w:line="{}" w:lineRule="atLeast"/></w:pPr>"#,
            least * 20
        );
        let svg = &pages(&format!(
            "<w:p>{spacing}{PICTURE}</w:p>{}",
            paragraph("next")
        ))[0];
        position_of(svg, "next")
    };
    assert!(
        close(next(70) - next(60), 10.0),
        "{} {}",
        next(70),
        next(60)
    );
    assert!(close(next(20), next(10)), "{} {}", next(20), next(10));
}

#[test]
fn text_stands_beside_a_picture_as_its_paragraph_says() {
    let place = |alignment: &str, section: &str| {
        let body = format!(
            r#"<w:p><w:pPr><w:textAlignment w:val="{alignment}"/></w:pPr>{PICTURE}<w:r><w:t>beside</w:t></w:r></w:p>"#
        );
        position_of(&pages_with(&body, section, &[])[0], "beside")
    };
    for section in ["", r#"<w:docGrid w:type="lines" w:linePitch="360"/>"#] {
        let [top, center, baseline] =
            ["top", "center", "baseline"].map(|alignment| place(alignment, section));
        assert!(top + 10.0 < center, "{section}: {top} {center}");
        assert!(center + 10.0 < baseline, "{section}: {center} {baseline}");
    }
}

#[test]
fn text_after_a_tab_counts_in_how_high_its_line_is() {
    let next = |size: u32| {
        let body = format!(
            r#"<w:p><w:r><w:t>a</w:t></w:r><w:r><w:rPr><w:sz w:val="{size}"/></w:rPr><w:tab/><w:t>big</w:t></w:r></w:p>{}"#,
            paragraph("next")
        );
        position_of(&pages(&body)[0], "next")
    };
    assert!(next(60) - next(20) > 20.0, "{} {}", next(60), next(20));
}

#[test]
fn shading_goes_on_between_paragraphs_with_the_same_indents() {
    let first = |second: &str| {
        let shaded = |color: &str, more: &str| {
            formatted(
                &format!(
                    r#"<w:shd w:val="clear" w:fill="{color}"/><w:spacing w:after="400"/>{more}"#
                ),
                "text",
            )
        };
        let body = shaded("C0D0E0", "") + &shaded("E0D0C0", second) + &paragraph("last");
        let svg = pages(&body).remove(0);
        let at = svg.find("#C0D0E0").unwrap();
        let start = svg[..at].rfind('<').unwrap();
        attribute(&svg[start..], "d").unwrap()
    };
    let together = first("");
    let apart = first(r#"<w:ind w:left="400"/>"#);
    assert!(together.contains("v32.9688"), "{together}");
    assert!(apart.contains("v12.9688"), "{apart}");
}

#[test]
fn a_picture_widens_its_column() {
    let first = |content: &str| {
        let body = format!(
            r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="300"/><w:gridCol w:w="300"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="0" w:type="auto"/></w:tcPr><w:p>{content}</w:p></w:tc><w:tc><w:tcPr><w:tcW w:w="0" w:type="auto"/></w:tcPr>{}</w:tc></w:tr></w:tbl>"#,
            paragraph("second")
        );
        position(&pages(&body)[0], "second").0
    };
    let wider = first(PICTURE) - first("<w:r><w:t>a</w:t></w:r>");
    assert!(wider > 25.0, "{wider}");
}

#[test]
fn a_table_that_is_a_share_of_an_unsized_cell_keeps_its_picture_whole() {
    let nested = |properties: &str| {
        format!(
            r#"<w:tbl><w:tblPr>{properties}<w:tblLayout w:type="fixed"/></w:tblPr><w:tblGrid><w:gridCol w:w="700"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p>{PICTURE}</w:p></w:tc></w:tr></w:tbl><w:p/>"#
        )
    };
    let cut = |properties: &str| {
        let body = format!(
            r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="1750"/></w:tblGrid><w:tr><w:tc><w:tcPr/>{}</w:tc></w:tr></w:tbl><w:p/>"#,
            nested(properties)
        );
        let picture = png();
        pages_with(&body, "", &[("word/media/image1.png", &picture)])[0]
            .contains("clip-path=\"url(#docx-effects-")
    };
    assert!(!cut(r#"<w:tblW w:w="2000" w:type="pct"/>"#));
    assert!(cut(r#"<w:tblW w:w="700" w:type="dxa"/>"#));
}

#[test]
fn a_bracket_that_ends_a_distributed_line_gives_its_empty_half() {
    // Six characters of ten points in 55.
    let narrow = r#"<w:ind w:right="4890"/><w:jc w:val="distribute"/>"#;
    let text = "年月（年月）";
    assert_eq!(mincho_lines(15, COMPRESSED, "", narrow, text), [text]);
    assert_eq!(mincho_lines(15, "", "", narrow, text).len(), 2);
}

#[test]
fn an_empty_paragraph_at_the_end_goes_on_to_a_page_of_its_own() {
    // The page has room for 17 lines.
    let end = |lines: usize, empty: &str| {
        let body = paragraph("line").repeat(lines) + empty;
        arial_pages(&body, &[]).len()
    };
    assert_eq!(end(16, "<w:p/>"), 1);
    assert_eq!(end(17, "<w:p/>"), 2);
    // Only its mark needs the room, not what the spacing of its line adds.
    let wide = r#"<w:p><w:pPr><w:spacing w:line="480" w:lineRule="auto"/></w:pPr></w:p>"#;
    assert_eq!(end(16, wide), 1);
}

#[test]
fn a_line_ends_between_hyphens() {
    let text = format!("one {} two", "-".repeat(120));
    let svg = arial_pages(&paragraph(&text), &[]).remove(0);
    assert!(svg.contains(">one ---"), "{svg}");
}

#[test]
fn a_table_that_moves_to_the_next_page_stands_below_a_picture_of_the_header() {
    // The picture stands from 20 to 80 points down the page; the text starts
    // at 50.
    let shape = r#"<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" relativeHeight="1" behindDoc="0"><wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>254000</wp:posOffset></wp:positionV><wp:extent cx="1270000" cy="762000"/><wp:wrapSquare wrapText="bothSides"/><a:graphic><a:graphicData><wps:wsp><wps:spPr><a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></wps:spPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#;
    let header = format!(
        r#"<w:hdr xmlns:w="w" xmlns:wp="wp" xmlns:a="a" xmlns:wps="wps"><w:p>{shape}</w:p></w:hdr>"#
    );
    let row = |text: &str| {
        format!(
            r#"<w:tr><w:trPr><w:trHeight w:val="1000"/></w:trPr><w:tc><w:tcPr><w:tcW w:w="6000" w:type="dxa"/></w:tcPr>{}</w:tc></w:tr>"#,
            paragraph(text)
        )
    };
    let table = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="6000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="6000"/></w:tblGrid>{}</w:tbl><w:p/>"#,
        ["one", "two", "three", "four"].map(row).concat()
    );
    let styles = arial("<w:pPrDefault/>", "");
    let pages = pages_with(
        &table,
        r#"<w:headerReference w:type="default" r:id="header"/>"#,
        &[
            ("word/styles.xml", styles.as_bytes()),
            ("word/header.xml", header.as_bytes()),
        ],
    );
    let (first, next) = (position(&pages[0], "one").1, position(&pages[1], "four").1);
    assert!(close(first, next) && first > 80.0, "{first} {next}");
}

#[test]
fn a_framed_heading_moves_along_with_the_text_after_it() {
    // 14 lines end at 211 of the 250 points, and the heading with the two
    // lines after it needs 34.5: 4.5 short with a frame of four points.
    let side =
        |name: &str| format!(r#"<w:{name} w:val="single" w:sz="16" w:space="2" w:color="auto"/>"#);
    let frame = format!("<w:pBdr>{}{}</w:pBdr>", side("top"), side("bottom"));
    let heading = |frame: &str| formatted(&format!("<w:keepNext/>{frame}"), "heading");
    let text = paragraph(&"word ".repeat(60));
    let pages = |frame: &str| {
        arial_pages(
            &(paragraph("line").repeat(14) + &heading(frame) + &text),
            &[],
        )
    };
    assert!(pages("")[0].contains("heading"));
    assert!(pages(&frame)[1].contains("heading"));
}

#[test]
fn a_bullet_beyond_ascii_is_set_in_the_font_for_such_characters() {
    let numbering = r#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="·"/><w:rPr><w:rFonts w:ascii="Verdana" w:hAnsi="Symbol"/></w:rPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
    let item = formatted(
        r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#,
        "item",
    );
    let svg = arial_pages(&item, &[("word/numbering.xml", numbering.as_bytes())]).remove(0);
    assert!(svg.contains('•') && !svg.contains("Verdana"), "{svg}");
}

/// The runs of the line that starts with `text`: their `<tspan>`s.
fn spans<'a>(svg: &'a str, text: &str) -> Vec<&'a str> {
    let at = svg.find(text).unwrap_or_else(|| panic!("no {text}: {svg}"));
    let start = svg[..at].rfind("<text ").unwrap();
    let end = start + svg[start..].find("</text>").unwrap();
    svg[start..end].split("<tspan").skip(1).collect()
}

fn run(properties: &str, text: &str) -> String {
    format!(r#"<w:r><w:rPr>{properties}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn font(name: &str) -> String {
    format!(r#"<w:rFonts w:ascii="{name}" w:hAnsi="{name}"/>"#)
}

#[test]
fn text_in_a_font_that_others_are_wider_than_keeps_its_width() {
    let calibri = font("Calibri");
    let body = format!(
        "<w:p>{}{}{}</w:p>",
        run(&calibri, "One "),
        run(&format!("{calibri}<w:b/>"), "two"),
        run(&font("Arial"), " three")
    );
    let svg = &pages(&body)[0];
    let spans = spans(svg, "One");
    assert_eq!(spans.len(), 3, "{svg}");
    let number = |span: &str, name| attribute(span, name).unwrap().parse::<f64>().unwrap();
    // Each starts where the widths of those before it say.
    let first = number(spans[0], "textLength");
    let second = number(spans[1], "textLength");
    assert!((number(spans[1], "x") - 50.0 - first).abs() < 0.01, "{svg}");
    let third = number(spans[2], "x");
    assert!((third - 50.0 - first - second).abs() < 0.01, "{svg}");
    assert!(svg.contains("Calibri, Carlito, "), "{svg}");

    let svg = &pages(&format!("<w:p>{}</w:p>", run(&font("Arial"), "Alone")))[0];
    assert!(!svg.contains("textLength"), "{svg}");
}

#[test]
fn the_spaces_of_a_justified_line_stay_wide_in_another_font() {
    let text =
        "several words that fill more than one line of the page when they are set ".repeat(2);
    let line = |name: &str| {
        let body = format!(
            r#"<w:p><w:pPr><w:jc w:val="both"/></w:pPr>{}</w:p>"#,
            run(&font(name), &text)
        );
        pages(&body).remove(0)
    };
    // A place for each letter, or for each word where the letters have to be
    // drawn narrower.
    let svg = line("Calibri");
    let calibri = spans(&svg, "several");
    assert_eq!(calibri.len(), 1, "{svg}");
    let places = attribute(calibri[0], "x").unwrap();
    assert!(places.split(' ').count() > 40, "{svg}");
    let svg = line("Arial Narrow");
    let narrow = spans(&svg, "several");
    assert!(narrow.len() > 20, "{svg}");
    assert!(narrow[0].contains("textLength") && narrow[0].ends_with(">several</tspan>"));
    assert!(narrow[1].ends_with("> </tspan>") && !narrow[1].contains("textLength"));
}

/// The lines drawn under or through text: path, colour, width and dashes.
fn text_lines(svg: &str) -> Vec<[String; 4]> {
    svg.split("<path ")
        .skip(1)
        .filter(|path| path.contains("data-content-kind=\"text-line\""))
        .map(|path| {
            let path = format!(" {path}");
            ["d", "stroke", "stroke-width", "stroke-dasharray"]
                .map(|name| attribute(&path, name).unwrap_or_default())
        })
        .collect()
}

#[test]
fn underlines_have_their_kind_and_colour() {
    let calibri = r#"<w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/>"#;
    let lines = |underline: &str| {
        let svg = pages(&format!(
            "<w:p>{}</w:p>",
            run(&format!("{calibri}{underline}"), "under line")
        ))
        .remove(0);
        let (_, baseline) = position(&svg, "under line");
        (text_lines(&svg), baseline, svg)
    };
    // A plain one is left to the text.
    for plain in [
        r#"<w:u w:val="single"/>"#,
        r#"<w:u w:val="single" w:color="auto"/>"#,
    ] {
        let (found, _, svg) = lines(plain);
        assert!(found.is_empty() && svg.contains("text-decoration=\"underline\""));
    }
    let middle = |d: &str| {
        let rest = d.split_once(['M']).unwrap().1;
        let y = rest.split([' ', ',', 'H']).nth(1).unwrap();
        y.parse::<f64>().unwrap()
    };
    // Word sets a line of 12 points in Calibri 1.25 points below the baseline
    // and .75 points thick, and a thick one higher.
    for (underline, color, top, width, dashes) in [
        (
            r#"<w:u w:val="single" w:color="FF0000"/>"#,
            "#FF0000",
            1.25,
            0.75,
            "",
        ),
        (r#"<w:u w:val="dotted"/>"#, "#000000", 1.25, 0.75, "1.5"),
        (r#"<w:u w:val="dash"/>"#, "#000000", 1.25, 0.75, "4 2"),
        (
            r#"<w:u w:val="thick" w:color="C00000"/>"#,
            "#C00000",
            0.75,
            1.5,
            "",
        ),
        (
            r#"<w:u w:val="dashLongHeavy"/>"#,
            "#000000",
            0.75,
            1.5,
            "8 4",
        ),
    ] {
        let (found, baseline, svg) = lines(underline);
        assert!(!svg.contains("text-decoration"), "{svg}");
        let [[d, stroke, thickness, array]] = found.as_slice() else {
            panic!("{underline}: {svg}");
        };
        assert!(stroke.eq_ignore_ascii_case(color), "{underline}: {stroke}");
        let thickness = thickness.parse::<f64>().unwrap_or(1.0);
        assert!((thickness - width).abs() < 0.01, "{underline}: {thickness}");
        let drawn = middle(d) - thickness / 2.0 - baseline;
        assert!((drawn - top).abs() < 0.02, "{underline}: {drawn}");
        assert!(array.starts_with(dashes), "{underline}: {array}");
        assert_eq!(dashes.is_empty(), array.is_empty(), "{underline}: {array}");
    }
    let parts = |underline: &str| {
        let (found, _, svg) = lines(underline);
        assert_eq!(found.len(), 1, "{svg}");
        found[0][0].matches(['M', 'm']).count()
    };
    assert_eq!(parts(r#"<w:u w:val="words"/>"#), 2);
    assert_eq!(parts(r#"<w:u w:val="double"/>"#), 2);
    assert_eq!(parts(r#"<w:u w:val="wave"/>"#), 1);
    assert_eq!(parts(r#"<w:u w:val="wavyDouble"/>"#), 2);
    // Text that is struck out says so itself, however many lines go through it.
    let (found, _, svg) = lines("<w:dstrike/>");
    assert!(found.is_empty() && svg.contains("line-through"), "{svg}");
}

#[test]
fn a_check_box_without_its_data_shows_nothing() {
    let field = |data: &str| {
        format!(
            r#"<w:r><w:fldChar w:fldCharType="begin">{data}</w:fldChar></w:r><w:r><w:instrText> FORMCHECKBOX </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#
        )
    };
    let data = r#"<w:ffData><w:checkBox><w:sizeAuto/></w:checkBox></w:ffData>"#;
    let svg = &pages(&format!(
        "<w:p>{}{}<w:r><w:t>Yes</w:t></w:r></w:p>",
        field(""),
        field(data)
    ))[0];
    assert_eq!(svg.matches("data-content-kind=\"check-box\"").count(), 1);
}

#[test]
fn tabs_behind_a_stop_at_the_right_take_no_room() {
    // The line is 300 points wide, and the next default stop is at 324.
    let text = |tabs: usize| {
        pages(&format!(
            r#"<w:p><w:pPr><w:tabs><w:tab w:val="right" w:pos="5960"/></w:tabs></w:pPr><w:r><w:t>Left</w:t></w:r><w:r>{}<w:t>Right</w:t></w:r></w:p>"#,
            "<w:tab/>".repeat(tabs)
        ))
        .remove(0)
    };
    let (one, many) = (text(1), text(4));
    assert_eq!(position(&one, "Right"), position(&many, "Right"), "{many}");
    assert!(close(position(&one, "Right").0, 348.0), "{one}");
    // Text that has no room there goes to the same stop of the next line.
    let long = arial_pages(&format!(
        r#"<w:p><w:pPr><w:tabs><w:tab w:val="right" w:pos="5960"/></w:tabs></w:pPr><w:r><w:t>{}</w:t></w:r><w:r>{}<w:t>Right</w:t></w:r></w:p>"#,
        "m".repeat(34),
        "<w:tab/>".repeat(3)
    ), &[])
    .remove(0);
    let (right, left) = (position(&long, "Right"), position(&one, "Left"));
    assert!(right.1 > left.1 + 5.0 && close(right.0, 348.0), "{long}");
}

#[test]
fn the_tab_after_a_number_can_stop_before_the_indent() {
    let numbering = r#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
    let item = r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr><w:ind w:left="{indent}" w:hanging="{indent}"/></w:pPr><w:r><w:t>Item</w:t></w:r></w:p>"#;
    let start = |indent: &str, flag: &str| {
        let settings = format!(
            r#"<w:settings xmlns:w="w"><w:defaultTabStop w:val="720"/><w:compat>{flag}</w:compat></w:settings>"#
        );
        let svg = &pages_with(
            &item.replace("{indent}", indent),
            "",
            &[
                ("word/numbering.xml", numbering.as_bytes()),
                ("word/settings.xml", settings.as_bytes()),
            ],
        )[0];
        position(svg, "Item").0
    };
    let flag = "<w:doNotUseIndentAsNumberingTabStop/>";
    assert!(close(start("1200", ""), 110.0));
    assert!(close(start("1200", flag), 86.0));
    assert!(close(start("480", flag), 74.0));
}

#[test]
fn a_wavy_border_is_a_thin_line_up_and_down() {
    let page = |kind: &str| {
        pages(&format!(
            r#"<w:p><w:pPr><w:pBdr><w:bottom w:val="{kind}" w:sz="48" w:space="1" w:color="FF0000"/></w:pBdr></w:pPr><w:r><w:t>Above</w:t></w:r></w:p>{}"#,
            paragraph("Below")
        ))
        .remove(0)
    };
    let (wave, double) = (page("wave"), page("doubleWave"));
    let line = |svg: &str| {
        let path = svg
            .split("<path ")
            .find(|path| path.contains("#FF0000"))
            .unwrap()
            .to_owned();
        assert_eq!(
            attribute(&format!(" {path}"), "stroke-width").unwrap(),
            "0.5"
        );
        attribute(&format!(" {path}"), "d").unwrap()
    };
    assert_eq!(line(&wave).matches('M').count(), 1, "{wave}");
    assert!(line(&wave).len() > 400, "{wave}");
    assert_eq!(line(&double).matches('M').count(), 2, "{double}");
    // It is as high whatever its size says.
    let plain = pages(&(paragraph("Above") + &paragraph("Below"))).remove(0);
    let room = position(&wave, "Below").1 - position(&plain, "Below").1;
    assert!((3.0..6.0).contains(&room), "{room}");
}

#[test]
fn the_text_of_a_header_goes_round_a_picture_of_a_later_paragraph() {
    // The picture hangs on the second paragraph and starts above the first.
    let shape = |wrap: &str| {
        format!(
            r#"<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" relativeHeight="1" behindDoc="0"><wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>-254000</wp:posOffset></wp:positionV><wp:extent cx="508000" cy="635000"/>{wrap}<a:graphic><a:graphicData><wps:wsp><wps:spPr><a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></wps:spPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#
        )
    };
    let starts = |wrap: &str| {
        let header = format!(
            r#"<w:hdr xmlns:w="w" xmlns:wp="wp" xmlns:a="a" xmlns:wps="wps">{}<w:p>{}<w:r><w:t>second</w:t></w:r></w:p></w:hdr>"#,
            paragraph("first"),
            shape(wrap)
        );
        let styles = arial("<w:pPrDefault/>", "");
        let svg = pages_with(
            &paragraph("text"),
            r#"<w:headerReference w:type="default" r:id="header"/>"#,
            &[
                ("word/styles.xml", styles.as_bytes()),
                ("word/header.xml", header.as_bytes()),
            ],
        )
        .remove(0);
        (position(&svg, "first").0, position(&svg, "second").0)
    };
    let (left, _) = starts("<wp:wrapNone/>");
    let (first, second) = starts(r#"<wp:wrapSquare wrapText="bothSides"/>"#);
    assert!(close(first, left + 40.0), "{first} {left}");
    assert!(close(second, first), "{second} {first}");
}

#[test]
fn a_missing_chinese_font_is_shown_as_word_shows_it() {
    let table = r#"<w:fonts xmlns:w="w"><w:font w:name="NoSuchSong"><w:charset w:val="86"/><w:family w:val="roman"/></w:font><w:font w:name="NoSuchHei"><w:charset w:val="86"/><w:family w:val="auto"/></w:font><w:font w:name="仿宋_GB2312"><w:charset w:val="86"/><w:family w:val="modern"/></w:font></w:fonts>"#;
    let shown = |name: &str, table: &str| {
        let body = format!(
            r#"<w:p><w:r><w:rPr><w:rFonts w:eastAsia="{name}" w:hint="eastAsia"/></w:rPr><w:t>汉字</w:t></w:r></w:p>"#
        );
        arial_pages(&body, &[("word/fontTable.xml", table.as_bytes())]).remove(0)
    };
    for (name, font) in [
        ("NoSuchSong", "SimSun"),
        ("NoSuchHei", "Microsoft YaHei"),
        ("仿宋_GB2312", "Microsoft YaHei"),
    ] {
        let svg = shown(name, table);
        assert!(svg.contains(font) && !svg.contains(name), "{name}: {svg}");
    }
    // With nothing said about it, Word takes SimSun.
    let svg = shown("楷体_GB2312", r#"<w:fonts xmlns:w="w"/>"#);
    assert!(svg.contains("SimSun"), "{svg}");
}

#[test]
fn an_en_space_is_as_wide_as_the_dash_of_its_font() {
    // Five of 0.556 em, as in an empty field of a form.
    let body = format!(
        r#"<w:p><w:r><w:rPr><w:highlight w:val="yellow"/></w:rPr><w:t xml:space="preserve">{}</w:t></w:r><w:r><w:t>end</w:t></w:r></w:p>"#,
        "\u{2002}".repeat(5)
    );
    let svg = arial_pages(&body, &[]).remove(0);
    let (_, mark) = svg.split_once("docx-highlight").unwrap();
    let path = attribute(mark, "d").unwrap();
    let (_, path) = path.split_once('h').unwrap();
    let wide = path.split(|c: char| c.is_ascii_alphabetic()).next();
    let wide = wide.unwrap().parse::<f64>().unwrap();
    assert!(close(wide, 27.8), "{wide}");
}

#[test]
fn bullets_are_as_large_as_in_the_symbol_fonts() {
    for (code, font, character, size) in [
        ("\u{f0b7}", "Symbol", '•', 13.17),
        ("\u{f06e}", "Wingdings", '■', 11.96),
        ("\u{f06c}", "Wingdings", '●', 13.47),
        ("\u{f0a7}", "Wingdings", '▪', 11.69),
    ] {
        let numbering = format!(
            r#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="{code}"/><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"/></w:rPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
        );
        let item = formatted(
            r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#,
            "item",
        );
        let svg = arial_pages(&item, &[("word/numbering.xml", numbering.as_bytes())]).remove(0);
        let bullet = spans(&svg, &character.to_string())[0];
        let drawn = attribute(bullet, "font-size").unwrap().parse::<f64>();
        assert!(close(drawn.unwrap(), size), "{font}: {svg}");
        // It changes neither the line nor the text beside it.
        let (_, y) = position(&svg, "item");
        let plain = position(&arial_pages(&paragraph("item"), &[])[0], "item").1;
        assert!(y >= plain - 0.01, "{y} {plain}");
    }
}

/// How wide the highlight behind a run with these properties and text is.
fn marked_width(properties: &str, text: &str) -> f64 {
    let body = format!(
        r#"<w:p><w:r><w:rPr>{properties}<w:highlight w:val="yellow"/></w:rPr><w:t>{text}</w:t></w:r></w:p>"#
    );
    let table =
        r#"<w:fonts xmlns:w="w"><w:font w:name="B Zar"><w:charset w:val="B2"/></w:font></w:fonts>"#;
    let svg = arial_pages(&body, &[("word/fontTable.xml", table.as_bytes())]).remove(0);
    let (_, mark) = svg.split_once("docx-highlight").unwrap();
    let path = attribute(mark, "d").unwrap();
    let (_, path) = path.split_once('h').unwrap();
    let wide = path.split(|c: char| c.is_ascii_alphabetic()).next();
    wide.unwrap().parse().unwrap()
}

#[test]
fn arabic_letters_are_as_wide_as_they_are_joined() {
    let arial = r#"<w:rFonts w:cs="Arial"/><w:rtl/>"#;
    let wide = |text: &str| marked_width(arial, text);
    // The shapes at the start and inside of a word are narrow in Arial, the
    // one at its end is not.
    assert!(close(wide("ببب"), 12.01), "{}", wide("ببب"));
    assert!(close(wide("ب"), 7.13), "{}", wide("ب"));
    // Lam and alef are one sign.
    assert!(close(wide("لا"), 5.44), "{}", wide("لا"));
    // They join across runs that look the same.
    let split = wide(&format!(
        "ببب</w:t></w:r><w:r><w:rPr>{arial}<w:highlight w:val=\"yellow\"/></w:rPr><w:t>ببب"
    ));
    assert!(close(split, wide("بببببب")), "{split}");
    // Word shows Arial for a font that the computer lacks.
    let missing = marked_width(r#"<w:rFonts w:cs="B Zar"/><w:rtl/>"#, "ببب");
    assert!(close(missing, 12.01), "{missing}");
}

#[test]
fn the_number_of_a_note_can_stand_in_a_table() {
    let cell = |run: &str| {
        format!(r#"<w:tc><w:tcPr><w:tcW w:w="1000" w:type="dxa"/></w:tcPr><w:p>{run}</w:p></w:tc>"#)
    };
    let notes = format!(
        r#"<w:footnotes xmlns:w="w"><w:footnote w:id="1"><w:p/><w:tbl><w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="1000"/></w:tblGrid><w:tr>{}{}</w:tr></w:tbl><w:p/></w:footnote></w:footnotes>"#,
        cell("<w:r><w:footnoteRef/></w:r>"),
        cell("<w:r><w:t>note</w:t></w:r>")
    );
    let body = r#"<w:p><w:r><w:t>text</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>"#;
    let svg = arial_pages(body, &[("word/footnotes.xml", notes.as_bytes())]).remove(0);
    let (number, note) = (position(&svg, "1"), position(&svg, "note"));
    assert!(number.0 < note.0, "{svg}");
    assert_eq!(svg.matches(">1<").count(), 2, "{svg}");
}

#[test]
fn an_indent_that_hangs_by_a_twip_is_a_tab_stop() {
    let tab = |indent: &str| {
        let body = format!(
            r#"<w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="1000"/></w:tabs><w:ind w:left="0" {indent}/></w:pPr><w:r><w:tab/><w:t>text</w:t></w:r></w:p>"#
        );
        position(&arial_pages(&body, &[])[0], "text").0
    };
    assert!(close(tab(""), tab(r#"w:hanging="2""#) + 50.0));
}

#[test]
fn a_header_is_found_by_any_prefix_of_the_relationships() {
    // Python's ElementTree writes `ns1:id` for `r:id`.
    let header = format!(r#"<w:hdr xmlns:w="w">{}</w:hdr>"#, paragraph("above"));
    let svg = pages_with(
        &paragraph("text"),
        r#"<w:headerReference w:type="default" xmlns:ns1="http://schemas.openxmlformats.org/officeDocument/2006/relationships" ns1:id="header"/>"#,
        &[("word/header.xml", header.as_bytes())],
    )
    .remove(0);
    assert!(svg.contains("above"), "{svg}");
}

#[test]
fn digits_are_in_the_latin_font_where_the_arabic_one_is_missing() {
    let table = r#"<w:fonts xmlns:w="w"><w:font w:name="B Zar"><w:altName w:val="Courier New"/><w:charset w:val="B2"/></w:font></w:fonts>"#;
    let shown = |fonts: &str| {
        let run = format!(
            r#"<w:p><w:r><w:rPr><w:rFonts {fonts}/><w:rtl/></w:rPr><w:t>ببب 1.5</w:t></w:r></w:p>"#
        );
        arial_pages(&run, &[("word/fontTable.xml", table.as_bytes())]).remove(0)
    };
    let missing = shown(r#"w:ascii="Georgia" w:cs="B Zar""#);
    let (before, _) = missing.split_once(">1.5<").unwrap();
    let (_, number) = before.rsplit_once("<tspan").unwrap();
    assert!(number.contains("Georgia"), "{missing}");
    // That font has digits of its own.
    let known = shown(r#"w:ascii="Georgia" w:cs="Courier New""#);
    assert!(!known.contains("Georgia"), "{known}");
}

#[test]
fn arabic_letters_take_the_height_of_arial_from_a_font_without_them() {
    let first = |text: &str| {
        let line = |text: &str| {
            format!(
                r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="Aptos" w:cs="Aptos"/><w:sz w:val="40"/><w:szCs w:val="40"/></w:rPr><w:t>{text}</w:t></w:r></w:p>"#
            )
        };
        let body = line(text) + &paragraph("next");
        position(&arial_pages(&body, &[])[0], "next").1
    };
    // 1.149 instead of 1.221 em; a full stop is of the font itself.
    assert!(
        close(first("ببب"), first("text") - 1.44),
        "{} {}",
        first("ببب"),
        first("text")
    );
    assert!(first("ببب.") > first("text") - 0.1);
}

#[test]
fn a_line_of_arabic_keeps_its_width_as_a_whole() {
    let run = |text: &str| {
        format!(
            r#"<w:r><w:rPr><w:rFonts w:cs="Arial"/><w:rtl/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#
        )
    };
    let latin = r#"<w:r><w:rPr><w:rFonts w:ascii="Arial"/></w:rPr><w:t>ABC</w:t></w:r>"#;
    let paragraph = |runs: &str| format!("<w:p><w:pPr><w:bidi/></w:pPr>{runs}</w:p>");
    // Another font must not run over the margin. The runs change places, so
    // the line has one width.
    let mixed = arial_pages(&paragraph(&(run("ببب ") + latin)), &[]).remove(0);
    let (_, line) = mixed.split_once("<text").unwrap();
    let (line, runs) = line.split_once('>').unwrap();
    let wide: f64 = attribute(line, "textLength").unwrap().parse().unwrap();
    assert!(close(wide, 12.01 + 2.78 + 20.56), "{mixed}");
    assert!(line.contains("spacingAndGlyphs"), "{mixed}");
    assert!(!runs.contains("textLength"), "{mixed}");
    // Widths that are not known stay open.
    let unknown = run("ببب").replace("Arial", "Tahoma");
    let unknown = arial_pages(&paragraph(&unknown), &[]).remove(0);
    assert!(!unknown.contains("textLength"), "{unknown}");
}

const BOXED: &str = r#"<w:tblBorders><w:top w:val="single" w:sz="8"/><w:left w:val="single" w:sz="8"/><w:bottom w:val="single" w:sz="8"/><w:right w:val="single" w:sz="8"/><w:insideH w:val="single" w:sz="8"/><w:insideV w:val="single" w:sz="8"/></w:tblBorders>"#;

/// A table of two columns of 100 points, the first with its cells merged.
fn merged_rows(properties: &str, rows: &[(&str, &str)]) -> String {
    let rows = rows
        .iter()
        .enumerate()
        .map(|(index, (height, content))| {
            let merge = if index == 0 {
                r#" w:val="restart""#
            } else {
                ""
            };
            format!(
                r#"<w:tr><w:trPr>{height}</w:trPr>{}{}</w:tr>"#,
                cell(&format!("<w:vMerge{merge}/>"), "<w:p/>"),
                cell("", content)
            )
        })
        .collect::<String>();
    format!(
        r#"<w:tbl><w:tblPr>{properties}<w:tblW w:w="4000" w:type="dxa"/>{BOXED}</w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>{rows}</w:tbl><w:p/>"#
    )
}

/// Where the flat lines of the tables of a page start, and their heights.
fn flat_lines(svg: &str) -> Vec<(f64, f64)> {
    drawn(svg, "docx-table-border")
        .iter()
        .filter_map(|d| {
            let (start, rest) = d.strip_prefix('M')?.split_once('h')?;
            rest.parse::<f64>().ok()?;
            let (x, y) = start.split_once(' ')?;
            Some((x.parse().ok()?, y.parse().ok()?))
        })
        .collect()
}

#[test]
fn merged_cells_of_a_floating_table_have_no_lines_between_their_rows() {
    let floating = r#"<w:tblpPr w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="1"/>"#;
    let rows = [("", paragraph("a")), ("", paragraph("b"))];
    let rows = rows
        .each_ref()
        .map(|(height, text)| (*height, text.as_str()));
    for properties in ["", floating] {
        let lines = flat_lines(&arial_pages(&merged_rows(properties, &rows), &[])[0]);
        let left = lines
            .iter()
            .map(|line| line.0)
            .fold(f64::INFINITY, f64::min);
        let first = lines.iter().filter(|line| line.0 < left + 50.0).count();
        assert_eq!((first, lines.len()), (2, 5), "{properties}: {lines:?}");
    }
}

#[test]
fn a_row_beside_merged_cells_keeps_its_height_on_the_next_page() {
    // A page has room for 200 points.
    let lines = (0..7)
        .map(|line| paragraph(&format!("line {line}")))
        .collect::<String>();
    let height = r#"<w:trHeight w:val="600"/>"#;
    let body = merged_rows(
        "",
        &[
            (r#"<w:trHeight w:val="2700" w:hRule="exact"/>"#, "<w:p/>"),
            (height, &lines),
            (height, &paragraph("after")),
        ],
    );
    let settings = settings(15, "");
    let pages = arial_pages(&body, &[("word/settings.xml", settings.as_bytes())]);
    // The cells end at the foot of the page with the text beside them.
    let foot = rules(&pages[0]).last().copied().unwrap();
    let lines = flat_lines(&pages[0]);
    let closed = lines.iter().filter(|line| line.1 == foot).count();
    assert_eq!(closed, 2, "{lines:?}");
    assert!(foot - position_of(&pages[0], "line 4") < 5.0, "{foot}");
    // What is left of the row is 30 points high again.
    let gap = position_of(&pages[1], "after") - position_of(&pages[1], "line 5");
    assert!((gap - 31.0).abs() < 0.6, "{gap}");
}

#[test]
fn a_cell_without_a_line_has_room_for_those_of_several_above_it() {
    let cell = |width: u32, span: u32, bottom: &str, top: &str, text: &str| {
        format!(
            r#"<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/><w:gridSpan w:val="{span}"/><w:tcBorders><w:top {top}/><w:bottom {bottom}/></w:tcBorders></w:tcPr>{}</w:tc>"#,
            paragraph(text)
        )
    };
    let none = r#"w:val="nil""#;
    let gap = |line: &str, top: &str| {
        let body = format!(
            r#"<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid><w:tr>{}{}</w:tr><w:tr>{}</w:tr></w:tbl><w:p/>"#,
            cell(2000, 1, line, none, "a"),
            cell(2000, 1, line, none, "b"),
            cell(4000, 2, none, top, "under")
        );
        let svg = arial_pages(&body, &[]).remove(0);
        position_of(&svg, "under") - position_of(&svg, "a")
    };
    let (thin, thick) = (r#"w:val="single" w:sz="4""#, r#"w:val="single" w:sz="24""#);
    assert!(close(gap(none, none), ARIAL_LINE));
    assert!(close(gap(thick, none), ARIAL_LINE + 3.0));
    // One with a line of its own has room for that.
    assert!(close(gap(thick, thin), ARIAL_LINE + 0.5));
}

#[test]
fn cells_that_ask_for_no_width_leave_the_columns_as_the_grid_has_them() {
    let zero = r#"<w:tcW w:w="0" w:type="dxa"/>"#;
    let body = |width: &str| {
        sized(
            r#"<w:tblW w:w="4000" w:type="dxa"/>"#,
            &[3000, 1000],
            &[(width, "a"), (width, "much longer text than the other")],
        )
    };
    let gap = |width: &str| {
        let svg = arial_pages(&body(width), &[]).remove(0);
        position(&svg, "much").0 - position(&svg, "a").0
    };
    assert!(close(gap(zero), 150.0), "{}", gap(zero));
}

#[test]
fn a_column_that_asks_for_points_keeps_them_beside_one_that_asks_for_nothing() {
    let points = r#"<w:tcW w:w="600" w:type="dxa"/>"#;
    let body = sized(
        r#"<w:tblW w:w="4000" w:type="dxa"/>"#,
        &[1000, 3000],
        &[(points, "a"), ("", &"words that wrap ".repeat(20))],
    );
    let svg = arial_pages(&body, &[]).remove(0);
    let gap = svg.split("<text ").nth(2).unwrap();
    let left = attribute(&format!(" {gap}"), "x").unwrap();
    let left = left.split(' ').next().unwrap().parse::<f64>().unwrap();
    assert!(close(left - position(&svg, "a").0, 30.0), "{left}");
}

#[test]
fn a_number_may_reach_right_up_to_a_tab_stop() {
    // In Times New Roman at 12 points, "1." is nine points wide.
    let numbering = r#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
    let times = r#"<w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="24"/></w:rPr>"#;
    let start = |stop: u32| {
        let body = format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr><w:tabs><w:tab w:val="left" w:pos="{stop}"/></w:tabs><w:ind w:left="1080" w:hanging="360"/>{times}</w:pPr><w:r>{times}<w:t>Item</w:t></w:r></w:p>"#
        );
        let extra: [(&str, &[u8]); 1] = [("word/numbering.xml", numbering.as_bytes())];
        position(&arial_pages(&body, &extra)[0], "Item").0
    };
    assert!(close(start(900), 95.0), "{}", start(900));
    assert!(close(start(899), 104.0), "{}", start(899));
}

#[test]
fn the_end_of_a_paragraph_stands_beside_a_picture_without_any_text() {
    // The picture leaves 25 points of the line.
    let picture = r#"<w:r><w:drawing><wp:anchor distL="0" distR="0"><wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>190500</wp:posOffset></wp:positionV><wp:extent cx="3492500" cy="1270000"/><wp:wrapSquare wrapText="bothSides"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId2"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#;
    let body = |end: &str| {
        format!("<w:p><w:r><w:t>title</w:t></w:r><w:r><w:br/>{end}</w:r>{picture}</w:p>")
            + &paragraph("after")
    };
    let after = |end: &str| {
        let svg = &arial_pages(&body(end), &[("word/media/image1.png", &png())])[0];
        position(svg, "after").1
    };
    // Below the picture, which ends at 165 points.
    assert!(close(after(""), 165.0 + 9.38), "{}", after(""));
    assert!(close(after("<w:t>words</w:t>"), after("") + ARIAL_LINE));
}

#[test]
fn spaces_lose_a_fifth_in_lines_that_word_2010_sets_closer() {
    let compress = r#"<w:characterSpacingControl w:val="compressPunctuation"/>"#;
    let both = r#"<w:jc w:val="both"/>"#;
    let ends = |mode: u32, short: f64| {
        // See above: three spaces of 2.78 points.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let right = 6000 - ((138.45 - short) * 20.0) as u32;
        tight(mode, compress, both, right)[0].contains(">zzzzzz tail<")
    };
    assert!(!ends(14, 1.5) && !ends(15, 1.5));
    assert!(ends(14, 1.9) && !ends(15, 1.9));
}

#[test]
fn raised_text_is_as_small_as_its_font_says() {
    let size = |font: &str| {
        let fonts = format!(r#"<w:rFonts w:ascii="{font}" w:hAnsi="{font}"/><w:sz w:val="40"/>"#);
        let small = fonts.clone() + r#"<w:vertAlign w:val="superscript"/>"#;
        let body = format!("<w:p>{}{}</w:p>", run(&fonts, "x"), run(&small, "2"));
        let svg = arial_pages(&body, &[]).remove(0);
        let span = spans(&svg, ">2<")[1].to_owned();
        attribute(&span, "font-size").unwrap()
    };
    assert_eq!(
        (size("Arial"), size("Work Sans")),
        ("13".into(), "12".into())
    );
}
