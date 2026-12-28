//! Slides laid out the way PowerPoint lays them out. The positions these
//! tests expect follow from rules checked against PDFs that PowerPoint
//! exported from Japanese slide decks.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const THEME: &str = r#"<a:theme xmlns:a="a"><a:themeElements><a:clrScheme name="t"><a:dk1><a:srgbClr val="000000"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:accent5><a:srgbClr val="32A79D"/></a:accent5></a:clrScheme></a:themeElements></a:theme>"#;

/// The SVG of a slide with these shapes. Lengths in points, times 12,700.
fn slide(shapes: &str) -> String {
    slide_with(shapes, &[])
}

fn slide_with(shapes: &str, extra: &[(&str, &[u8])]) -> String {
    let slide = format!(
        r#"<p:sld xmlns:p="p" xmlns:a="a" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld></p:sld>"#
    );
    let relationships = |entries: &str| format!("<Relationships>{entries}</Relationships>");
    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let presentation_relationships = relationships(&format!(
        r#"<Relationship Id="rId1" Type="{office}/slide" Target="slides/slide1.xml"/><Relationship Id="rId2" Type="{office}/theme" Target="theme/theme1.xml"/>"#
    ));
    let slide_relationships = relationships(&format!(
        r#"<Relationship Id="rId1" Type="{office}/image" Target="../media/image1.tiff"/>"#
    ));
    let presentation = r#"<p:presentation xmlns:p="p" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/></p:presentation>"#;
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("ppt/presentation.xml", presentation.as_bytes()),
        (
            "ppt/_rels/presentation.xml.rels",
            presentation_relationships.as_bytes(),
        ),
        ("ppt/theme/theme1.xml", THEME.as_bytes()),
        ("ppt/slides/slide1.xml", slide.as_bytes()),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            slide_relationships.as_bytes(),
        ),
    ];
    entries.extend(extra);
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("slide.pptx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    for (name, content) in entries {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    fs::read_to_string(output.join("page-0001.svg")).unwrap()
}

fn emu(points: f64) -> i64 {
    (points * 12_700.0).round() as i64
}

/// A shape at `[x, y, width, height]` with this text body.
fn shape(frame: [f64; 4], properties: &str, body: &str) -> String {
    let [x, y, width, height] = frame.map(emu);
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="1" name="s"/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{width}" cy="{height}"/></a:xfrm>{properties}</p:spPr><p:txBody>{body}</p:txBody></p:sp>"#
    )
}

fn run(size: u32, text: &str) -> String {
    format!(r#"<a:r><a:rPr sz="{size}00"/><a:t>{text}</a:t></a:r>"#)
}

fn attribute(element: &str, name: &str) -> Option<String> {
    let (_, rest) = element.split_once(&format!(" {name}=\""))?;
    Some(rest.split('"').next()?.to_owned())
}

/// The `<text>` element that holds `text`.
fn element<'a>(svg: &'a str, text: &str) -> &'a str {
    let at = svg
        .find(&format!(">{text}</tspan>"))
        .unwrap_or_else(|| panic!("no {text}: {svg}"));
    &svg[svg[..at].rfind("<text ").unwrap()..at]
}

fn position(svg: &str, text: &str) -> (f64, f64) {
    let element = element(svg, text);
    let number = |name| attribute(element, name).unwrap().parse::<f64>().unwrap();
    (number("x"), number("y"))
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 0.05
}

/// The path of the first shape.
fn outline(svg: &str) -> String {
    attribute(svg.split("id=\"pptx-slide-1-1\"").nth(1).unwrap(), "d").unwrap()
}

#[test]
fn a_line_break_is_as_high_as_its_own_run_properties_say() {
    let line_break = r#"<a:br><a:rPr sz="1200"/></a:br>"#;
    let svg = slide(&shape(
        [100.0, 100.0, 300.0, 200.0],
        "",
        &format!(
            "<a:bodyPr/><a:p>{}{line_break}{line_break}{}</a:p>",
            run(12, "one"),
            run(12, "three")
        ),
    ));
    let (first, third) = (position(&svg, "one"), position(&svg, "three"));
    // Two lines of 1.2 times 12 points, not of the default 18.
    assert!(close(third.1 - first.1, 28.8), "{first:?} {third:?}");
    assert!(close(first.0, 107.2), "{first:?}");
}

