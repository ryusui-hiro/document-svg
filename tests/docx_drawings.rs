//! Pictures, shapes, decorated letters and boxes of Word documents, drawn the
//! way Word draws them. What these tests expect was measured in PDFs that Word
//! exported.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// A page of 400 by 300 points with margins of 50 points.
const PAGE: &str = r#"<w:pgSz w:w="8000" w:h="6000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000" w:header="200" w:footer="200"/>"#;

/// Lines of text of 10 points are 13 points high.
const STYLES: &str = r#"<w:styles xmlns:w="w"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="ＭＳ 明朝" w:eastAsia="ＭＳ 明朝" w:hAnsi="ＭＳ 明朝"/><w:sz w:val="20"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults></w:styles>"#;

const LINE: f64 = 13.0;

fn pages_with(body: &str, section: &str, extra: &[(&str, &str)]) -> Vec<String> {
    let document = format!(
        r#"<w:document xmlns:w="w" xmlns:w14="w14" xmlns:wp="wp" xmlns:wp14="wp14" xmlns:mc="mc" xmlns:a="a" xmlns:pic="pic" xmlns:wps="wps" xmlns:dgm="dgm" xmlns:v="v" xmlns:o="o" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">{body}<w:sectPr>{PAGE}{section}</w:sectPr></w:body></w:document>"#
    );
    let document = if document.contains("<w:body>") {
        document
    } else {
        document.replacen("relationships\">", "relationships\"><w:body>", 1)
    };
    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let mut relationships = format!(
        r#"<Relationships><Relationship Id="rId1" Type="{office}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="{office}/image" Target="media/image1.png"/>"#
    );
    for (name, _) in extra {
        let part = name.trim_start_matches("word/").trim_end_matches(".xml");
        if !part.contains('/') {
            relationships += &format!(
                r#"<Relationship Id="{part}" Type="{office}/{part}" Target="{part}.xml"/>"#
            );
        }
    }
    relationships += r#"<Relationship Id="data" Type="d" Target="diagrams/data.xml"/><Relationship Id="drawn" Type="d" Target="diagrams/drawing.xml"/></Relationships>"#;
    let picture = png();
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("word/document.xml", document.as_bytes()),
        ("word/_rels/document.xml.rels", relationships.as_bytes()),
        ("word/styles.xml", STYLES.as_bytes()),
        ("word/media/image1.png", &picture),
    ];
    entries.extend(extra.iter().map(|(name, text)| (*name, text.as_bytes())));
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

fn page(body: &str) -> String {
    let mut pages = pages(body);
    assert_eq!(pages.len(), 1);
    pages.remove(0)
}

fn paragraph(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

fn paragraphs(name: &str, count: usize) -> String {
    (1..=count)
        .map(|number| paragraph(&format!("{name}{number}")))
        .collect()
}

fn attribute(element: &str, name: &str) -> Option<String> {
    let (_, rest) = element.split_once(&format!(" {name}=\""))?;
    Some(rest.split('"').next()?.to_owned())
}

/// The `<text>` elements that hold `text`.
fn texts<'s>(svg: &'s str, text: &str) -> Vec<&'s str> {
    svg.match_indices(&format!(">{text}</tspan>"))
        .map(|(at, _)| {
            let start = svg[..at].rfind("<text ").unwrap();
            &svg[start..at]
        })
        .collect()
}

fn position(svg: &str, text: &str) -> (f64, f64) {
    let found = texts(svg, text);
    let element = found.last().unwrap_or_else(|| panic!("no {text}: {svg}"));
    place(element)
}

/// Where an element stands: its `x` and `y`, and how far it is moved.
fn place(element: &str) -> (f64, f64) {
    let number = |name| {
        let value = attribute(element, name).unwrap_or("0".into());
        value.split(' ').next().unwrap().parse::<f64>().unwrap()
    };
    let moved = attribute(element, "transform")
        .and_then(|transform| {
            let (_, rest) = transform.split_once("translate(")?;
            let mut numbers = rest
                .trim_end_matches(')')
                .split(' ')
                .map(|number| number.parse::<f64>().unwrap());
            Some((numbers.next()?, numbers.next().unwrap_or(0.0)))
        })
        .unwrap_or_default();
    (number("x") + moved.0, number("y") + moved.1)
}

/// The first element whose text has `mark` in its start tag.
fn element<'s>(svg: &'s str, mark: &str) -> &'s str {
    let at = svg.find(mark).unwrap_or_else(|| panic!("no {mark}: {svg}"));
    let start = svg[..=at].rfind('<').unwrap();
    &svg[start..start + svg[start..].find('>').unwrap()]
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

/// A picture of 40 by 40 points.
fn picture(blip: &str, properties: &str) -> String {
    format!(
        r#"<a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId2">{blip}</a:blip></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="508000" cy="508000"/></a:xfrm><a:prstGeom prst="rect"/>{properties}</pic:spPr></pic:pic></a:graphicData></a:graphic>"#
    )
}

fn inline(graphic: &str) -> String {
    format!(
        r#"<w:r><w:drawing><wp:inline><wp:extent cx="508000" cy="508000"/>{graphic}</wp:inline></w:drawing></w:r>"#
    )
}

/// A cyan shape that floats, `height` points high and 100 wide.
fn floating(attributes: &str, place: &str, effects: &str, wrap: &str, height: u32) -> String {
    let height = height * 12_700;
    format!(
        r#"<w:r><w:drawing><wp:anchor {attributes}>{place}<wp:extent cx="1270000" cy="{height}"/><wp:effectExtent {effects}/>{wrap}<a:graphic><a:graphicData><wps:wsp><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="{height}"/></a:xfrm><a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="12BFD8"/></a:solidFill></wps:spPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#
    )
}

const AT_PARAGRAPH: &str = r#"<wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>"#;
const AT_MARGIN: &str = r#"<wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>"#;
const NO_EFFECTS: &str = r#"l="0" t="0" r="0" b="0""#;

