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
    deck(
        &format!(
            r#"<p:sld xmlns:p="p" xmlns:a="a" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld></p:sld>"#
        ),
        extra,
    )
}

/// The SVG of a deck with this one slide.
fn deck(slide: &str, extra: &[(&str, &[u8])]) -> String {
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
    converted(&entries)
}

/// The SVG of the first slide of a file with these parts and no others.
fn deck_of(parts: &[(&str, &str)]) -> String {
    let parts = parts.iter().map(|(name, xml)| (*name, xml.as_bytes()));
    converted(&parts.collect::<Vec<_>>())
}

fn converted(entries: &[(&str, &[u8])]) -> String {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("slide.pptx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    for (name, content) in entries {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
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
    assert!(text.contains(r#" y="119.44755""#), "{text}");
    // One character at each end, both on the line of the text.
    assert!(text.contains(r#"x="50 230""#), "{text}");
    assert!(!text.contains(r#"y="0""#), "{text}");
}

fn text_box(frame: [f64; 4], paragraphs: &str) -> String {
    shape(
        frame,
        "",
        &format!(r#"<a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>{paragraphs}"#),
    )
}

#[test]
fn line_spacing_moves_the_baseline_as_powerpoint_does() {
    let spaced = |spacing: &str| {
        let run = |text| {
            format!(
                r#"<a:r><a:rPr sz="2000"><a:latin typeface="Arial"/></a:rPr><a:t>{text}</a:t></a:r>"#
            )
        };
        let paragraph = |text| {
            format!(
                "<a:p><a:pPr><a:lnSpc>{spacing}</a:lnSpc></a:pPr>{}</a:p>",
                run(text)
            )
        };
        let svg = slide(&text_box(
            [100.0, 100.0, 300.0, 200.0],
            &format!("{}{}", paragraph("one"), paragraph("two")),
        ));
        let (first, second) = (position(&svg, "one").1, position(&svg, "two").1);
        (first - 100.0, second - first)
    };
    // A line is 1.2 times as high as its text, and Arial has 1854 of its 2288
    // units above the baseline.
    let single = 24.0 * 1854.0 / 2288.0;
    let (first, pitch) = spaced(r#"<a:spcPct val="100000"/>"#);
    assert!(
        close(first, single) && close(pitch, 24.0),
        "{first} {pitch}"
    );
    // A closer line loses its top.
    let (first, pitch) = spaced(r#"<a:spcPct val="80000"/>"#);
    assert!(
        close(first, single - 4.8) && close(pitch, 19.2),
        "{first} {pitch}"
    );
    // A wider one keeps a quarter below the baseline.
    let (first, pitch) = spaced(r#"<a:spcPct val="150000"/>"#);
    assert!(close(first, 27.0) && close(pitch, 36.0), "{first} {pitch}");
    let (_, pitch) = spaced(r#"<a:spcPts val="3000"/>"#);
    assert!(close(pitch, 30.0), "{pitch}");
}

#[test]
fn bullets_and_first_lines_hang_from_the_margin() {
    let paragraph = |margin: f64, indent: f64, bullet: &str, text: &str| {
        format!(
            r#"<a:p><a:pPr marL="{}" indent="{}">{bullet}</a:pPr>{}</a:p>"#,
            emu(margin),
            emu(indent),
            run(10, text)
        )
    };
    let dash = r#"<a:buFont typeface="Arial"/><a:buChar char="-"/>"#;
    let svg = slide(&text_box(
        [100.0, 100.0, 300.0, 200.0],
        &[
            paragraph(30.0, -30.0, dash, "hanging"),
            paragraph(12.0, 12.0, dash, "pushed"),
            paragraph(40.0, -40.0, "<a:buNone/>", "a\tb"),
            paragraph(0.0, 0.0, dash, "beside"),
        ]
        .concat(),
    ));
    assert!(close(position(&svg, "hanging").0, 130.0), "{svg}");
    assert!(close(position(&svg, "pushed").0, 124.0), "{svg}");
    let bullets = svg
        .split("<text ")
        .filter(|text| text.contains("-bullet-"))
        .map(|text| attribute(&format!(" {text}"), "x").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(bullets, ["100", "112", "100"]);
    // The margin of a paragraph whose first line hangs is a tab stop.
    assert!(close(position(&svg, "a").0, 100.0), "{svg}");
    assert!(close(position(&svg, "b").0, 140.0), "{svg}");
    // Without an indent the text follows its bullet, which is a third of an
    // em wide in Arial.
    assert!(close(position(&svg, "beside").0, 103.33), "{svg}");
}

#[test]
fn tabs_stop_where_the_list_and_the_default_say() {
    let svg = slide(&text_box(
        [100.0, 100.0, 400.0, 200.0],
        &format!(
            r#"<a:lstStyle><a:lvl1pPr defTabSz="{}"/></a:lstStyle><a:p>{}</a:p><a:p><a:pPr defTabSz="0"/>{}</a:p><a:p><a:pPr><a:tabLst><a:tab pos="{}" algn="r"/></a:tabLst></a:pPr>{}</a:p>"#,
            emu(36.0),
            run(10, "a\tb\tc"),
            run(10, "d\te"),
            emu(300.0),
            run(10, "f\tright"),
        ),
    ));
    assert!(close(position(&svg, "b").0, 136.0), "{svg}");
    assert!(close(position(&svg, "c").0, 172.0), "{svg}");
    assert!(position(&svg, "e").0 < 107.0, "{svg}");
    let right = element(&svg, "right");
    let x = position(&svg, "right").0;
    assert!((370.0..385.0).contains(&x), "{right}");
}

#[test]
fn justified_lines_reach_the_edge_but_the_last_one_does_not() {
    let svg = slide(&text_box(
        [100.0, 100.0, 100.0, 200.0],
        &format!(
            r#"<a:p><a:pPr algn="just"/>{}</a:p>"#,
            run(
                10,
                "some words that fill a line, then one more line and then end"
            )
        ),
    ));
    let lines = svg
        .split("<text ")
        .filter(|text| text.contains("-text-1-"))
        .collect::<Vec<_>>();
    assert!(lines.len() > 2, "{svg}");
    let (last, others) = lines.split_last().unwrap();
    // Letters placed one by one are the ones that were spread.
    let placed = |line: &str| line.contains(" x=\"100 ");
    assert!(others.iter().all(|line| placed(line)), "{others:?}");
    assert!(!placed(last), "{last}");
}

#[test]
fn a_tiled_picture_repeats_at_its_printed_size() {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(150, 75, image::Rgba([0, 128, 255, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let with_resolution = |png: &[u8], per_meter: u32| {
        // `pHYs` goes right after the 25 bytes of `IHDR`.
        let mut chunk = b"pHYs".to_vec();
        chunk.extend(per_meter.to_be_bytes());
        chunk.extend(per_meter.to_be_bytes());
        chunk.push(1);
        let crc = crc32(&chunk);
        let mut result = png[..33].to_vec();
        result.extend(9_u32.to_be_bytes());
        result.extend(&chunk);
        result.extend(crc.to_be_bytes());
        result.extend(&png[33..]);
        result
    };
    let fill = r#"<a:prstGeom prst="rect"/><a:blipFill><a:blip r:embed="rId1"/><a:tile tx="0" ty="0" sx="50000" sy="100000" algn="tl"/></a:blipFill>"#;
    let tile = |png: &[u8]| {
        let svg = slide_with(
            &shape([100.0, 50.0, 300.0, 200.0], fill, "<a:bodyPr/><a:p/>"),
            &[("ppt/media/image1.tiff", png)],
        );
        let pattern = svg
            .split("<pattern ")
            .nth(1)
            .unwrap_or_else(|| panic!("{svg}"));
        let pattern = format!(" {}", pattern.split('>').next().unwrap());
        ["x", "y", "width", "height"].map(|name| attribute(&pattern, name).unwrap())
    };
    // 96 dots to the inch where the picture states nothing.
    assert_eq!(tile(&png), ["100", "50", "56.25", "56.25"]);
    // 150 dots to the inch are 5,906 to the metre.
    assert_eq!(
        tile(&with_resolution(&png, 5906)).map(|value| value.parse::<f64>().unwrap().round()),
        [100.0, 50.0, 36.0, 36.0]
    );
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0_u32, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (0_u32.wrapping_sub(crc & 1)))
        })
    })
}

#[test]
fn letters_and_lines_keep_their_gradient_and_scaled_ones_their_angle() {
    let colors = r#"<a:gsLst><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst>"#;
    let gradient = |scaled: u8| {
        format!(r#"<a:gradFill>{colors}<a:lin ang="2700000" scaled="{scaled}"/></a:gradFill>"#)
    };
    let svg = slide(&shape(
        [100.0, 100.0, 400.0, 100.0],
        &format!(
            r#"<a:prstGeom prst="rect"/>{}<a:ln w="25400">{}</a:ln>"#,
            gradient(1),
            gradient(0)
        ),
        &format!(
            r#"<a:bodyPr/><a:p><a:r><a:rPr sz="2000">{}</a:rPr><a:t>text</a:t></a:r></a:p>"#,
            gradient(0)
        ),
    ));
    assert_eq!(svg.matches("<linearGradient").count(), 3, "{svg}");
    let angles = svg
        .split("<linearGradient")
        .skip(1)
        .map(|gradient| {
            let [x1, y1, x2, y2] = ["x1", "y1", "x2", "y2"]
                .map(|name| attribute(gradient, name).unwrap().parse::<f64>().unwrap());
            (y2 - y1).atan2(x2 - x1).to_degrees().round()
        })
        .collect::<Vec<_>>();
    // 45 degrees of a square stretched to four times its height.
    assert!(
        angles.contains(&76.0) && angles.contains(&45.0),
        "{angles:?}"
    );
}

#[test]
fn patterns_have_the_dots_of_their_preset() {
    let pattern = |preset: &str| {
        let svg = slide(&shape(
            [100.0, 100.0, 60.0, 60.0],
            &format!(
                r#"<a:prstGeom prst="rect"/><a:pattFill prst="{preset}"><a:fgClr><a:srgbClr val="112233"/></a:fgClr><a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr></a:pattFill>"#
            ),
            "<a:bodyPr/><a:p/>",
        ));
        let from = svg
            .find("<pattern")
            .unwrap_or_else(|| panic!("{preset}: {svg}"));
        svg[from..svg.find("</pattern>").unwrap()].to_owned()
    };
    let seen = [
        "pct5",
        "pct50",
        "wave",
        "zigZag",
        "solidDmnd",
        "plaid",
        "sphere",
        "weave",
    ]
    .map(|preset| pattern(preset).split_once("<path").unwrap().1.to_owned());
    for (index, one) in seen.iter().enumerate() {
        assert!(!seen[index + 1..].contains(one), "{one}");
    }
    let tile = pattern("horzBrick");
    assert!(
        tile.contains("width=\"6\"") && tile.contains("height=\"6\""),
        "{tile}"
    );
}

#[test]
fn a_solid_preset_has_a_lighter_and_a_darker_side() {
    let svg = slide(&shape(
        [100.0, 100.0, 60.0, 60.0],
        r#"<a:prstGeom prst="cube"/><a:solidFill><a:srgbClr val="4472C4"/></a:solidFill><a:ln w="12700"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln>"#,
        "<a:bodyPr/><a:p/>",
    ));
    assert_eq!(svg.matches("-shade-").count(), 2, "{svg}");
    assert_eq!(svg.matches("-outline\"").count(), 1, "{svg}");
}

#[test]
fn symbols_are_the_characters_that_their_font_draws() {
    let svg = slide(&text_box(
        [100.0, 100.0, 300.0, 200.0],
        r#"<a:p><a:r><a:rPr sz="1000"><a:sym typeface="Wingdings"/></a:rPr><a:t>to &#xF0E0;</a:t></a:r></a:p><a:p><a:r><a:rPr sz="1000"><a:latin typeface="Wingdings 2"/></a:rPr><a:t>P</a:t></a:r></a:p>"#,
    ));
    assert!(svg.contains(">to \u{2192}</tspan>"), "{svg}");
    assert!(svg.contains(">\u{2713}</tspan>"), "{svg}");
}

#[test]
fn a_background_picture_is_recoloured_and_a_background_can_be_a_pattern() {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([90, 90, 90, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let with_background = |fill: &str| {
        let slide = format!(
            r#"<p:sld xmlns:p="p" xmlns:a="a" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:cSld><p:bg><p:bgPr>{fill}<a:effectLst/></p:bgPr></p:bg><p:spTree>{}</p:spTree></p:cSld></p:sld>"#,
            shape([10.0, 10.0, 50.0, 20.0], "", "<a:bodyPr/><a:p/>")
        );
        deck(&slide, &[("ppt/media/image1.tiff", &png)])
    };
    let svg = with_background(
        r#"<a:blipFill><a:blip r:embed="rId1"><a:duotone><a:srgbClr val="102030"/><a:srgbClr val="FFFFFF"/></a:duotone></a:blip><a:stretch><a:fillRect/></a:stretch></a:blipFill>"#,
    );
    let image = &svg[svg.find("<image").unwrap_or_else(|| panic!("{svg}"))..];
    let image = &image[..image.find('>').unwrap()];
    assert!(image.contains("-background-image"), "{image}");
    assert!(image.contains("filter=\"url(#"), "{image}");
    let svg = with_background(
        r#"<a:pattFill prst="pct50"><a:fgClr><a:srgbClr val="102030"/></a:fgClr><a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr></a:pattFill>"#,
    );
    assert!(svg.contains("fill=\"url(#pptx-pattern-"), "{svg}");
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

#[test]
fn a_shape_can_show_the_background_of_its_slide() {
    let slide = |background: &str| {
        let shape = shape(
            [100.0, 100.0, 200.0, 50.0],
            r#"<a:prstGeom prst="rect"/>"#,
            "<a:bodyPr/><a:p/>",
        )
        .replacen("<p:sp>", r#"<p:sp useBgFill="1">"#, 1)
        .replacen(
            "</p:spPr>",
            r#"</p:spPr><p:style><a:lnRef idx="0"/><a:fillRef idx="1"><a:schemeClr val="accent5"/></a:fillRef></p:style>"#,
            1,
        );
        deck(
            &format!(
                r#"<p:sld xmlns:p="p" xmlns:a="a" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:cSld>{background}<p:spTree>{shape}</p:spTree></p:cSld></p:sld>"#
            ),
            &[],
        )
    };
    let blue = slide(
        r#"<p:bg><p:bgPr><a:solidFill><a:srgbClr val="1122CC"/></a:solidFill></p:bgPr></p:bg>"#,
    );
    assert_eq!(blue.matches(r##"fill="#1122CC""##).count(), 2, "{blue}");
    assert!(!blue.contains("32A79D"), "{blue}");
    // Without a background the slide is white.
    let white = slide("");
    assert!(white.contains(r##"fill="#FFFFFF""##), "{white}");
    assert!(!white.contains("32A79D"), "{white}");
    // A picture shows through the outline of the shape.
    let dots = slide(
        r#"<p:bg><p:bgPr><a:pattFill prst="pct50"><a:fgClr><a:srgbClr val="000000"/></a:fgClr><a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr></a:pattFill></p:bgPr></p:bg>"#,
    );
    assert!(dots.contains("-background-clip"), "{dots}");
}

#[test]
fn text_boxes_have_the_text_style_of_the_presentation() {
    let relationship = |id: &str, kind: &str, target: &str| {
        format!(
            r#"<Relationships><Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"/></Relationships>"#
        )
    };
    let style = |size: u32| format!(r#"<a:lvl1pPr><a:defRPr sz="{size}00"/></a:lvl1pPr>"#);
    let presentation = format!(
        r#"<p:presentation xmlns:p="p" xmlns:a="a" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/><p:defaultTextStyle>{}</p:defaultTextStyle></p:presentation>"#,
        style(14)
    );
    let master = format!(
        r#"<p:sldMaster xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree/></p:cSld><p:txStyles><p:otherStyle>{}</p:otherStyle></p:txStyles></p:sldMaster>"#,
        style(24)
    );
    let to_layout = relationship("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml");
    let to_master = relationship("rId1", "slideMaster", "../slideMasters/slideMaster1.xml");
    let text = shape(
        [100.0, 100.0, 200.0, 50.0],
        "",
        "<a:bodyPr/><a:p><a:r><a:t>text</a:t></a:r></a:p>",
    );
    let svg = deck_of(&[
        ("ppt/presentation.xml", &presentation),
        (
            "ppt/_rels/presentation.xml.rels",
            &relationship("rId1", "slide", "slides/slide1.xml"),
        ),
        (
            "ppt/slides/slide1.xml",
            &format!(
                r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>{text}</p:spTree></p:cSld></p:sld>"#
            ),
        ),
        ("ppt/slides/_rels/slide1.xml.rels", &to_layout),
        (
            "ppt/slideLayouts/slideLayout1.xml",
            r#"<p:sldLayout xmlns:p="p"><p:cSld><p:spTree/></p:cSld></p:sldLayout>"#,
        ),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels", &to_master),
        ("ppt/slideMasters/slideMaster1.xml", &master),
    ]);
    assert!(element(&svg, "text").contains(r#"font-size="14""#), "{svg}");
}

fn text_box(frame: [f64; 4], paragraphs: &str) -> String {
    shape(
        frame,
        "",
        &format!(r#"<a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>{paragraphs}"#),
    )
}

#[test]
fn line_spacing_moves_the_baseline_as_powerpoint_does() {
    let spaced = |spacing: &str| {
        let run = |text| {
            format!(
                r#"<a:r><a:rPr sz="2000"><a:latin typeface="Arial"/></a:rPr><a:t>{text}</a:t></a:r>"#
            )
        };
        let paragraph = |text| {
            format!(
                "<a:p><a:pPr><a:lnSpc>{spacing}</a:lnSpc></a:pPr>{}</a:p>",
                run(text)
            )
        };
        let svg = slide(&text_box(
            [100.0, 100.0, 300.0, 200.0],
            &format!("{}{}", paragraph("one"), paragraph("two")),
        ));
        let (first, second) = (position(&svg, "one").1, position(&svg, "two").1);
        (first - 100.0, second - first)
    };
    // A line is 1.2 times as high as its text, and Arial has 1854 of its 2288
    // units above the baseline.
    let single = 24.0 * 1854.0 / 2288.0;
    let (first, pitch) = spaced(r#"<a:spcPct val="100000"/>"#);
    assert!(
        close(first, single) && close(pitch, 24.0),
        "{first} {pitch}"
    );
    // A closer line loses its top.
    let (first, pitch) = spaced(r#"<a:spcPct val="80000"/>"#);
    assert!(
        close(first, single - 4.8) && close(pitch, 19.2),
        "{first} {pitch}"
    );
    // A wider one keeps a quarter below the baseline.
    let (first, pitch) = spaced(r#"<a:spcPct val="150000"/>"#);
    assert!(close(first, 27.0) && close(pitch, 36.0), "{first} {pitch}");
    let (_, pitch) = spaced(r#"<a:spcPts val="3000"/>"#);
    assert!(close(pitch, 30.0), "{pitch}");
}

#[test]
fn bullets_and_first_lines_hang_from_the_margin() {
    let paragraph = |margin: f64, indent: f64, bullet: &str, text: &str| {
        format!(
            r#"<a:p><a:pPr marL="{}" indent="{}">{bullet}</a:pPr>{}</a:p>"#,
            emu(margin),
            emu(indent),
            run(10, text)
        )
    };
    let dash = r#"<a:buFont typeface="Arial"/><a:buChar char="-"/>"#;
    let svg = slide(&text_box(
        [100.0, 100.0, 300.0, 200.0],
        &[
            paragraph(30.0, -30.0, dash, "hanging"),
            paragraph(12.0, 12.0, dash, "pushed"),
            paragraph(40.0, -40.0, "<a:buNone/>", "a\tb"),
            paragraph(0.0, 0.0, dash, "beside"),
        ]
        .concat(),
    ));
    assert!(close(position(&svg, "hanging").0, 130.0), "{svg}");
    assert!(close(position(&svg, "pushed").0, 124.0), "{svg}");
    let bullets = svg
        .split("<text ")
        .filter(|text| text.contains("-bullet-"))
        .map(|text| attribute(&format!(" {text}"), "x").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(bullets, ["100", "112", "100"]);
    // The margin of a paragraph whose first line hangs is a tab stop.
    assert!(close(position(&svg, "a").0, 100.0), "{svg}");
    assert!(close(position(&svg, "b").0, 140.0), "{svg}");
    // Without an indent the text follows its bullet, which is a third of an
    // em wide in Arial.
    assert!(close(position(&svg, "beside").0, 103.33), "{svg}");
}

#[test]
fn tabs_stop_where_the_list_and_the_default_say() {
    let svg = slide(&text_box(
        [100.0, 100.0, 400.0, 200.0],
        &format!(
            r#"<a:lstStyle><a:lvl1pPr defTabSz="{}"/></a:lstStyle><a:p>{}</a:p><a:p><a:pPr defTabSz="0"/>{}</a:p><a:p><a:pPr><a:tabLst><a:tab pos="{}" algn="r"/></a:tabLst></a:pPr>{}</a:p>"#,
            emu(36.0),
            run(10, "a\tb\tc"),
            run(10, "d\te"),
            emu(300.0),
            run(10, "f\tright"),
        ),
    ));
    assert!(close(position(&svg, "b").0, 136.0), "{svg}");
    assert!(close(position(&svg, "c").0, 172.0), "{svg}");
    assert!(position(&svg, "e").0 < 107.0, "{svg}");
    let right = element(&svg, "right");
    let x = position(&svg, "right").0;
    assert!((370.0..385.0).contains(&x), "{right}");
}

#[test]
fn justified_lines_reach_the_edge_but_the_last_one_does_not() {
    let svg = slide(&text_box(
        [100.0, 100.0, 100.0, 200.0],
        &format!(
            r#"<a:p><a:pPr algn="just"/>{}</a:p>"#,
            run(10, "some words that fill a line and then end")
        ),
    ));
    let lines = svg
        .split("<text ")
        .filter(|text| text.contains("-text-1-"))
        .collect::<Vec<_>>();
    assert!(lines.len() > 2, "{svg}");
    let (last, others) = lines.split_last().unwrap();
    // Letters placed one by one are the ones that were spread.
    let placed = |line: &str| {
        line.split('>').next().unwrap().contains("x=\"100 ") || line.contains("<tspan x=\"100 ")
    };
    assert!(others.iter().all(|line| placed(line)), "{others:?}");
    assert!(!placed(last), "{last}");
}

#[test]
fn a_tiled_picture_repeats_at_its_printed_size() {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(150, 75, image::Rgba([0, 128, 255, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let with_resolution = |png: &[u8], per_meter: u32| {
        // `pHYs` goes right after the 25 bytes of `IHDR`.
        let mut chunk = b"pHYs".to_vec();
        chunk.extend(per_meter.to_be_bytes());
        chunk.extend(per_meter.to_be_bytes());
        chunk.push(1);
        let crc = crc32(&chunk);
        let mut result = png[..33].to_vec();
        result.extend(9_u32.to_be_bytes());
        result.extend(&chunk);
        result.extend(crc.to_be_bytes());
        result.extend(&png[33..]);
        result
    };
    let fill = r#"<a:prstGeom prst="rect"/><a:blipFill><a:blip r:embed="rId1"/><a:tile tx="0" ty="0" sx="50000" sy="100000" algn="tl"/></a:blipFill>"#;
    let tile = |png: &[u8]| {
        let svg = slide_with(
            &shape([100.0, 50.0, 300.0, 200.0], fill, "<a:bodyPr/><a:p/>"),
            &[("ppt/media/image1.tiff", png)],
        );
        let pattern = svg
            .split("<pattern ")
            .nth(1)
            .unwrap_or_else(|| panic!("{svg}"));
        let pattern = format!(" {}", pattern.split('>').next().unwrap());
        ["x", "y", "width", "height"].map(|name| attribute(&pattern, name).unwrap())
    };
    // 96 dots to the inch where the picture states nothing.
    assert_eq!(tile(&png), ["100", "50", "56.25", "56.25"]);
    // 150 dots to the inch are 5,906 to the metre.
    assert_eq!(
        tile(&with_resolution(&png, 5906)).map(|value| value.parse::<f64>().unwrap().round()),
        [100.0, 50.0, 36.0, 36.0]
    );
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0_u32, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (0_u32.wrapping_sub(crc & 1)))
        })
    })
}

#[test]
fn letters_and_lines_keep_their_gradient_and_scaled_ones_their_angle() {
    let colors = r#"<a:gsLst><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst>"#;
    let gradient = |scaled: u8| {
        format!(r#"<a:gradFill>{colors}<a:lin ang="2700000" scaled="{scaled}"/></a:gradFill>"#)
    };
    let svg = slide(&shape(
        [100.0, 100.0, 400.0, 100.0],
        &format!(
            r#"<a:prstGeom prst="rect"/>{}<a:ln w="25400">{}</a:ln>"#,
            gradient(1),
            gradient(0)
        ),
        &format!(
            r#"<a:bodyPr/><a:p><a:r><a:rPr sz="2000">{}</a:rPr><a:t>text</a:t></a:r></a:p>"#,
            gradient(0)
        ),
    ));
    assert_eq!(svg.matches("<linearGradient").count(), 3, "{svg}");
    let angles = svg
        .split("<linearGradient")
        .skip(1)
        .map(|gradient| {
            let [x1, y1, x2, y2] = ["x1", "y1", "x2", "y2"]
                .map(|name| attribute(gradient, name).unwrap().parse::<f64>().unwrap());
            (y2 - y1).atan2(x2 - x1).to_degrees().round()
        })
        .collect::<Vec<_>>();
    // 45 degrees of a square stretched to four times its height.
    assert!(
        angles.contains(&76.0) && angles.contains(&45.0),
        "{angles:?}"
    );
}

#[test]
fn patterns_have_the_dots_of_their_preset() {
    let pattern = |preset: &str| {
        let svg = slide(&shape(
            [100.0, 100.0, 60.0, 60.0],
            &format!(
                r#"<a:prstGeom prst="rect"/><a:pattFill prst="{preset}"><a:fgClr><a:srgbClr val="112233"/></a:fgClr><a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr></a:pattFill>"#
            ),
            "<a:bodyPr/><a:p/>",
        ));
        let from = svg
            .find("<pattern")
            .unwrap_or_else(|| panic!("{preset}: {svg}"));
        svg[from..svg.find("</pattern>").unwrap()].to_owned()
    };
    let seen = [
        "pct5",
        "pct50",
        "wave",
        "zigZag",
        "solidDmnd",
        "plaid",
        "sphere",
        "weave",
    ]
    .map(|preset| pattern(preset).split_once("<path").unwrap().1.to_owned());
    for (index, one) in seen.iter().enumerate() {
        assert!(!seen[index + 1..].contains(one), "{one}");
    }
    let tile = pattern("horzBrick");
    assert!(
        tile.contains("width=\"6\"") && tile.contains("height=\"6\""),
        "{tile}"
    );
}

#[test]
fn a_solid_preset_has_a_lighter_and_a_darker_side() {
    let svg = slide(&shape(
        [100.0, 100.0, 60.0, 60.0],
        r#"<a:prstGeom prst="cube"/><a:solidFill><a:srgbClr val="4472C4"/></a:solidFill><a:ln w="12700"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln>"#,
        "<a:bodyPr/><a:p/>",
    ));
    assert_eq!(svg.matches("-shade-").count(), 2, "{svg}");
    assert_eq!(svg.matches("-outline\"").count(), 1, "{svg}");
}

#[test]
fn symbols_are_the_characters_that_their_font_draws() {
    let svg = slide(&text_box(
        [100.0, 100.0, 300.0, 200.0],
        r#"<a:p><a:r><a:rPr sz="1000"><a:sym typeface="Wingdings"/></a:rPr><a:t>to &#xF0E0;</a:t></a:r></a:p><a:p><a:r><a:rPr sz="1000"><a:latin typeface="Wingdings 2"/></a:rPr><a:t>P</a:t></a:r></a:p>"#,
    ));
    assert!(svg.contains(">to \u{2192}</tspan>"), "{svg}");
    assert!(svg.contains(">\u{2713}</tspan>"), "{svg}");
}

fn text_box(frame: [f64; 4], paragraphs: &str) -> String {
    shape(
        frame,
        "",
        &format!(r#"<a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>{paragraphs}"#),
    )
}

#[test]
fn line_spacing_moves_the_baseline_as_powerpoint_does() {
    let spaced = |spacing: &str| {
        let run = |text| {
            format!(
                r#"<a:r><a:rPr sz="2000"><a:latin typeface="Arial"/></a:rPr><a:t>{text}</a:t></a:r>"#
            )
        };
        let paragraph = |text| {
            format!(
                "<a:p><a:pPr><a:lnSpc>{spacing}</a:lnSpc></a:pPr>{}</a:p>",
                run(text)
            )
        };
        let svg = slide(&text_box(
            [100.0, 100.0, 300.0, 200.0],
            &format!("{}{}", paragraph("one"), paragraph("two")),
        ));
        let (first, second) = (position(&svg, "one").1, position(&svg, "two").1);
        (first - 100.0, second - first)
    };
    // A line is 1.2 times as high as its text, and Arial has 1854 of its 2288
    // units above the baseline.
    let single = 24.0 * 1854.0 / 2288.0;
    let (first, pitch) = spaced(r#"<a:spcPct val="100000"/>"#);
    assert!(
        close(first, single) && close(pitch, 24.0),
        "{first} {pitch}"
    );
    // A closer line loses its top.
    let (first, pitch) = spaced(r#"<a:spcPct val="80000"/>"#);
    assert!(
        close(first, single - 4.8) && close(pitch, 19.2),
        "{first} {pitch}"
    );
    // A wider one keeps a quarter below the baseline.
    let (first, pitch) = spaced(r#"<a:spcPct val="150000"/>"#);
    assert!(close(first, 27.0) && close(pitch, 36.0), "{first} {pitch}");
    let (_, pitch) = spaced(r#"<a:spcPts val="3000"/>"#);
    assert!(close(pitch, 30.0), "{pitch}");
}

#[test]
fn bullets_and_first_lines_hang_from_the_margin() {
    let paragraph = |margin: f64, indent: f64, bullet: &str, text: &str| {
        format!(
            r#"<a:p><a:pPr marL="{}" indent="{}">{bullet}</a:pPr>{}</a:p>"#,
            emu(margin),
            emu(indent),
            run(10, text)
        )
    };
    let dash = r#"<a:buFont typeface="Arial"/><a:buChar char="-"/>"#;
    let svg = slide(&text_box(
        [100.0, 100.0, 300.0, 200.0],
        &[
            paragraph(30.0, -30.0, dash, "hanging"),
            paragraph(12.0, 12.0, dash, "pushed"),
            paragraph(40.0, -40.0, "<a:buNone/>", "a\tb"),
            paragraph(0.0, 0.0, dash, "beside"),
        ]
        .concat(),
    ));
    assert!(close(position(&svg, "hanging").0, 130.0), "{svg}");
    assert!(close(position(&svg, "pushed").0, 124.0), "{svg}");
    let bullets = svg
        .split("<text ")
        .filter(|text| text.contains("-bullet-"))
        .map(|text| attribute(&format!(" {text}"), "x").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(bullets, ["100", "112", "100"]);
    // The margin of a paragraph whose first line hangs is a tab stop.
    assert!(close(position(&svg, "a").0, 100.0), "{svg}");
    assert!(close(position(&svg, "b").0, 140.0), "{svg}");
    // Without an indent the text follows its bullet, which is a third of an
    // em wide in Arial.
    assert!(close(position(&svg, "beside").0, 103.33), "{svg}");
}

#[test]
fn tabs_stop_where_the_list_and_the_default_say() {
    let svg = slide(&text_box(
        [100.0, 100.0, 400.0, 200.0],
        &format!(
            r#"<a:lstStyle><a:lvl1pPr defTabSz="{}"/></a:lstStyle><a:p>{}</a:p><a:p><a:pPr defTabSz="0"/>{}</a:p><a:p><a:pPr><a:tabLst><a:tab pos="{}" algn="r"/></a:tabLst></a:pPr>{}</a:p>"#,
            emu(36.0),
            run(10, "a\tb\tc"),
            run(10, "d\te"),
            emu(300.0),
            run(10, "f\tright"),
        ),
    ));
    assert!(close(position(&svg, "b").0, 136.0), "{svg}");
    assert!(close(position(&svg, "c").0, 172.0), "{svg}");
    assert!(position(&svg, "e").0 < 107.0, "{svg}");
    let right = element(&svg, "right");
    let x = position(&svg, "right").0;
    assert!((370.0..385.0).contains(&x), "{right}");
}

#[test]
fn justified_lines_reach_the_edge_but_the_last_one_does_not() {
    let svg = slide(&text_box(
        [100.0, 100.0, 100.0, 200.0],
        &format!(
            r#"<a:p><a:pPr algn="just"/>{}</a:p>"#,
            run(10, "some words that fill a line and then end")
        ),
    ));
    let lines = svg
        .split("<text ")
        .filter(|text| text.contains("-text-1-"))
        .collect::<Vec<_>>();
    assert!(lines.len() > 2, "{svg}");
    let (last, others) = lines.split_last().unwrap();
    // Letters placed one by one are the ones that were spread.
    let placed = |line: &str| {
        line.split('>').next().unwrap().contains("x=\"100 ") || line.contains("<tspan x=\"100 ")
    };
    assert!(others.iter().all(|line| placed(line)), "{others:?}");
    assert!(!placed(last), "{last}");
}

#[test]
fn a_tiled_picture_repeats_at_its_printed_size() {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(150, 75, image::Rgba([0, 128, 255, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let with_resolution = |png: &[u8], per_meter: u32| {
        // `pHYs` goes right after the 25 bytes of `IHDR`.
        let mut chunk = b"pHYs".to_vec();
        chunk.extend(per_meter.to_be_bytes());
        chunk.extend(per_meter.to_be_bytes());
        chunk.push(1);
        let crc = crc32(&chunk);
        let mut result = png[..33].to_vec();
        result.extend(9_u32.to_be_bytes());
        result.extend(&chunk);
        result.extend(crc.to_be_bytes());
        result.extend(&png[33..]);
        result
    };
    let fill = r#"<a:prstGeom prst="rect"/><a:blipFill><a:blip r:embed="rId1"/><a:tile tx="0" ty="0" sx="50000" sy="100000" algn="tl"/></a:blipFill>"#;
    let tile = |png: &[u8]| {
        let svg = slide_with(
            &shape([100.0, 50.0, 300.0, 200.0], fill, "<a:bodyPr/><a:p/>"),
            &[("ppt/media/image1.tiff", png)],
        );
        let pattern = svg
            .split("<pattern ")
            .nth(1)
            .unwrap_or_else(|| panic!("{svg}"));
        let pattern = format!(" {}", pattern.split('>').next().unwrap());
        ["x", "y", "width", "height"].map(|name| attribute(&pattern, name).unwrap())
    };
    // 96 dots to the inch where the picture states nothing.
    assert_eq!(tile(&png), ["100", "50", "56.25", "56.25"]);
    // 150 dots to the inch are 5,906 to the metre.
    assert_eq!(
        tile(&with_resolution(&png, 5906)).map(|value| value.parse::<f64>().unwrap().round()),
        [100.0, 50.0, 36.0, 36.0]
    );
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0_u32, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (0_u32.wrapping_sub(crc & 1)))
        })
    })
}

#[test]
fn letters_and_lines_keep_their_gradient_and_scaled_ones_their_angle() {
    let colors = r#"<a:gsLst><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst>"#;
    let gradient = |scaled: u8| {
        format!(r#"<a:gradFill>{colors}<a:lin ang="2700000" scaled="{scaled}"/></a:gradFill>"#)
    };
    let svg = slide(&shape(
        [100.0, 100.0, 400.0, 100.0],
        &format!(
            r#"<a:prstGeom prst="rect"/>{}<a:ln w="25400">{}</a:ln>"#,
            gradient(1),
            gradient(0)
        ),
        &format!(
            r#"<a:bodyPr/><a:p><a:r><a:rPr sz="2000">{}</a:rPr><a:t>text</a:t></a:r></a:p>"#,
            gradient(0)
        ),
    ));
    assert_eq!(svg.matches("<linearGradient").count(), 3, "{svg}");
    let angles = svg
        .split("<linearGradient")
        .skip(1)
        .map(|gradient| {
            let [x1, y1, x2, y2] = ["x1", "y1", "x2", "y2"]
                .map(|name| attribute(gradient, name).unwrap().parse::<f64>().unwrap());
            (y2 - y1).atan2(x2 - x1).to_degrees().round()
        })
        .collect::<Vec<_>>();
    // 45 degrees of a square stretched to four times its height.
    assert!(
        angles.contains(&76.0) && angles.contains(&45.0),
        "{angles:?}"
    );
}

#[test]
fn patterns_have_the_dots_of_their_preset() {
    let pattern = |preset: &str| {
        let svg = slide(&shape(
            [100.0, 100.0, 60.0, 60.0],
            &format!(
                r#"<a:prstGeom prst="rect"/><a:pattFill prst="{preset}"><a:fgClr><a:srgbClr val="112233"/></a:fgClr><a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr></a:pattFill>"#
            ),
            "<a:bodyPr/><a:p/>",
        ));
        let from = svg
            .find("<pattern")
            .unwrap_or_else(|| panic!("{preset}: {svg}"));
        svg[from..svg.find("</pattern>").unwrap()].to_owned()
    };
    let seen = [
        "pct5",
        "pct50",
        "wave",
        "zigZag",
        "solidDmnd",
        "plaid",
        "sphere",
        "weave",
    ]
    .map(|preset| pattern(preset).split_once("<path").unwrap().1.to_owned());
    for (index, one) in seen.iter().enumerate() {
        assert!(!seen[index + 1..].contains(one), "{one}");
    }
    let tile = pattern("horzBrick");
    assert!(
        tile.contains("width=\"6\"") && tile.contains("height=\"6\""),
        "{tile}"
    );
}

#[test]
fn a_solid_preset_has_a_lighter_and_a_darker_side() {
    let svg = slide(&shape(
        [100.0, 100.0, 60.0, 60.0],
        r#"<a:prstGeom prst="cube"/><a:solidFill><a:srgbClr val="4472C4"/></a:solidFill><a:ln w="12700"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln>"#,
        "<a:bodyPr/><a:p/>",
    ));
    assert_eq!(svg.matches("-shade-").count(), 2, "{svg}");
    assert_eq!(svg.matches("-outline\"").count(), 1, "{svg}");
}

#[test]
fn symbols_are_the_characters_that_their_font_draws() {
    let svg = slide(&text_box(
        [100.0, 100.0, 300.0, 200.0],
        r#"<a:p><a:r><a:rPr sz="1000"><a:sym typeface="Wingdings"/></a:rPr><a:t>to &#xF0E0;</a:t></a:r></a:p><a:p><a:r><a:rPr sz="1000"><a:latin typeface="Wingdings 2"/></a:rPr><a:t>P</a:t></a:r></a:p>"#,
    ));
    assert!(svg.contains(">to \u{2192}</tspan>"), "{svg}");
    assert!(svg.contains(">\u{2713}</tspan>"), "{svg}");
}

fn text_box(frame: [f64; 4], paragraphs: &str) -> String {
    shape(
        frame,
        "",
        &format!(r#"<a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>{paragraphs}"#),
    )
}

#[test]
fn line_spacing_moves_the_baseline_as_powerpoint_does() {
    let spaced = |spacing: &str| {
        let run = |text| {
            format!(
                r#"<a:r><a:rPr sz="2000"><a:latin typeface="Arial"/></a:rPr><a:t>{text}</a:t></a:r>"#
            )
        };
        let paragraph = |text| {
            format!(
                "<a:p><a:pPr><a:lnSpc>{spacing}</a:lnSpc></a:pPr>{}</a:p>",
                run(text)
            )
        };
        let svg = slide(&text_box(
            [100.0, 100.0, 300.0, 200.0],
            &format!("{}{}", paragraph("one"), paragraph("two")),
        ));
        let (first, second) = (position(&svg, "one").1, position(&svg, "two").1);
        (first - 100.0, second - first)
    };
    // A line is 1.2 times as high as its text, and Arial has 1854 of its 2288
    // units above the baseline.
    let single = 24.0 * 1854.0 / 2288.0;
    let (first, pitch) = spaced(r#"<a:spcPct val="100000"/>"#);
    assert!(
        close(first, single) && close(pitch, 24.0),
        "{first} {pitch}"
    );
    // A closer line loses its top.
    let (first, pitch) = spaced(r#"<a:spcPct val="80000"/>"#);
    assert!(
        close(first, single - 4.8) && close(pitch, 19.2),
        "{first} {pitch}"
    );
    // A wider one keeps a quarter below the baseline.
    let (first, pitch) = spaced(r#"<a:spcPct val="150000"/>"#);
    assert!(close(first, 27.0) && close(pitch, 36.0), "{first} {pitch}");
    let (_, pitch) = spaced(r#"<a:spcPts val="3000"/>"#);
    assert!(close(pitch, 30.0), "{pitch}");
}

#[test]
fn bullets_and_first_lines_hang_from_the_margin() {
    let paragraph = |margin: f64, indent: f64, bullet: &str, text: &str| {
        format!(
            r#"<a:p><a:pPr marL="{}" indent="{}">{bullet}</a:pPr>{}</a:p>"#,
            emu(margin),
            emu(indent),
            run(10, text)
        )
    };
    let dash = r#"<a:buFont typeface="Arial"/><a:buChar char="-"/>"#;
    let svg = slide(&text_box(
        [100.0, 100.0, 300.0, 200.0],
        &[
            paragraph(30.0, -30.0, dash, "hanging"),
            paragraph(12.0, 12.0, dash, "pushed"),
            paragraph(40.0, -40.0, "<a:buNone/>", "a\tb"),
            paragraph(0.0, 0.0, dash, "beside"),
        ]
        .concat(),
    ));
    assert!(close(position(&svg, "hanging").0, 130.0), "{svg}");
    assert!(close(position(&svg, "pushed").0, 124.0), "{svg}");
    let bullets = svg
        .split("<text ")
        .filter(|text| text.contains("-bullet-"))
        .map(|text| attribute(&format!(" {text}"), "x").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(bullets, ["100", "112", "100"]);
    // The margin of a paragraph whose first line hangs is a tab stop.
    assert!(close(position(&svg, "a").0, 100.0), "{svg}");
    assert!(close(position(&svg, "b").0, 140.0), "{svg}");
    // Without an indent the text follows its bullet, which is a third of an
    // em wide in Arial.
    assert!(close(position(&svg, "beside").0, 103.33), "{svg}");
}

#[test]
fn tabs_stop_where_the_list_and_the_default_say() {
    let svg = slide(&text_box(
        [100.0, 100.0, 400.0, 200.0],
        &format!(
            r#"<a:lstStyle><a:lvl1pPr defTabSz="{}"/></a:lstStyle><a:p>{}</a:p><a:p><a:pPr defTabSz="0"/>{}</a:p><a:p><a:pPr><a:tabLst><a:tab pos="{}" algn="r"/></a:tabLst></a:pPr>{}</a:p>"#,
            emu(36.0),
            run(10, "a\tb\tc"),
            run(10, "d\te"),
            emu(300.0),
            run(10, "f\tright"),
        ),
    ));
    assert!(close(position(&svg, "b").0, 136.0), "{svg}");
    assert!(close(position(&svg, "c").0, 172.0), "{svg}");
    assert!(position(&svg, "e").0 < 107.0, "{svg}");
    let right = element(&svg, "right");
    let x = position(&svg, "right").0;
    assert!((370.0..385.0).contains(&x), "{right}");
}

#[test]
fn justified_lines_reach_the_edge_but_the_last_one_does_not() {
    let svg = slide(&text_box(
        [100.0, 100.0, 100.0, 200.0],
        &format!(
            r#"<a:p><a:pPr algn="just"/>{}</a:p>"#,
            run(10, "some words that fill a line and then end")
        ),
    ));
    let lines = svg
        .split("<text ")
        .filter(|text| text.contains("-text-1-"))
        .collect::<Vec<_>>();
    assert!(lines.len() > 2, "{svg}");
    let (last, others) = lines.split_last().unwrap();
    // Letters placed one by one are the ones that were spread.
    let placed = |line: &str| {
        line.split('>').next().unwrap().contains("x=\"100 ") || line.contains("<tspan x=\"100 ")
    };
    assert!(others.iter().all(|line| placed(line)), "{others:?}");
    assert!(!placed(last), "{last}");
}

#[test]
fn a_tiled_picture_repeats_at_its_printed_size() {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(150, 75, image::Rgba([0, 128, 255, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let with_resolution = |png: &[u8], per_meter: u32| {
        // `pHYs` goes right after the 25 bytes of `IHDR`.
        let mut chunk = b"pHYs".to_vec();
        chunk.extend(per_meter.to_be_bytes());
        chunk.extend(per_meter.to_be_bytes());
        chunk.push(1);
        let crc = crc32(&chunk);
        let mut result = png[..33].to_vec();
        result.extend(9_u32.to_be_bytes());
        result.extend(&chunk);
        result.extend(crc.to_be_bytes());
        result.extend(&png[33..]);
        result
    };
    let fill = r#"<a:prstGeom prst="rect"/><a:blipFill><a:blip r:embed="rId1"/><a:tile tx="0" ty="0" sx="50000" sy="100000" algn="tl"/></a:blipFill>"#;
    let tile = |png: &[u8]| {
        let svg = slide_with(
            &shape([100.0, 50.0, 300.0, 200.0], fill, "<a:bodyPr/><a:p/>"),
            &[("ppt/media/image1.tiff", png)],
        );
        let pattern = svg
            .split("<pattern ")
            .nth(1)
            .unwrap_or_else(|| panic!("{svg}"));
        let pattern = format!(" {}", pattern.split('>').next().unwrap());
        ["x", "y", "width", "height"].map(|name| attribute(&pattern, name).unwrap())
    };
    // 96 dots to the inch where the picture states nothing.
    assert_eq!(tile(&png), ["100", "50", "56.25", "56.25"]);
    // 150 dots to the inch are 5,906 to the metre.
    assert_eq!(
        tile(&with_resolution(&png, 5906)).map(|value| value.parse::<f64>().unwrap().round()),
        [100.0, 50.0, 36.0, 36.0]
    );
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0_u32, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (0_u32.wrapping_sub(crc & 1)))
        })
    })
}

#[test]
fn letters_and_lines_keep_their_gradient_and_scaled_ones_their_angle() {
    let colors = r#"<a:gsLst><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst>"#;
    let gradient = |scaled: u8| {
        format!(r#"<a:gradFill>{colors}<a:lin ang="2700000" scaled="{scaled}"/></a:gradFill>"#)
    };
    let svg = slide(&shape(
        [100.0, 100.0, 400.0, 100.0],
        &format!(
            r#"<a:prstGeom prst="rect"/>{}<a:ln w="25400">{}</a:ln>"#,
            gradient(1),
            gradient(0)
        ),
        &format!(
            r#"<a:bodyPr/><a:p><a:r><a:rPr sz="2000">{}</a:rPr><a:t>text</a:t></a:r></a:p>"#,
            gradient(0)
        ),
    ));
    assert_eq!(svg.matches("<linearGradient").count(), 3, "{svg}");
    let angles = svg
        .split("<linearGradient")
        .skip(1)
        .map(|gradient| {
            let [x1, y1, x2, y2] = ["x1", "y1", "x2", "y2"]
                .map(|name| attribute(gradient, name).unwrap().parse::<f64>().unwrap());
            (y2 - y1).atan2(x2 - x1).to_degrees().round()
        })
        .collect::<Vec<_>>();
    // 45 degrees of a square stretched to four times its height.
    assert!(
        angles.contains(&76.0) && angles.contains(&45.0),
        "{angles:?}"
    );
}

#[test]
fn patterns_have_the_dots_of_their_preset() {
    let pattern = |preset: &str| {
        let svg = slide(&shape(
            [100.0, 100.0, 60.0, 60.0],
            &format!(
                r#"<a:prstGeom prst="rect"/><a:pattFill prst="{preset}"><a:fgClr><a:srgbClr val="112233"/></a:fgClr><a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr></a:pattFill>"#
            ),
            "<a:bodyPr/><a:p/>",
        ));
        let from = svg
            .find("<pattern")
            .unwrap_or_else(|| panic!("{preset}: {svg}"));
        svg[from..svg.find("</pattern>").unwrap()].to_owned()
    };
    let seen = [
        "pct5",
        "pct50",
        "wave",
        "zigZag",
        "solidDmnd",
        "plaid",
        "sphere",
        "weave",
    ]
    .map(|preset| pattern(preset).split_once("<path").unwrap().1.to_owned());
    for (index, one) in seen.iter().enumerate() {
        assert!(!seen[index + 1..].contains(one), "{one}");
    }
    let tile = pattern("horzBrick");
    assert!(
        tile.contains("width=\"6\"") && tile.contains("height=\"6\""),
        "{tile}"
    );
}

#[test]
fn a_solid_preset_has_a_lighter_and_a_darker_side() {
    let svg = slide(&shape(
        [100.0, 100.0, 60.0, 60.0],
        r#"<a:prstGeom prst="cube"/><a:solidFill><a:srgbClr val="4472C4"/></a:solidFill><a:ln w="12700"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln>"#,
        "<a:bodyPr/><a:p/>",
    ));
    assert_eq!(svg.matches("-shade-").count(), 2, "{svg}");
    assert_eq!(svg.matches("-outline\"").count(), 1, "{svg}");
}

#[test]
fn symbols_are_the_characters_that_their_font_draws() {
    let svg = slide(&text_box(
        [100.0, 100.0, 300.0, 200.0],
        r#"<a:p><a:r><a:rPr sz="1000"><a:sym typeface="Wingdings"/></a:rPr><a:t>to &#xF0E0;</a:t></a:r></a:p><a:p><a:r><a:rPr sz="1000"><a:latin typeface="Wingdings 2"/></a:rPr><a:t>P</a:t></a:r></a:p>"#,
    ));
    assert!(svg.contains(">to \u{2192}</tspan>"), "{svg}");
    assert!(svg.contains(">\u{2713}</tspan>"), "{svg}");
}

fn text_box(frame: [f64; 4], paragraphs: &str) -> String {
    shape(
        frame,
        "",
        &format!(r#"<a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>{paragraphs}"#),
    )
}

#[test]
fn line_spacing_moves_the_baseline_as_powerpoint_does() {
    let spaced = |spacing: &str| {
        let run = |text| {
            format!(
                r#"<a:r><a:rPr sz="2000"><a:latin typeface="Arial"/></a:rPr><a:t>{text}</a:t></a:r>"#
            )
        };
        let paragraph = |text| {
            format!(
                "<a:p><a:pPr><a:lnSpc>{spacing}</a:lnSpc></a:pPr>{}</a:p>",
                run(text)
            )
        };
        let svg = slide(&text_box(
            [100.0, 100.0, 300.0, 200.0],
            &format!("{}{}", paragraph("one"), paragraph("two")),
        ));
        let (first, second) = (position(&svg, "one").1, position(&svg, "two").1);
        (first - 100.0, second - first)
    };
    // A line is 1.2 times as high as its text, and Arial has 1854 of its 2288
    // units above the baseline.
    let single = 24.0 * 1854.0 / 2288.0;
    let (first, pitch) = spaced(r#"<a:spcPct val="100000"/>"#);
    assert!(
        close(first, single) && close(pitch, 24.0),
        "{first} {pitch}"
    );
    // A closer line loses its top.
    let (first, pitch) = spaced(r#"<a:spcPct val="80000"/>"#);
    assert!(
        close(first, single - 4.8) && close(pitch, 19.2),
        "{first} {pitch}"
    );
    // A wider one keeps a quarter below the baseline.
    let (first, pitch) = spaced(r#"<a:spcPct val="150000"/>"#);
    assert!(close(first, 27.0) && close(pitch, 36.0), "{first} {pitch}");
    let (_, pitch) = spaced(r#"<a:spcPts val="3000"/>"#);
    assert!(close(pitch, 30.0), "{pitch}");
}

#[test]
fn bullets_and_first_lines_hang_from_the_margin() {
    let paragraph = |margin: f64, indent: f64, bullet: &str, text: &str| {
        format!(
            r#"<a:p><a:pPr marL="{}" indent="{}">{bullet}</a:pPr>{}</a:p>"#,
            emu(margin),
            emu(indent),
            run(10, text)
        )
    };
    let dash = r#"<a:buFont typeface="Arial"/><a:buChar char="-"/>"#;
    let svg = slide(&text_box(
        [100.0, 100.0, 300.0, 200.0],
        &[
            paragraph(30.0, -30.0, dash, "hanging"),
            paragraph(12.0, 12.0, dash, "pushed"),
            paragraph(40.0, -40.0, "<a:buNone/>", "a\tb"),
            paragraph(0.0, 0.0, dash, "beside"),
        ]
        .concat(),
    ));
    assert!(close(position(&svg, "hanging").0, 130.0), "{svg}");
    assert!(close(position(&svg, "pushed").0, 124.0), "{svg}");
    let bullets = svg
        .split("<text ")
        .filter(|text| text.contains("-bullet-"))
        .map(|text| attribute(&format!(" {text}"), "x").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(bullets, ["100", "112", "100"]);
    // The margin of a paragraph whose first line hangs is a tab stop.
    assert!(close(position(&svg, "a").0, 100.0), "{svg}");
    assert!(close(position(&svg, "b").0, 140.0), "{svg}");
    // Without an indent the text follows its bullet, which is a third of an
    // em wide in Arial.
    assert!(close(position(&svg, "beside").0, 103.33), "{svg}");
}

#[test]
fn tabs_stop_where_the_list_and_the_default_say() {
    let svg = slide(&text_box(
        [100.0, 100.0, 400.0, 200.0],
        &format!(
            r#"<a:lstStyle><a:lvl1pPr defTabSz="{}"/></a:lstStyle><a:p>{}</a:p><a:p><a:pPr defTabSz="0"/>{}</a:p><a:p><a:pPr><a:tabLst><a:tab pos="{}" algn="r"/></a:tabLst></a:pPr>{}</a:p>"#,
            emu(36.0),
            run(10, "a\tb\tc"),
            run(10, "d\te"),
            emu(300.0),
            run(10, "f\tright"),
        ),
    ));
    assert!(close(position(&svg, "b").0, 136.0), "{svg}");
    assert!(close(position(&svg, "c").0, 172.0), "{svg}");
    assert!(position(&svg, "e").0 < 107.0, "{svg}");
    let right = element(&svg, "right");
    let x = position(&svg, "right").0;
    assert!((370.0..385.0).contains(&x), "{right}");
}

#[test]
fn justified_lines_reach_the_edge_but_the_last_one_does_not() {
    let svg = slide(&text_box(
        [100.0, 100.0, 100.0, 200.0],
        &format!(
            r#"<a:p><a:pPr algn="just"/>{}</a:p>"#,
            run(10, "some words that fill a line and then end")
        ),
    ));
    let lines = svg
        .split("<text ")
        .filter(|text| text.contains("-text-1-"))
        .collect::<Vec<_>>();
    assert!(lines.len() > 2, "{svg}");
    let (last, others) = lines.split_last().unwrap();
    // Letters placed one by one are the ones that were spread.
    let placed = |line: &str| {
        line.split('>').next().unwrap().contains("x=\"100 ") || line.contains("<tspan x=\"100 ")
    };
    assert!(others.iter().all(|line| placed(line)), "{others:?}");
    assert!(!placed(last), "{last}");
}

#[test]
fn a_tiled_picture_repeats_at_its_printed_size() {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(150, 75, image::Rgba([0, 128, 255, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let with_resolution = |png: &[u8], per_meter: u32| {
        // `pHYs` goes right after the 25 bytes of `IHDR`.
        let mut chunk = b"pHYs".to_vec();
        chunk.extend(per_meter.to_be_bytes());
        chunk.extend(per_meter.to_be_bytes());
        chunk.push(1);
        let crc = crc32(&chunk);
        let mut result = png[..33].to_vec();
        result.extend(9_u32.to_be_bytes());
        result.extend(&chunk);
        result.extend(crc.to_be_bytes());
        result.extend(&png[33..]);
        result
    };
    let fill = r#"<a:prstGeom prst="rect"/><a:blipFill><a:blip r:embed="rId1"/><a:tile tx="0" ty="0" sx="50000" sy="100000" algn="tl"/></a:blipFill>"#;
    let tile = |png: &[u8]| {
        let svg = slide_with(
            &shape([100.0, 50.0, 300.0, 200.0], fill, "<a:bodyPr/><a:p/>"),
            &[("ppt/media/image1.tiff", png)],
        );
        let pattern = svg
            .split("<pattern ")
            .nth(1)
            .unwrap_or_else(|| panic!("{svg}"));
        let pattern = format!(" {}", pattern.split('>').next().unwrap());
        ["x", "y", "width", "height"].map(|name| attribute(&pattern, name).unwrap())
    };
    // 96 dots to the inch where the picture states nothing.
    assert_eq!(tile(&png), ["100", "50", "56.25", "56.25"]);
    // 150 dots to the inch are 5,906 to the metre.
    assert_eq!(
        tile(&with_resolution(&png, 5906)).map(|value| value.parse::<f64>().unwrap().round()),
        [100.0, 50.0, 36.0, 36.0]
    );
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0_u32, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (0_u32.wrapping_sub(crc & 1)))
        })
    })
}

#[test]
fn letters_and_lines_keep_their_gradient_and_scaled_ones_their_angle() {
    let colors = r#"<a:gsLst><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst>"#;
    let gradient = |scaled: u8| {
        format!(r#"<a:gradFill>{colors}<a:lin ang="2700000" scaled="{scaled}"/></a:gradFill>"#)
    };
    let svg = slide(&shape(
        [100.0, 100.0, 400.0, 100.0],
        &format!(
            r#"<a:prstGeom prst="rect"/>{}<a:ln w="25400">{}</a:ln>"#,
            gradient(1),
            gradient(0)
        ),
        &format!(
            r#"<a:bodyPr/><a:p><a:r><a:rPr sz="2000">{}</a:rPr><a:t>text</a:t></a:r></a:p>"#,
            gradient(0)
        ),
    ));
    assert_eq!(svg.matches("<linearGradient").count(), 3, "{svg}");
    let angles = svg
        .split("<linearGradient")
        .skip(1)
        .map(|gradient| {
            let [x1, y1, x2, y2] = ["x1", "y1", "x2", "y2"]
                .map(|name| attribute(gradient, name).unwrap().parse::<f64>().unwrap());
            (y2 - y1).atan2(x2 - x1).to_degrees().round()
        })
        .collect::<Vec<_>>();
    // 45 degrees of a square stretched to four times its height.
    assert!(
        angles.contains(&76.0) && angles.contains(&45.0),
        "{angles:?}"
    );
}

#[test]
fn patterns_have_the_dots_of_their_preset() {
    let pattern = |preset: &str| {
        let svg = slide(&shape(
            [100.0, 100.0, 60.0, 60.0],
            &format!(
                r#"<a:prstGeom prst="rect"/><a:pattFill prst="{preset}"><a:fgClr><a:srgbClr val="112233"/></a:fgClr><a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr></a:pattFill>"#
            ),
            "<a:bodyPr/><a:p/>",
        ));
        let from = svg
            .find("<pattern")
            .unwrap_or_else(|| panic!("{preset}: {svg}"));
        svg[from..svg.find("</pattern>").unwrap()].to_owned()
    };
    let seen = [
        "pct5",
        "pct50",
        "wave",
        "zigZag",
        "solidDmnd",
        "plaid",
        "sphere",
        "weave",
    ]
    .map(|preset| pattern(preset).split_once("<path").unwrap().1.to_owned());
    for (index, one) in seen.iter().enumerate() {
        assert!(!seen[index + 1..].contains(one), "{one}");
    }
    let tile = pattern("horzBrick");
    assert!(
        tile.contains("width=\"6\"") && tile.contains("height=\"6\""),
        "{tile}"
    );
}

#[test]
fn a_solid_preset_has_a_lighter_and_a_darker_side() {
    let svg = slide(&shape(
        [100.0, 100.0, 60.0, 60.0],
        r#"<a:prstGeom prst="cube"/><a:solidFill><a:srgbClr val="4472C4"/></a:solidFill><a:ln w="12700"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln>"#,
        "<a:bodyPr/><a:p/>",
    ));
    assert_eq!(svg.matches("-shade-").count(), 2, "{svg}");
    assert_eq!(svg.matches("-outline\"").count(), 1, "{svg}");
}

#[test]
fn symbols_are_the_characters_that_their_font_draws() {
    let svg = slide(&text_box(
        [100.0, 100.0, 300.0, 200.0],
        r#"<a:p><a:r><a:rPr sz="1000"><a:sym typeface="Wingdings"/></a:rPr><a:t>to &#xF0E0;</a:t></a:r></a:p><a:p><a:r><a:rPr sz="1000"><a:latin typeface="Wingdings 2"/></a:rPr><a:t>P</a:t></a:r></a:p>"#,
    ));
    assert!(svg.contains(">to \u{2192}</tspan>"), "{svg}");
    assert!(svg.contains(">\u{2713}</tspan>"), "{svg}");
}