#[test]
fn numbered_paragraphs_count_by_level_and_start_where_told() {
    let item = |level: usize, scheme: &str, text: &str| {
        format!(
            r#"<a:p><a:pPr marL="{0}" indent="-342900" lvl="{level}"><a:buAutoNum type="{scheme}"/></a:pPr>{1}</a:p>"#,
            342_900 * (level + 1),
            run(18, text)
        )
    };
    let body = [
        item(0, r#"arabicPeriod" startAt="3"#, "a"),
        item(1, "circleNumDbPlain", "b"),
        item(1, "circleNumDbPlain", "c"),
        item(0, r#"arabicPeriod" startAt="3"#, "d"),
    ]
    .concat();
    let svg = slide(&shape(
        [50.0, 50.0, 400.0, 300.0],
        "",
        &format!("<a:bodyPr/>{body}"),
    ));
    for number in ["3.", "①", "②", "4."] {
        assert!(svg.contains(&format!(">{number}<")), "{number}: {svg}");
    }
    let (number, text) = (position(&svg, "3."), position(&svg, "a"));
    assert!(close(number.0, 57.2) && close(text.0, 84.2), "{svg}");
}

#[test]
fn a_resized_group_leaves_its_text_and_its_shadows_as_they_are() {
    // The group shows children laid out far off the slide at half their size.
    let child = shape(
        [2000.0, 100.0, 200.0, 100.0],
        r#"<a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="AABBCC"/></a:solidFill><a:effectLst><a:outerShdw dist="25400" dir="0"><a:srgbClr val="000000"/></a:outerShdw></a:effectLst>"#,
        &format!("<a:bodyPr/><a:p>{}</a:p>", run(10, "group")),
    );
    let svg = slide(&format!(
        r#"<p:grpSp><p:grpSpPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/><a:chOff x="{}" y="{}"/><a:chExt cx="{}" cy="{}"/></a:xfrm></p:grpSpPr>{child}</p:grpSp>"#,
        emu(100.0),
        emu(50.0),
        emu(100.0),
        emu(50.0),
        emu(2000.0),
        emu(100.0),
        emu(200.0),
        emu(100.0),
    ));
    assert_eq!(outline(&svg), "M100 50h100v50H100Z", "{svg}");
    let text = element(&svg, "group");
    assert!(text.contains("font-size=\"10\"") || svg.contains("font-size=\"10\""));
    assert!(!text.contains("transform="), "{text}");
    assert!(close(position(&svg, "group").0, 107.2), "{text}");
}

#[test]
fn a_mirrored_group_does_not_mirror_its_text() {
    let child = shape(
        [0.0, 0.0, 100.0, 50.0],
        r#"<a:prstGeom prst="homePlate"/><a:solidFill><a:srgbClr val="AABBCC"/></a:solidFill>"#,
        &format!("<a:bodyPr/><a:p>{}</a:p>", run(10, "text")),
    );
    let svg = slide(&format!(
        r#"<p:grpSp><p:grpSpPr><a:xfrm flipH="1"><a:off x="0" y="0"/><a:ext cx="{0}" cy="{1}"/><a:chOff x="0" y="0"/><a:chExt cx="{0}" cy="{1}"/></a:xfrm></p:grpSpPr>{child}</p:grpSp>"#,
        emu(200.0),
        emu(50.0),
    ));
    let text = element(&svg, "text");
    assert!(!text.contains("matrix(-1"), "{text}");
    // The arrow does point the other way.
    assert!(svg.contains("M200 0h-75l-25 25 25 25h75Z"), "{svg}");
}

#[test]
fn table_cells_take_their_fill_and_borders_from_the_table_style() {
    let cell = |text: &str| {
        format!(
            "<a:tc><a:txBody><a:bodyPr/><a:p>{}</a:p></a:txBody><a:tcPr/></a:tc>",
            run(12, text)
        )
    };
    let row = |text: &str| format!(r#"<a:tr h="{}">{}</a:tr>"#, emu(20.0), cell(text));
    let svg = slide(&format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="1" name="t"/></p:nvGraphicFramePr><p:xfrm><a:off x="{0}" y="{0}"/><a:ext cx="{1}" cy="{2}"/></p:xfrm><a:graphic><a:graphicData><a:tbl><a:tblPr firstRow="1" bandRow="1"><a:tableStyleId>{{7DF18680-E054-41AD-8BC1-D1AEF772440D}}</a:tableStyleId></a:tblPr><a:tblGrid><a:gridCol w="{1}"/></a:tblGrid>{3}{4}{5}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
        emu(50.0),
        emu(100.0),
        emu(60.0),
        row("head"),
        row("odd"),
        row("even"),
    ));
    // Medium Style 2 in accent 5: the head in it, then a 40% and a 20% tint.
    for color in ["#32A79D", "#CDE1DF", "#E8F1F0"] {
        assert!(svg.contains(&format!("fill=\"{color}\"")), "{color}: {svg}");
    }
    // White on the head, and bold.
    let head = svg.find(">head</tspan>").unwrap();
    let tspan = &svg[svg[..head].rfind("<tspan").unwrap()..head];
    assert!(
        tspan.contains("fill=\"#FFFFFF\"") && tspan.contains("font-weight=\"700\""),
        "{tspan}"
    );
    // Rows as high as declared: 14.4 of text and 7.2 of insets need 21.6.
    let (first, second) = (position(&svg, "head"), position(&svg, "odd"));
    assert!(close(second.1 - first.1, 21.6), "{first:?} {second:?}");
}

#[test]
fn connectors_turn_where_their_handles_say() {
    let connector = |preset: &str, handles: &str| {
        let svg = slide(&format!(
            r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="1" name="c"/></p:nvCxnSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{0}" cy="{0}"/></a:xfrm><a:prstGeom prst="{preset}"><a:avLst>{handles}</a:avLst></a:prstGeom><a:ln w="12700"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln></p:spPr></p:cxnSp>"#,
            emu(100.0)
        ));
        outline(&svg)
    };
    assert_eq!(connector("bentConnector2", ""), "M0 0h100v100");
    // Past the end of the box, as around another shape.
    let handle = r#"<a:gd name="adj1" fmla="val 150000"/>"#;
    assert_eq!(connector("bentConnector3", handle), "M0 0h150v100h-50");
    let curve = connector("curvedConnector3", handle);
    assert!(curve.contains("150 50"), "{curve}");
}

#[test]
fn a_block_centred_as_a_whole_keeps_its_own_alignment() {
    let svg = slide(&shape(
        [100.0, 100.0, 200.0, 60.0],
        "",
        &format!(
            r#"<a:bodyPr lIns="0" rIns="0" anchorCtr="1"/><a:p>{}</a:p><a:p>{}</a:p>"#,
            run(10, "日本語の文字です"),
            run(10, "短い")
        ),
    ));
    // Eight characters of 10 points in the middle of 200.
    assert!(close(position(&svg, "日本語の文字です").0, 160.0), "{svg}");
    assert!(close(position(&svg, "短い").0, 160.0), "{svg}");
}

#[test]
fn a_picture_has_the_outline_and_the_border_of_its_shape() {
    let tiff = {
        // One grey pixel, uncompressed.
        let mut data = b"II*\0\x08\0\0\0\x08\0".to_vec();
        for (tag, kind, value) in [
            (256u16, 4u16, 1u32),
            (257, 4, 1),
            (258, 3, 8),
            (259, 3, 1),
            (262, 3, 1),
            (273, 4, 110),
            (278, 4, 1),
            (279, 4, 1),
        ] {
            data.extend(tag.to_le_bytes());
            data.extend(kind.to_le_bytes());
            data.extend(1u32.to_le_bytes());
            data.extend(value.to_le_bytes());
        }
        data.extend([0; 4]);
        data.push(128);
        data
    };
    let svg = slide_with(
        &format!(
            r#"<p:pic><p:nvPicPr><p:cNvPr id="1" name="p"/></p:nvPicPr><p:blipFill><a:blip r:embed="rId1"/></p:blipFill><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{0}" cy="{0}"/></a:xfrm><a:prstGeom prst="ellipse"/><a:ln w="25400"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:ln></p:spPr></p:pic>"#,
            emu(100.0)
        ),
        &[("ppt/media/image1.tiff", &tiff)],
    );
    // No browser but Safari shows a TIFF.
    assert!(svg.contains("href=\"data:image/png;base64,"), "{svg}");
    let clip = svg.split("<clipPath ").nth(1).expect("a clip");
    assert!(clip.split("</clipPath>").next().unwrap().contains('A') || clip.contains("a50"));
    assert!(
        svg.contains("stroke=\"#FF0000\" stroke-width=\"2\""),
        "{svg}"
    );
}

#[test]
fn dashes_are_as_long_as_their_preset_says() {
    let svg = slide(&shape(
        [0.0, 0.0, 100.0, 100.0],
        r#"<a:prstGeom prst="rect"/><a:ln w="25400"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill><a:prstDash val="sysDash"/></a:ln>"#,
        "",
    ));
    assert!(svg.contains("stroke-dasharray=\"6 2\""), "{svg}");
}

#[test]
fn distributed_text_stays_on_its_line() {
    let svg = slide(&shape(
        [50.0, 100.0, 200.0, 40.0],
        "",
        &format!(
            r#"<a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/><a:p><a:pPr algn="dist"/>{}</a:p>"#,
            run(20, "氏名")
        ),
    ));
    let start = svg.find("<text").unwrap();
    let text = &svg[start..start + svg[start..].find("</text>").unwrap()];
    assert!(text.contains(r#" y="120""#), "{text}");
    // One character at each end, both on the line of the text.
    assert!(text.contains(r#"x="50 230""#), "{text}");
    assert!(!text.contains(r#"y="0""#), "{text}");
}

/// Where each character of the run that holds `text` starts.
fn places(svg: &str, text: &str) -> Vec<f64> {
    let element = element(svg, text);
    let run = &element[element.rfind("<tspan ").unwrap()..];
    attribute(run, "x")
        .unwrap_or_else(|| panic!("{run}"))
        .split(' ')
        .map(|x| x.parse().unwrap())
        .collect()
}

#[test]
fn letters_are_as_far_apart_as_the_slide_says() {
    let body = |properties: &str, paragraph: &str, text: &str| {
        format!(
            r#"<a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>{properties}<a:p><a:pPr {paragraph}/><a:r><a:rPr sz="2000" {text}/><a:t>会議の資料</a:t></a:r></a:p>"#
        )
    };
    let frame = [100.0, 100.0, 200.0, 40.0];
    // Six points after each of the five characters.
    let svg = slide(&shape(frame, "", &body("", "", r#"spc="600""#)));
    assert_eq!(
        places(&svg, "会議の資料"),
        [100.0, 126.0, 152.0, 178.0, 204.0]
    );
    assert!(!svg.contains("textLength"), "{svg}");
    // Condensed, and in the middle of what it takes.
    let svg = slide(&shape(
        frame,
        "",
        &body("", r#"algn="ctr""#, r#"spc="-200""#),
    ));
    assert_eq!(
        places(&svg, "会議の資料"),
        [155.0, 173.0, 191.0, 209.0, 227.0]
    );
    // From the list style of the shape, unless the run sets its own.
    let style = r#"<a:lstStyle><a:lvl1pPr><a:defRPr spc="300"/></a:lvl1pPr></a:lstStyle>"#;
    let svg = slide(&shape(frame, "", &body(style, "", "")));
    assert_eq!(
        places(&svg, "会議の資料"),
        [100.0, 123.0, 146.0, 169.0, 192.0]
    );
    let svg = slide(&shape(frame, "", &body(style, "", r#"spc="0""#)));
    assert!(position(&svg, "会議の資料").0 == 100.0);
}

#[test]
fn spaced_letters_break_the_line_where_they_fill_it() {
    let svg = slide(&shape(
        [100.0, 100.0, 100.0, 100.0],
        "",
        r#"<a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/><a:p><a:r><a:rPr sz="2000" spc="500"/><a:t>一二三四五</a:t></a:r></a:p>"#,
    ));
    // Four characters of 25 points in 100, where five would fit unspaced.
    assert_eq!(places(&svg, "一二三四"), [100.0, 125.0, 150.0, 175.0]);
    assert_eq!(places(&svg, "五"), [100.0]);
}