fn shape(svg: &str) -> (f64, f64) {
    place(element(svg, "#12BFD8"))
}

#[test]
fn a_drawing_that_text_goes_round_is_not_behind_it() {
    let around = floating(
        r#"behindDoc="1""#,
        AT_PARAGRAPH,
        NO_EFFECTS,
        "<wp:wrapSquare/>",
        20,
    );
    let under = around.replace("wrapSquare", "wrapNone");
    let order = |drawing: &str| {
        let svg = page(&(paragraph("上") + &format!("<w:p>{drawing}</w:p>") + &paragraph("下")));
        svg.find("#12BFD8").unwrap() < svg.find(">上<").unwrap()
    };
    assert!(!order(&around));
    assert!(order(&under));
}

#[test]
fn a_drawing_hangs_above_the_space_before_its_paragraph() {
    let drawing = floating("", AT_PARAGRAPH, NO_EFFECTS, "<wp:wrapNone/>", 20);
    let svg = page(&format!(
        r#"{}<w:p><w:pPr><w:spacing w:before="400"/></w:pPr>{drawing}<w:r><w:t>下</w:t></w:r></w:p>"#,
        paragraph("上")
    ));
    assert!(close(shape(&svg).1, 50.0 + LINE), "{:?}", shape(&svg));
    let gap = position(&svg, "下").1 - position(&svg, "上").1;
    assert!(close(gap, LINE + 20.0), "{gap}");
}

#[test]
fn what_a_drawing_adds_around_itself_counts_in_where_it_is_aligned() {
    let aligned = |horizontal: &str, vertical: &str| {
        let place = format!(
            r#"<wp:positionH relativeFrom="margin"><wp:align>{horizontal}</wp:align></wp:positionH><wp:positionV relativeFrom="margin"><wp:align>{vertical}</wp:align></wp:positionV>"#
        );
        let effects = r#"l="127000" t="63500" r="254000" b="25400""#;
        let drawing = floating("", &place, effects, "<wp:wrapNone/>", 20);
        shape(&page(&format!("<w:p>{drawing}</w:p>")))
    };
    let left = aligned("left", "top");
    assert!(close(left.0, 60.0) && close(left.1, 55.0), "{left:?}");
    let right = aligned("right", "bottom");
    assert!(close(right.0, 230.0) && close(right.1, 228.0), "{right:?}");
    let middle = aligned("center", "center");
    assert!(
        close(middle.0, 145.0) && close(middle.1, 141.5),
        "{middle:?}"
    );
}

#[test]
fn a_drawing_that_does_not_fit_takes_its_paragraph_to_the_next_page() {
    let drawing = floating("", AT_PARAGRAPH, NO_EFFECTS, "<wp:wrapSquare/>", 30);
    // Fourteen lines and a half leave room for one more line, not for it.
    let body = paragraphs("行", 14) + &format!("<w:p>{drawing}<w:r><w:t>後</w:t></w:r></w:p>");
    let pages = pages(&body);
    assert_eq!(pages.len(), 2);
    assert!(close(shape(&pages[1]).1, 50.0), "{:?}", shape(&pages[1]));
    assert!(pages[1].contains(">後<"));
    // One that lies over the text stays.
    let over = body.replace("wrapSquare", "wrapNone");
    assert_eq!(self::pages(&over).len(), 1);
}

#[test]
fn a_drawing_that_would_push_its_own_paragraph_away_goes_with_it() {
    let drawing = floating("", AT_MARGIN, NO_EFFECTS, "<wp:wrapTopAndBottom/>", 100);
    // The ten lines before it do not fit below the drawing, so that it cannot
    // stand on their page.
    let body = paragraphs("行", 10) + &format!("<w:p>{drawing}<w:r><w:t>後</w:t></w:r></w:p>");
    let pages = pages(&body);
    assert_eq!(pages.len(), 2);
    assert!(close(
        position(&pages[0], "行2").1 - position(&pages[0], "行1").1,
        LINE
    ));
    assert!(!pages[0].contains("#12BFD8"));
    assert!(pages[1].contains("#12BFD8") && pages[1].contains(">後<"));
}

#[test]
fn the_mark_of_a_section_takes_no_line_for_what_hangs_on_it() {
    let drawing = floating("", AT_PARAGRAPH, NO_EFFECTS, "<wp:wrapNone/>", 20);
    let end = format!(
        r#"<w:p><w:pPr><w:spacing w:before="200" w:after="200"/><w:sectPr><w:type w:val="continuous"/>{PAGE}</w:sectPr></w:pPr>{drawing}</w:p>"#
    );
    let pages = pages_with(
        &(paragraph("前") + &end + &paragraph("後")),
        r#"<w:type w:val="continuous"/>"#,
        &[],
    );
    let gap = position(&pages[0], "後").1 - position(&pages[0], "前").1;
    assert!(close(gap, LINE), "{gap}");
    assert!(close(shape(&pages[0]).1, 50.0 + LINE));
}

fn text_box(body: &str, content: &str, height: u32) -> String {
    let height = height * 12_700;
    format!(
        r#"<w:p><w:r><w:drawing><wp:anchor>{AT_PARAGRAPH}<wp:extent cx="1270000" cy="{height}"/><wp:wrapNone/><a:graphic><a:graphicData><wps:wsp><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="{height}"/></a:xfrm><a:prstGeom prst="rect"/></wps:spPr><wps:txbx><w:txbxContent>{content}</w:txbxContent></wps:txbx><wps:bodyPr lIns="0" tIns="0" rIns="0" bIns="0">{body}</wps:bodyPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r></w:p>"#
    )
}

#[test]
fn lines_that_start_below_a_text_box_are_not_seen() {
    let svg = page(&text_box("", &paragraphs("箱", 5), 30));
    assert!(svg.contains(">箱2<") && svg.contains(">箱3<"));
    // They are kept for whoever searches or listens, behind a clip.
    let (seen, below) = svg.rsplit_once("docx-below-box-").unwrap();
    assert!(!seen.contains(">箱4<") && below.contains(">箱4<"), "{svg}");
    // The third one is cut where the box ends.
    assert!(svg.contains("docx-cell-clip"));
    // A box that grows with its text shows all of it.
    let grown = page(&text_box("<a:spAutoFit/>", &paragraphs("箱", 5), 30));
    assert!(grown.contains(">箱5<"));
}

#[test]
fn word_art_fills_its_box() {
    let warped = r#"<a:prstTxWarp prst="textPlain"/>"#;
    let svg = page(&text_box(warped, &paragraph("芸術"), 60));
    let transform = attribute(texts(&svg, "芸術")[0], "transform").unwrap();
    let numbers = transform
        .trim_start_matches("matrix(")
        .trim_end_matches(')')
        .split(' ')
        .map(|number| number.parse::<f64>().unwrap())
        .collect::<Vec<_>>();
    // Two characters of 10 points over 100 points.
    assert!((numbers[0] - 5.0).abs() < 0.05, "{transform}");
    assert!(numbers[3] > 6.0, "{transform}");
    // Text along a curve is not stretched.
    let curved = warped.replace("textPlain", "textArchUp");
    let svg = page(&text_box(&curved, &paragraph("芸術"), 60));
    assert!(
        !attribute(texts(&svg, "芸術")[0], "transform")
            .unwrap_or_default()
            .contains("matrix")
    );
}

#[test]
fn a_picture_in_a_text_box_stands_in_its_line() {
    let floating = format!(
        r#"<w:r><w:drawing><wp:anchor>{AT_MARGIN}<wp:extent cx="508000" cy="508000"/><wp:wrapSquare/>{}</wp:anchor></w:drawing></w:r>"#,
        picture("", "")
    );
    let content = format!("<w:p>{floating}</w:p>{}", paragraph("下"));
    let svg = page(&text_box("", &content, 100));
    // The line is as high as the picture.
    let y = position(&svg, "下").1;
    assert!(y > 50.0 + 40.0 && y < 50.0 + 40.0 + LINE, "{y}");
}

#[test]
fn the_last_page_of_columns_is_balanced() {
    let first = format!(
        r#"<w:p><w:pPr><w:sectPr>{PAGE}<w:cols w:num="2" w:space="200"/></w:sectPr></w:pPr><w:r><w:t>終</w:t></w:r></w:p>"#
    );
    // Fifteen lines fill a column, and ten are left for the second page.
    let body = paragraphs("行", 39) + &first + &paragraph("後");
    let pages = pages_with(&body, r#"<w:type w:val="continuous"/>"#, &[]);
    assert_eq!(pages.len(), 2);
    let (top, next) = (position(&pages[1], "行31"), position(&pages[1], "行36"));
    assert!(
        close(top.1, next.1) && next.0 > top.0 + 50.0,
        "{top:?} {next:?}"
    );
    let after = position(&pages[1], "後").1;
    assert!((after - top.1 - 5.0 * LINE).abs() < 0.5, "{after} {top:?}");
}

#[test]
fn a_section_can_stand_in_the_middle_of_its_page() {
    let set = |align: &str| {
        let section = format!(r#"<w:vAlign w:val="{align}"/>"#);
        position(&pages_with(&paragraph("表紙"), &section, &[])[0], "表紙").1
    };
    let free = 200.0 - LINE;
    assert!(close(set("center") - set("top"), free / 2.0));
    assert!(close(set("bottom") - set("top"), free));
}

#[test]
fn a_picture_is_recoloured_as_word_does() {
    let drawn = |blip: &str| page(&format!("<w:p>{}</w:p>", inline(&picture(blip, ""))));
    // "Washout": lighter, with less contrast.
    let svg = drawn(r#"<a:lum bright="70000" contrast="-70000"/>"#);
    let slope = attribute(element(&svg, "<feFuncR"), "slope").unwrap();
    assert!(close(slope.parse().unwrap(), 0.3), "{slope}");
    let intercept = attribute(element(&svg, "<feFuncR"), "intercept").unwrap();
    assert!(
        (intercept.parse::<f64>().unwrap() - 0.805).abs() < 0.01,
        "{intercept}"
    );
    assert!(drawn(r#"<a:biLevel thresh="50000"/>"#).contains("slope=\"255\""));
}

#[test]
fn the_edges_of_a_picture_fade() {
    let soft = r#"<a:effectLst><a:softEdge rad="76200"/></a:effectLst>"#;
    let svg = page(&format!("<w:p>{}</w:p>", inline(&picture("", soft))));
    let eroded = element(&svg, "<feMorphology");
    assert_eq!(attribute(eroded, "operator").unwrap(), "erode");
    assert!(close(
        attribute(eroded, "radius").unwrap().parse().unwrap(),
        5.52
    ));
    let blur = attribute(element(&svg, "<feGaussianBlur"), "stdDeviation").unwrap();
    assert!(close(blur.parse().unwrap(), 2.0), "{blur}");
    // None of no width.
    let svg = page(&format!(
        "<w:p>{}</w:p>",
        inline(&picture("", &soft.replace("76200", "0")))
    ));
    assert!(!svg.contains("<filter"));
}

const REFLECTED: &str = r#"<a:effectLst><a:reflection stA="50000" endPos="50000" dist="25400" dir="5400000" sy="-100000"/></a:effectLst>"#;

#[test]
fn a_picture_is_reflected_below_itself() {
    let place = format!(
        r#"<w:p><w:r><w:drawing><wp:anchor>{AT_PARAGRAPH}<wp:extent cx="508000" cy="508000"/><wp:wrapNone/>{}</wp:anchor></w:drawing></w:r></w:p>"#,
        picture("", REFLECTED)
    );
    let svg = page(&place);
    let images = svg
        .match_indices("data-content-kind=\"reflection\"")
        .count();
    assert_eq!(images, 1, "{svg}");
    // Upside down, its first line two points below the picture's last.
    let transform = attribute(element(&svg, "\"reflection\""), "transform").unwrap();
    assert!(transform.contains("-1"), "{transform}");
    assert!(svg.contains("<mask "));
    assert!(svg.contains("stop-opacity=\"0.5\""));
    // Nothing cuts what floats.
    assert!(!svg.contains("docx-effects-"));
}

#[test]
fn what_an_effect_adds_in_the_text_ends_with_the_paragraph() {
    let svg = page(&format!(
        r#"<w:p><w:pPr><w:spacing w:after="120"/></w:pPr>{}</w:p>{}"#,
        inline(&picture("", REFLECTED)),
        paragraph("下")
    ));
    let clip = svg.find("<clipPath id=\"docx-effects-").expect("a clip");
    let d = attribute(&svg[clip..], "d").unwrap();
    // From the top of the text over the picture and the space after it.
    let numbers = d
        .split(|character: char| !(character.is_ascii_digit() || ".-".contains(character)))
        .filter_map(|number| number.parse::<f64>().ok())
        .collect::<Vec<_>>();
    assert!(numbers.iter().any(|number| close(*number, 50.0)), "{d}");
    assert!(
        numbers
            .iter()
            .any(|number| close(*number, 96.0) || close(*number, 46.0)),
        "{d}"
    );
}

#[test]
fn a_picture_in_a_line_of_a_fixed_height_is_cut() {
    let set = |rule: &str| {
        page(&format!(
            r#"<w:p><w:pPr><w:spacing w:line="400" w:lineRule="{rule}"/></w:pPr>{}</w:p>"#,
            inline(&picture("", ""))
        ))
    };
    assert!(set("exact").contains("docx-effects-"));
    assert!(!set("atLeast").contains("docx-effects-"));
}

#[test]
fn a_line_is_drawn_double() {
    let lined = |compound: &str| {
        let line = format!(
            r#"<a:ln w="76200" cmpd="{compound}"><a:solidFill><a:srgbClr val="123456"/></a:solidFill></a:ln>"#
        );
        let svg = page(&format!("<w:p>{}</w:p>", inline(&picture("", &line))));
        svg.matches("#123456").count()
    };
    assert_eq!(lined("sng"), 1);
    assert!(lined("dbl") >= 1);
    let svg = page(&format!(
        "<w:p>{}</w:p>",
        inline(&picture(
            "",
            r#"<a:ln w="76200" cmpd="dbl"><a:solidFill><a:srgbClr val="123456"/></a:solidFill></a:ln>"#
        ))
    ));
    // Neither of the two is as wide as the whole.
    assert!(!svg.contains("stroke-width=\"6\""), "{svg}");
}

#[test]
fn a_shape_of_old_word_is_filled_with_a_picture() {
    let filled = |kind: &str| {
        page(&format!(
            r#"<w:p><w:r><w:pict><v:rect style="width:60pt;height:30pt" stroked="f"><v:fill r:id="rId2" type="{kind}"/></v:rect></w:pict></w:r></w:p>"#
        ))
    };
    let svg = filled("frame");
    let image = element(&svg, "data-content-kind=\"shape-image\"");
    assert_eq!(attribute(image, "width").unwrap(), "60");
    assert_eq!(attribute(image, "height").unwrap(), "30");
    assert!(filled("tile").contains("<pattern "));
}

#[test]
fn the_pictures_of_smart_art_are_found() {
    let graphic = r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="1270000" cy="1270000"/><a:graphic><a:graphicData><dgm:relIds r:dm="data"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let drawing = r#"<dsp:drawing xmlns:dsp="dsp" xmlns:a="a" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><dsp:spTree><dsp:sp modelId="1"><dsp:nvSpPr><dsp:cNvPr id="1" name="p"/></dsp:nvSpPr><dsp:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="508000" cy="508000"/></a:xfrm><a:prstGeom prst="ellipse"/><a:blipFill><a:blip r:embed="own"/><a:stretch><a:fillRect l="-25000" r="-25000"/></a:stretch></a:blipFill></dsp:spPr></dsp:sp></dsp:spTree></dsp:drawing>"#;
    let svg = pages_with(
        graphic,
        "",
        &[
            (
                "word/diagrams/data.xml",
                r#"<dgm:dataModel xmlns:dgm="dgm"><dsp:dataModelExt xmlns:dsp="dsp" relId="drawn"/></dgm:dataModel>"#,
            ),
            ("word/diagrams/drawing.xml", drawing),
            (
                "word/diagrams/_rels/drawing.xml.rels",
                r#"<Relationships><Relationship Id="own" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/></Relationships>"#,
            ),
        ],
    )
    .remove(0);
    // Wider than its circle by a quarter of it at each side.
    let image = element(&svg, "data-content-kind=\"shape-image\"");
    assert_eq!(attribute(image, "width").unwrap(), "60", "{image}");
}

fn decorated(properties: &str) -> String {
    page(&format!(
        "<w:p><w:r><w:rPr>{properties}</w:rPr><w:t>字</w:t></w:r><w:r><w:t>後</w:t></w:r></w:p>"
    ))
}

#[test]
fn letters_are_outlined_shaded_and_embossed() {
    let plain = position(&page(&paragraph("字後")), "字後");
    let svg = decorated("<w:outline/>");
    let text = texts(&svg, "字")[0];
    assert!(text.contains("fill=\"none\"") && text.contains("stroke=\"#000000\""));
    // The text after it stays where it was, without any of it.
    let after = texts(&svg, "後")[0];
    assert!(!after.contains("stroke=\"#"), "{after}");
    assert!(close(position(&svg, "後").0, plain.0 + 10.0));

    assert!(decorated("<w:shadow/>").contains("#C0C0C0"));
    assert!(!decorated(r#"<w:shadow w:val="0"/>"#).contains("#C0C0C0"));

    for (effect, side) in [("emboss", -1.0), ("imprint", 1.0)] {
        let svg = decorated(&format!("<w:{effect}/>"));
        let copies = texts(&svg, "字");
        assert_eq!(copies.len(), 3);
        assert!(copies[0].contains("#999999"), "{}", copies[0]);
        assert!(close(place(copies[1]).1 - place(copies[0]).1, 2.0 * side));
        assert!(close(place(copies[2]).1 - place(copies[0]).1, side));
        // Only one of them is read.
        assert_eq!(svg.matches("aria-hidden=\"true\"").count(), 2);
    }
}

#[test]
fn letters_have_the_effects_of_newer_word() {
    let theme = r#"<a:theme xmlns:a="a"><a:themeElements><a:clrScheme name="x"><a:accent1><a:srgbClr val="804020"/></a:accent1></a:clrScheme></a:themeElements></a:theme>"#;
    let run = r#"<w:p><w:r><w:rPr><w14:shadow w14:blurRad="25400" w14:dist="38100" w14:dir="5400000" w14:sx="100000" w14:sy="100000"><w14:srgbClr w14:val="445566"><w14:alpha w14:val="60000"/></w14:srgbClr></w14:shadow><w14:textOutline w14:w="12700"><w14:solidFill><w14:schemeClr w14:val="accent1"/></w14:solidFill></w14:textOutline><w14:textFill><w14:gradFill><w14:gsLst><w14:gs w14:pos="0"><w14:srgbClr w14:val="FF0000"/></w14:gs><w14:gs w14:pos="100000"><w14:srgbClr w14:val="0000FF"/></w14:gs></w14:gsLst><w14:lin w14:ang="5400000"/></w14:gradFill></w14:textFill></w:rPr><w:t>字</w:t></w:r></w:p>"#;
    let svg = pages_with(run, "", &[("word/theme/theme1.xml", theme)]).remove(0);
    assert!(svg.contains("stroke=\"#804020\""), "{svg}");
    assert!(svg.contains("<linearGradient "));
    // Word writes how much of a colour is not seen.
    assert!(
        svg.contains("flood-color=\"#445566\" flood-opacity=\"0.4\""),
        "{svg}"
    );
    // What is in the effects is none of the run's own.
    let plain = decorated(r#"<w14:glow w14:rad="0"><w14:srgbClr w14:val="FF0000"/></w14:glow>"#);
    assert!(!plain.contains("<filter") && !plain.contains("FF0000"));
}

#[test]
fn the_page_has_a_background() {
    let with = |background: &str, shown: &str| {
        pages_with(
            &format!("{background}<w:body>{}", paragraph("文")),
            "",
            &[
                (
                    "word/settings.xml",
                    &format!(r#"<w:settings xmlns:w="w">{shown}</w:settings>"#),
                ),
                (
                    "word/theme/theme1.xml",
                    r#"<a:theme xmlns:a="a"><a:themeElements><a:clrScheme name="x"><a:accent1><a:srgbClr val="12BFD8"/></a:accent1></a:clrScheme></a:themeElements></a:theme>"#,
                ),
            ],
        )
        .remove(0)
    };
    let shown = "<w:displayBackgroundShape/>";
    let svg = with(r#"<w:background w:color="ABCDEF"/>"#, shown);
    assert!(svg.find("#ABCDEF").unwrap() < svg.find(">文<").unwrap());
    // Word shows it only where the settings say so.
    assert!(!with(r#"<w:background w:color="ABCDEF"/>"#, "").contains("#ABCDEF"));
    let tinted = with(
        r#"<w:background w:color="FFFFFF" w:themeColor="accent1" w:themeTint="80"/>"#,
        shown,
    );
    assert!(
        tinted.contains("#7FE6F4"),
        "{}",
        &tinted[tinted.find("<path").unwrap()..]
    );
    let waves = with(
        r##"<w:background w:color="FFFFFF"><v:background fillcolor="white"><v:fill color2="#12BFD8" type="gradient"/></v:background></w:background>"##,
        shown,
    );
    assert!(waves.contains("<pattern ") && waves.contains("#12BFD8"));
    let stretched = with(
        r#"<w:background w:color="FFFFFF"><v:background><v:fill r:id="rId2" type="frame"/></v:background></w:background>"#,
        shown,
    );
    let image = element(&stretched, "data-content-kind=\"page-background\"");
    assert_eq!(attribute(image, "width").unwrap(), "400");
}

#[test]
fn one_box_stands_around_paragraphs_of_different_colours() {
    let boxed = |color: &str, between: &str, text: &str| {
        let side = |name: &str| {
            format!(r#"<w:{name} w:val="single" w:sz="8" w:space="1" w:color="000000"/>"#)
        };
        format!(
            r#"<w:p><w:pPr><w:pBdr>{}{}{}{}{between}</w:pBdr><w:shd w:val="clear" w:fill="{color}"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#,
            side("top"),
            side("left"),
            side("bottom"),
            side("right")
        )
    };
    let between = r#"<w:between w:val="single" w:sz="8" w:space="8" w:color="FF0000"/>"#;
    let gap = |one: &str, other: &str| {
        let svg = page(&(boxed("FFDD66", one, "一") + &boxed("99CCEE", other, "二")));
        let gap = position(&svg, "二").1 - position(&svg, "一").1;
        (gap, svg.contains("#FF0000"))
    };
    let (apart, drawn) = gap("", "");
    assert!(close(apart, LINE) && !drawn, "{apart}");
    // The line is the upper one's, with its space below, and the lower one's
    // space stands above it.
    let (apart, drawn) = gap(between, between);
    assert!(close(apart, LINE + 17.0) && drawn, "{apart}");
    let (apart, drawn) = gap(between, "");
    assert!(close(apart, LINE + 9.0) && drawn, "{apart}");
    let (apart, drawn) = gap("", between);
    assert!(close(apart, LINE + 8.0) && !drawn, "{apart}");
}

#[test]
fn a_table_with_too_little_room_keeps_its_pictures_whole() {
    let cell = |content: &str| {
        format!(r#"<w:tc><w:tcPr><w:tcW w:w="8000" w:type="dxa"/></w:tcPr>{content}</w:tc>"#)
    };
    let wide = picture("", "").replace("508000", "3175000");
    let wide = format!(
        r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="3175000" cy="508000"/>{wide}</wp:inline></w:drawing></w:r></w:p>"#
    );
    let body = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="8000"/><w:gridCol w:w="8000"/></w:tblGrid><w:tr>{}{}</w:tr></w:tbl>{}"#,
        cell(&wide),
        cell(&paragraph("右")),
        paragraph("後")
    );
    let x = position(&page(&body), "右").0;
    // 250 points of the 300 are the picture's.
    assert!(x > 300.0, "{x}");
}

#[test]
fn list_items_start_with_a_picture() {
    let numbering = r#"<w:numbering xmlns:w="w" xmlns:v="v" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:numPicBullet w:numPicBulletId="0"><w:pict><v:shape style="width:12pt;height:12pt"><v:imagedata r:id="bullet"/></v:shape></w:pict></w:numPicBullet><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/><w:lvlPicBulletId w:val="0"/><w:pPr><w:ind w:left="400" w:hanging="400"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
    let item = r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>項目</w:t></w:r></w:p>"#;
    let svg = pages_with(
        item,
        "",
        &[
            ("word/numbering.xml", numbering),
            (
                "word/_rels/numbering.xml.rels",
                r#"<Relationships><Relationship Id="bullet" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/></Relationships>"#,
            ),
        ],
    )
    .remove(0);
    assert!(!svg.contains('•'), "{svg}");
    let image = element(&svg, "data:image/png");
    assert!(
        close(attribute(image, "width").unwrap().parse().unwrap(), 9.0),
        "{image}"
    );
    assert!(close(position(&svg, "項目").0, 70.0));
}

#[test]
fn text_follows_a_picture_as_wide_as_the_indent_hangs() {
    let numbering = r#"<w:numbering xmlns:w="w" xmlns:v="v" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:numPicBullet w:numPicBulletId="0"><w:pict><v:shape style="width:12pt;height:12pt"><v:imagedata r:id="bullet"/></v:shape></w:pict></w:numPicBullet><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/><w:lvlPicBulletId w:val="0"/><w:pPr><w:ind w:left="360" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
    let item = r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr><w:rPr><w:sz w:val="40"/></w:rPr></w:pPr><w:r><w:rPr><w:sz w:val="40"/></w:rPr><w:t>項目</w:t></w:r></w:p>"#;
    let related = r#"<Relationships><Relationship Id="bullet" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/></Relationships>"#;
    let svg = pages_with(
        item,
        "",
        &[
            ("word/numbering.xml", numbering),
            ("word/_rels/numbering.xml.rels", related),
        ],
    )
    .remove(0);
    assert!(close(position(&svg, "項目").0, 68.0), "{svg}");
}

#[test]
fn what_the_selection_pane_hides_is_not_drawn() {
    let with = |hidden: &str| {
        let object = floating("", AT_MARGIN, NO_EFFECTS, "<wp:wrapNone/>", 40).replace(
            "<wp:wrapNone/>",
            &format!(r#"<wp:wrapNone/><wp:docPr id="1" name="logo"{hidden}/>"#),
        );
        page(&format!("<w:p>{object}</w:p>"))
    };
    assert!(with("").contains("#12BFD8"));
    assert!(!with(r#" hidden="1""#).contains("#12BFD8"));
}

#[test]
fn what_is_turned_on_its_side_is_aligned_by_the_room_it_takes() {
    // 100 points wide and 40 high before it is turned.
    let place_at = |across: &str| {
        let place = format!(
            r#"<wp:positionH relativeFrom="margin">{across}</wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>"#
        );
        let object = floating("", &place, NO_EFFECTS, "<wp:wrapNone/>", 40)
            .replace("<a:xfrm>", r#"<a:xfrm rot="5400000">"#);
        let today = r#"<w:settings xmlns:w="w"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#;
        let body = format!("<w:p>{object}</w:p>");
        let svg = pages_with(&body, "", &[("word/settings.xml", today)]).remove(0);
        attribute(element(&svg, "#12BFD8"), "transform")
            .unwrap()
            .to_owned()
    };
    // Its right side stands at 120 points when its upright box starts at the
    // margin, which is at 50, and at 90 when it starts there itself.
    assert_eq!(
        place_at("<wp:posOffset>0</wp:posOffset>"),
        "matrix(0 1 -1 0 120 20)"
    );
    assert_eq!(
        place_at("<wp:align>left</wp:align>"),
        "matrix(0 1 -1 0 90 20)"
    );
}

#[test]
fn a_cropped_picture_with_a_shadow_stays_in_its_outline() {
    let oval = r#"<a:ln w="25400"><a:solidFill><a:srgbClr val="333333"/></a:solidFill></a:ln><a:effectLst><a:outerShdw blurRad="25400" dist="25400" dir="5400000"><a:srgbClr val="000000"/></a:outerShdw></a:effectLst>"#;
    let graphic = picture("", oval).replace("prst=\"rect\"", "prst=\"ellipse\"");
    let svg = page(&(paragraphs("行", 5) + &format!("<w:p>{}</w:p>", inline(&graphic))));
    // One shadow for the picture and its line.
    assert_eq!(svg.matches("filter=\"url(").count(), 1, "{svg}");
    let group = &svg[svg.find("filter=\"url(").unwrap()..];
    let group = &group[..group.rfind("</g>").unwrap()];
    assert!(
        group.contains("<image ") && group.contains("#333333"),
        "{group}"
    );
    // The group itself is not moved: the clip of what is in it stands where
    // the page has it.
    let start = svg[..svg.find("filter=\"url(").unwrap()]
        .rfind("<g")
        .unwrap();
    assert!(
        !svg[start..start + 200]
            .split('>')
            .next()
            .unwrap()
            .contains("transform")
    );
}

#[test]
fn nonsense_in_effects_does_no_harm() {
    let effects = [
        r#"<a:effectLst><a:softEdge rad="999999999999999999999"/></a:effectLst>"#,
        r#"<a:effectLst><a:softEdge/><a:reflection/></a:effectLst>"#,
        r#"<a:effectLst><a:reflection stA="-5" endPos="NaN" dist="1e400" sy="0"/></a:effectLst>"#,
        r#"<a:ln w="999999999" cmpd="tri"><a:solidFill><a:srgbClr val="x"/></a:solidFill></a:ln>"#,
        r#"<a:ln w="1" cmpd="nothing"/>"#,
    ];
    for effect in effects {
        let svg = page(&format!("<w:p>{}</w:p>", inline(&picture("", effect))));
        assert!(!svg.contains("NaN") && !svg.contains("inf"), "{effect}");
    }
    for effect in [
        r#"<w14:textFill><w14:gradFill><w14:gsLst><w14:gs/></w14:gsLst></w14:gradFill></w14:textFill>"#,
        r#"<w14:shadow w14:sx="0" w14:dist="NaN"/>"#,
        r#"<w14:textOutline w14:w="-4"><w14:solidFill/></w14:textOutline>"#,
        r#"<w14:schemeClr w14:val="accent1"/>"#,
    ] {
        let svg = decorated(effect);
        assert!(svg.contains('字') && !svg.contains("NaN"), "{effect}");
    }
    let filled = r#"<w:p><w:r><w:pict><v:rect style="width:60pt;height:30pt"><v:fill r:id="none" type="frame"/></v:rect></w:pict></w:r></w:p>"#;
    assert!(page(filled).contains("<svg"));
}

const TOP_AND_BOTTOM: &str = "<wp:wrapTopAndBottom/>";

fn floats(place: &str, height: u32) -> String {
    floating("", place, NO_EFFECTS, "<wp:wrapNone/>", height)
}

fn at(horizontal: &str, vertical: &str) -> String {
    format!(
        r#"<wp:positionH relativeFrom="margin">{horizontal}</wp:positionH><wp:positionV {vertical}</wp:positionV>"#
    )
}

const LEFT: &str = "<wp:posOffset>0</wp:posOffset>";

#[test]
fn a_drawing_after_a_page_break_is_on_the_next_page() {
    let broken = |text: &str| {
        let svgs = pages(&format!(
            r#"<w:p><w:r><w:t>before</w:t></w:r><w:r><w:br w:type="page"/></w:r>{}<w:r><w:t>{text}</w:t></w:r></w:p>{}"#,
            floats(AT_PARAGRAPH, 20),
            paragraph("last")
        ));
        assert_eq!(svgs.len(), 2);
        svgs.iter().position(|svg| svg.contains("#12BFD8")).unwrap()
    };
    assert_eq!(broken("after"), 1);
    // With nothing after it, it stays with the text before the break.
    assert_eq!(broken(""), 0);
}

#[test]
fn a_hidden_paragraph_of_drawings_takes_no_line() {
    let hidden = format!(
        r#"<w:p><w:pPr><w:rPr><w:vanish/></w:rPr></w:pPr>{}</w:p>"#,
        floats(AT_PARAGRAPH, 20)
    );
    let svg = page(&format!("{}{hidden}{}", paragraph("one"), paragraph("two")));
    let (one, two) = (position(&svg, "one").1, position(&svg, "two").1);
    assert!(close(two - one, LINE), "{one} {two}");
    // And it goes along to the page of the next paragraph.
    let svgs = pages(&format!(
        "{}{hidden}{}",
        paragraphs("line", 15),
        paragraph("two")
    ));
    assert!(svgs[1].contains("#12BFD8"), "{}", svgs[0]);
}

#[test]
fn paragraphs_kept_together_count_the_drawings_between_them() {
    let kept = |place: &str, wrap: &str| {
        let svgs = pages(&format!(
            r#"{}<w:p><w:pPr><w:keepNext/></w:pPr>{}<w:r><w:t>heading</w:t></w:r></w:p>{}"#,
            paragraphs("line", 11),
            floating("", place, NO_EFFECTS, wrap, 30),
            paragraph("text")
        ));
        svgs[0].contains(">heading<")
    };
    // 57 points are left for a line, 30 points of drawing and a line.
    assert!(kept(AT_PARAGRAPH, TOP_AND_BOTTOM));
    let below = at(
        LEFT,
        r#"relativeFrom="paragraph"><wp:posOffset>254000</wp:posOffset>"#,
    );
    assert!(kept(&below, "<wp:wrapNone/>"));
    assert!(!kept(&below, TOP_AND_BOTTOM));
}

#[test]
fn a_drawing_on_the_inner_side_changes_edges_with_the_page() {
    let inside = at(LEFT, r#"relativeFrom="page"><wp:align>inside</wp:align>"#);
    let svgs = pages(&format!(
        r#"<w:p>{0}<w:r><w:t>one</w:t></w:r></w:p><w:p><w:pPr><w:pageBreakBefore/></w:pPr>{0}<w:r><w:t>two</w:t></w:r></w:p>"#,
        floats(&inside, 20)
    ));
    // Half as far from the edge as the header and the footer.
    assert!(close(shape(&svgs[0]).1, 5.0), "{}", shape(&svgs[0]).1);
    assert!(
        close(shape(&svgs[1]).1, 300.0 - 5.0 - 20.0),
        "{}",
        shape(&svgs[1]).1
    );
}

#[test]
fn a_place_in_hundredths_of_the_page_is_read() {
    let choice = r#"<mc:AlternateContent><mc:Choice Requires="wp14"><wp:positionV relativeFrom="page"><wp14:pctPosVOffset>20000</wp14:pctPosVOffset></wp:positionV></mc:Choice><mc:Fallback><wp:positionV relativeFrom="page"><wp:posOffset>127000</wp:posOffset></wp:positionV></mc:Fallback></mc:AlternateContent>"#;
    let place = format!(r#"<wp:positionH relativeFrom="margin">{LEFT}</wp:positionH>{choice}"#);
    let svg = page(&format!(
        "<w:p>{}<w:r><w:t>one</w:t></w:r></w:p>",
        floats(&place, 20)
    ));
    assert!(close(shape(&svg).1, 60.0), "{}", shape(&svg).1);
}

fn table(width: u32, content: &str) -> String {
    format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="{width}" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr><w:tblGrid><w:gridCol w:w="{width}"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/></w:tcPr>{content}</w:tc></w:tr></w:tbl>"#
    )
}

#[test]
fn a_drawing_in_a_cell_does_not_rise_above_it() {
    let placed = |vertical: &str| {
        let drawing = floating(
            r#"layoutInCell="1""#,
            &at(LEFT, vertical),
            NO_EFFECTS,
            "<wp:wrapNone/>",
            20,
        );
        let svg = page(&format!(
            "{}{}{}",
            paragraphs("line", 5),
            table(
                4000,
                &format!("<w:p>{drawing}<w:r><w:t>cell</w:t></w:r></w:p>")
            ),
            paragraph("last")
        ));
        shape(&svg).1
    };
    let top = 50.0 + 5.0 * LINE - 0.15;
    let found = placed(r#"relativeFrom="margin"><wp:align>top</wp:align>"#);
    assert!(close(found, top), "{found}");
}

#[test]
fn a_picture_wider_than_its_cell_is_cut_there() {
    let cut = |width: u32| {
        page(&format!(
            "{}{}",
            table(width, &format!("<w:p>{}</w:p>", inline(&picture("", "")))),
            paragraph("last")
        ))
        .contains("clip-path=\"url(#docx-effects-")
    };
    assert!(cut(600));
    assert!(!cut(2000));
}

#[test]
fn a_picture_has_its_border_around_it() {
    let bordered = |more: &str| {
        let svg = page(&format!(
            "{}<w:p>{}</w:p>",
            paragraph("one"),
            inline(&picture(
                "",
                &format!(
                    r#"<a:ln w="76200"><a:solidFill><a:srgbClr val="123456"/></a:solidFill></a:ln>{more}"#
                )
            ))
        ));
        (
            svg.contains("<g clip-path=\"url(#docx-effects-"),
            element(&svg, "#123456").to_owned(),
        )
    };
    // Its middle runs 3 points outside the picture.
    let (cut, flat) = bordered("");
    assert!(flat.contains(" d=\"M-3 -3L43 -3L43 43L-3 43Z\""), "{flat}");
    assert!(flat.contains("stroke-linejoin=\"round\""), "{flat}");
    // And what is above its paragraph is cut.
    assert!(cut, "{flat}");
    // That of a raised one lies over its edge.
    let bevel = r#"<a:sp3d><a:bevelT w="25400" h="25400"/></a:sp3d>"#;
    assert_eq!(bordered(bevel).1, flat);
    let (_, raised) = bordered(&format!("<a:scene3d/>{bevel}"));
    assert!(raised.contains(" d=\"M0 0"), "{raised}");
}

#[test]
fn a_gradient_to_the_sides_runs_in_rectangles() {
    let filled = |path: &str| {
        let graphic = picture("", "").replace(
            "<pic:blipFill><a:blip r:embed=\"rId2\"></a:blip></pic:blipFill>",
            "",
        );
        let shape = graphic.replace("pic:pic", "wps:wsp").replace(
            r#"<a:prstGeom prst="rect"/>"#,
            &format!(
                r#"<a:prstGeom prst="rect"/><a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst><a:path path="{path}"><a:fillToRect l="0" t="0" r="100000" b="100000"/></a:path></a:gradFill>"#
            ),
        );
        let shape = shape.replace("pic:spPr", "wps:spPr");
        page(&format!("<w:p>{}</w:p>", inline(&shape)))
    };
    let rectangles = filled("rect");
    assert!(rectangles.contains("<pattern "), "{rectangles}");
    assert!(!rectangles.contains("<radialGradient"), "{rectangles}");
    // Word runs circles from the middle, wherever they are to start.
    let circles = filled("circle");
    assert!(circles.contains("<radialGradient"), "{circles}");
    let gradient = element(&circles, "<radialGradient");
    let middle = |name| attribute(gradient, name).unwrap();
    assert_eq!(
        (middle("cx"), middle("cy")),
        ("20".to_owned(), "20".to_owned()),
        "{gradient}"
    );
}

fn old_shape(kind: &str, shape: &str) -> String {
    page(&format!(
        r##"<w:p><w:r><w:pict>{kind}<v:shape {shape} style="position:absolute;margin-left:0;margin-top:0;width:100pt;height:50pt;z-index:1" fillcolor="#12BFD8" strokecolor="#123456" strokeweight="2pt"/></w:pict></w:r><w:r><w:t>one</w:t></w:r></w:p>"##
    ))
}

#[test]
fn a_shape_of_old_word_follows_the_formulas_of_its_type() {
    let kind = r##"<v:shapetype id="_x0000_t999" coordsize="21600,21600" adj="5400" path="m@0,l21600,10800,@0,21600,,10800xe"><v:stroke joinstyle="miter"/><v:formulas><v:f eqn="val #0"/></v:formulas></v:shapetype>"##;
    let corners = |more: &str| {
        let svg = old_shape(kind, &format!(r##"type="#_x0000_t999" {more}"##));
        attribute(element(&svg, "#12BFD8"), "d").unwrap()
    };
    // The top corner is a quarter of the way along, or as the shape says.
    let usual = corners("");
    assert!(usual.starts_with("M25 0"), "{usual}");
    let own = corners(r#"adj="16200""#);
    assert!(own.starts_with("M75 0"), "{own}");
}

#[test]
fn a_line_of_old_word_turns_corners_as_its_type_says() {
    let kind = |join: &str| {
        format!(
            r#"<v:shapetype id="_x0000_t998" coordsize="21600,21600" path="m,l,21600r21600,l21600,xe">{join}</v:shapetype>"#
        )
    };
    let round = |join: &str| {
        old_shape(&kind(join), r##"type="#_x0000_t998""##).contains("stroke-linejoin=\"round\"")
    };
    assert!(round(""));
    assert!(!round(r#"<v:stroke joinstyle="miter"/>"#));
}
