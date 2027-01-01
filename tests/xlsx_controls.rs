//! Form controls, embedded objects and header pictures of a workbook, of which
//! the VML part says more than the sheet.

use std::fs::{self, File};
use std::io::{Cursor, Write};

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const NAMESPACES: &str = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// The first page of a workbook whose sheet has the VML shapes as `rId1` and a
/// picture as `rId2`, and all warnings. The VML part has the picture as `rId1`.
fn convert(sheet: &str, shapes: &str) -> (String, Vec<String>) {
    let vml = format!(
        r#"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="urn:schemas-microsoft-com:office:excel">{shapes}</xml>"#
    );
    convert_parts(sheet, "vmlDrawing", &vml)
}

/// The same with any part of a kind in place of the VML.
fn convert_parts(sheet: &str, kind: &str, part: &str) -> (String, Vec<String>) {
    let mut png = Vec::new();
    image::DynamicImage::new_rgb8(8, 8)
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let relationship = |id: u32, kind: &str, target: &str| {
        format!(r#"<Relationship Id="rId{id}" Type="{OFFICE}/{kind}" Target="{target}"/>"#)
    };
    let parts: [(&str, Vec<u8>); 7] = [
        (
            "xl/workbook.xml",
            format!(r#"<workbook {NAMESPACES}><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>"#).into(),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!("<Relationships>{}</Relationships>", relationship(1, "worksheet", "worksheets/sheet1.xml")).into(),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(r#"<worksheet {NAMESPACES}><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="H1" t="inlineStr"><is><t>Osaka</t></is></c></row><row r="2"><c r="H2" t="inlineStr"><is><t>Kyoto</t></is></c></row></sheetData>{sheet}</worksheet>"#).into(),
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            format!(
                "<Relationships>{}{}</Relationships>",
                relationship(1, kind, "../drawings/vmlDrawing1.vml"),
                relationship(2, "image", "../media/image1.png")
            ).into(),
        ),
        (
            "xl/drawings/vmlDrawing1.vml",
            part.into(),
        ),
        (
            "xl/drawings/_rels/vmlDrawing1.vml.rels",
            format!("<Relationships>{}</Relationships>", relationship(1, "image", "../media/image1.png")).into(),
        ),
        ("xl/media/image1.png", png),
    ];
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("book.xlsx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    for (name, content) in &parts {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let svg = fs::read_to_string(output.join(&report.pages[0].svg)).unwrap();
    let mut warnings = report.warnings;
    warnings.extend(report.pages.into_iter().flat_map(|page| page.warnings));
    (svg, warnings)
}

/// A control of a kind in the cells B2 to C3, with its text and its data.
fn control(id: u32, kind: &str, text: &str, data: &str) -> String {
    format!(
        r##"<v:shape id="_x0000_s{id}" type="#_x0000_t201" style='position:absolute;margin-left:54pt;margin-top:20pt;width:96pt;height:30pt' filled="f" fillcolor="window [65]" stroked="f" strokecolor="windowText [64]"><v:textbox><div style='text-align:left'>{text}</div></v:textbox><x:ClientData ObjectType="{kind}"><x:Anchor>
            1, 0, 1, 0, 3, 0, 3, 0</x:Anchor>{data}</x:ClientData></v:shape>"##
    )
}

const LEGACY: &str = r#"<legacyDrawing r:id="rId1"/>"#;

fn font(text: &str) -> String {
    format!(r##"<font face="MS UI Gothic" size="180" color="#FF0000">{text}</font>"##)
}

#[test]
fn a_check_box_shows_its_text_and_whether_it_is_checked() {
    let plain = control(1025, "Checkbox", &font("I &amp; you"), "");
    let (svg, warnings) = convert(LEGACY, &plain);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(svg.contains("I &amp; you"), "{svg}");
    assert!(
        svg.contains("MS UI Gothic") && svg.contains("#FF0000"),
        "{svg}"
    );
    let marks = |svg: &str| svg.matches("<path ").count();
    let checked = control(
        1025,
        "Checkbox",
        &font("I &amp; you"),
        "<x:Checked>1</x:Checked>",
    );
    assert_eq!(marks(&convert(LEGACY, &checked).0), marks(&svg) + 1);
}

#[test]
fn a_control_that_is_hidden_or_does_not_print_is_left_out_with_nothing_said() {
    let quiet = control(
        1025,
        "Button",
        &font("Go"),
        "<x:PrintObject>False</x:PrintObject>",
    );
    let hidden = control(1026, "Label", &font("Secret"), "")
        .replace("position:absolute;", "position:absolute;visibility:hidden;");
    let (svg, warnings) = convert(LEGACY, &(quiet + &hidden));
    assert!(!svg.contains(">Go<") && !svg.contains("Secret"), "{svg}");
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn a_list_shows_the_cells_it_reads_and_a_box_only_the_chosen_one() {
    let data = "<x:FmlaRange>$H$1:$H$2</x:FmlaRange><x:Sel>2</x:Sel>";
    let count = |svg: &str, text: &str| svg.matches(&format!(">{text}<")).count();
    let (svg, _) = convert(LEGACY, &control(1025, "List", "", data));
    assert_eq!(
        (count(&svg, "Osaka"), count(&svg, "Kyoto")),
        (2, 2),
        "{svg}"
    );
    let (svg, _) = convert(LEGACY, &control(1025, "Drop", "", data));
    assert_eq!(
        (count(&svg, "Osaka"), count(&svg, "Kyoto")),
        (1, 2),
        "{svg}"
    );
}

#[test]
fn every_kind_of_control_is_drawn_where_its_anchor_says() {
    for kind in ["Radio", "GBox", "Label", "Button", "Scroll", "Spin"] {
        let (svg, warnings) = convert(LEGACY, &control(1025, kind, &font("Name"), ""));
        assert!(warnings.is_empty(), "{kind}: {warnings:?}");
        let has_text = !matches!(kind, "Scroll" | "Spin");
        assert_eq!(svg.contains("Name"), has_text, "{kind}: {svg}");
        assert!(has_text || svg.contains("#F0F0F0"), "{kind}: {svg}");
    }
    let (_, warnings) = convert(LEGACY, &control(1025, "Dialog", "", ""));
    assert!(
        warnings.iter().any(|warning| warning.contains("Dialog")),
        "{warnings:?}"
    );
}

/// An embedded object whose picture the VML part cuts to its right half.
fn object(id: u32, attributes: &str) -> String {
    format!(
        r##"<v:shape id="_x0000_s{id}" type="#_x0000_t75" style='position:absolute;margin-left:54pt;margin-top:20pt;width:96pt;height:30pt' {attributes}><v:imagedata o:relid="rId1" cropleft="32768f"/><x:ClientData ObjectType="Pict"><x:Anchor>1, 0, 1, 0, 3, 0, 3, 0</x:Anchor></x:ClientData></v:shape>"##
    )
}

/// The left side and the width of the first picture.
fn picture(svg: &str) -> [f64; 2] {
    let image = &svg[svg.find("<image ").expect("no picture")..];
    [" x=\"", " width=\""].map(|name| {
        let value = &image[image.find(name).unwrap() + name.len()..];
        value[..value.find('"').unwrap()].parse().unwrap()
    })
}

#[test]
fn an_embedded_object_shows_the_part_of_its_picture_that_excel_shows() {
    let sheet = |properties: &str| {
        format!(
            r#"{LEGACY}<oleObjects><oleObject progId="Drawing.1" shapeId="1025" r:id="rId9">{properties}</oleObject></oleObjects>"#
        )
    };
    let today = sheet(
        r#"<objectPr r:id="rId2"><anchor><from><col>1</col><colOff>0</colOff><row>1</row><rowOff>0</rowOff></from><to><col>3</col><colOff>0</colOff><row>3</row><rowOff>0</rowOff></to></anchor></objectPr>"#,
    );
    let (svg, warnings) = convert(&today, &object(1025, ""));
    assert!(warnings.is_empty(), "{warnings:?}");
    let [x, width] = picture(&svg);
    let (whole, _) = convert(
        &today,
        &object(1025, "").replace(r#" cropleft="32768f""#, ""),
    );
    let [left, room] = picture(&whole);
    assert!((width - 2.0 * room).abs() < 0.01, "{width} {room}");
    assert!((x - (left - room)).abs() < 0.01, "{x} {left}");
    // Before Excel 2010 the picture and its place stood in the VML part alone.
    let (before, warnings) = convert(&sheet(""), &object(1025, ""));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(picture(&before), [x, width]);
    // One with a fill and a line has them behind and around it.
    let framed = object(
        1025,
        r##"filled="t" fillcolor="#ffff99" stroked="t" strokecolor="windowText [64]""##,
    );
    let (framed, _) = convert(&today, &framed);
    assert!(framed.find("#FFFF99").unwrap() < framed.find("<image ").unwrap());
}

#[test]
fn a_shape_in_a_group_stands_by_the_measure_of_the_group() {
    let inner = object(1025, "")
        .replace(
            "margin-left:54pt;margin-top:20pt;width:96pt;height:30pt",
            "left:60;top:0;width:50;height:20",
        )
        .replace("<x:Anchor>1, 0, 1, 0, 3, 0, 3, 0</x:Anchor>", "")
        .replace(r#" cropleft="32768f""#, "");
    let group = format!(
        r#"<v:group id="_x0000_s1026" style='position:absolute;margin-left:30pt;margin-top:20pt;width:100pt;height:40pt' coordorigin="10,0" coordsize="200,80">{inner}</v:group>"#
    );
    let sheet = format!(
        r#"{LEGACY}<controls><control shapeId="1025" r:id="rId9" name="CheckBox1"/></controls>"#
    );
    let (svg, warnings) = convert(&sheet, &group);
    assert!(warnings.is_empty(), "{warnings:?}");
    let [x, width] = picture(&svg);
    // 30pt, and 50 of the 200 units that are 100pt.
    assert!((x / width - 55.0 / 25.0).abs() < 0.01, "{x} {width}");
}

#[test]
fn a_header_picture_is_cut_and_washed_out_as_the_file_says() {
    let sheet = r#"<pageSetup paperSize="9"/><headerFooter><oddHeader>&amp;C&amp;G</oddHeader></headerFooter><legacyDrawingHF r:id="rId1"/>"#;
    let shape = |attributes: &str| {
        format!(
            r##"<v:shape id="CH" o:spid="_x0000_s1025" type="#_x0000_t75" style='position:absolute;width:96pt;height:30pt'><v:imagedata o:relid="rId1" {attributes}/></v:shape>"##
        )
    };
    let (svg, warnings) = convert(sheet, &shape(""));
    assert!(warnings.is_empty(), "{warnings:?}");
    let [x, width] = picture(&svg);
    assert!((width - 96.0).abs() < 0.01);
    assert!(!svg.contains("<filter"), "{svg}");
    let (svg, _) = convert(
        sheet,
        &shape(r#"cropleft=".25" cropright="16384f" gain="19661f" blacklevel="22938f""#),
    );
    let [cut, whole] = picture(&svg);
    assert!((whole - 192.0).abs() < 0.01);
    assert!((cut - (x - 48.0)).abs() < 0.01, "{cut} {x}");
    assert!(svg.contains("<filter"), "{svg}");
}

/// The first page of a sheet with a picture of these shape properties.
fn with_picture(properties: &str) -> String {
    let drawing = format!(
        r#"<wsDr xmlns:a="a" xmlns:r="r"><twoCellAnchor><from><col>1</col><colOff>0</colOff><row>1</row><rowOff>0</rowOff></from><to><col>4</col><colOff>0</colOff><row>9</row><rowOff>0</rowOff></to><pic><nvPicPr><cNvPr id="2" name="Photo" descr="A photo"/></nvPicPr><blipFill><a:blip r:embed="rId1"/></blipFill><spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="9" cy="9"/></a:xfrm>{properties}</spPr></pic></twoCellAnchor></wsDr>"#
    );
    // The part that is VML elsewhere is the drawing here.
    let (svg, warnings) = convert_parts(r#"<drawing r:id="rId1"/>"#, "drawing", &drawing);
    assert!(warnings.is_empty(), "{warnings:?}");
    svg
}

#[test]
fn a_picture_on_a_sheet_has_its_shape_its_shadow_and_its_turn_in_depth() {
    let plain = with_picture(r#"<a:prstGeom prst="rect"/>"#);
    let clips = |svg: &str| svg.matches("<clipPath").count();
    let rounded = with_picture(r#"<a:prstGeom prst="roundRect"/>"#);
    assert_eq!(clips(&rounded), clips(&plain) + 1, "{rounded}");
    let shadow = with_picture(
        r#"<a:prstGeom prst="rect"/><a:effectLst><a:outerShdw blurRad="76200" dist="76200" dir="2700000"><a:srgbClr val="102030"/></a:outerShdw></a:effectLst>"#,
    );
    assert!(shadow.contains("#102030"), "{shadow}");
    let seen = with_picture(
        r#"<a:prstGeom prst="rect"/><a:scene3d><a:camera prst="isometricRightUp"/></a:scene3d>"#,
    );
    let image = &seen[seen.find("<image ").unwrap()..];
    assert!(
        image.split('>').next().unwrap().contains("matrix("),
        "{image}"
    );
    // All of them are the same picture to a reader.
    for svg in [plain, rounded, shadow, seen] {
        assert_eq!(svg.matches("<image ").count(), 1, "{svg}");
        assert!(svg.contains("A photo"), "{svg}");
    }
}

#[test]
fn the_members_of_a_group_turn_and_mirror_with_it() {
    let drawn = |group: &str| {
        let drawing = format!(
            r#"<wsDr xmlns:a="a" xmlns:r="r"><absoluteAnchor><pos x="1270000" y="1270000"/><ext cx="2540000" cy="1270000"/><grpSp><nvGrpSpPr><cNvPr id="1" name="G"/></nvGrpSpPr><grpSpPr><a:xfrm {group}><a:off x="1270000" y="1270000"/><a:ext cx="2540000" cy="1270000"/><a:chOff x="0" y="0"/><a:chExt cx="200" cy="100"/></a:xfrm></grpSpPr><sp><nvSpPr><cNvPr id="2" name="S"/></nvSpPr><spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="40" cy="20"/></a:xfrm><a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="445566"/></a:solidFill></spPr></sp></grpSp></absoluteAnchor></wsDr>"#
        );
        let (svg, warnings) = convert_parts(r#"<drawing r:id="rId1"/>"#, "drawing", &drawing);
        assert!(warnings.is_empty(), "{warnings:?}");
        let at = svg.find("#445566").unwrap();
        let path = &svg[svg[..at].rfind('<').unwrap()..];
        let path = &path[..path.find("/>").unwrap()];
        let numbers = |name: &str| {
            let (_, value) = path.split_once(name)?;
            let value = value
                .split(|c: char| !matches!(c, '0'..='9' | '.' | '-' | ' '))
                .next()?;
            Some(
                value
                    .split_whitespace()
                    .map(|number| number.parse::<f64>().unwrap())
                    .collect::<Vec<_>>(),
            )
        };
        // The top left corner of the box, and what moves it.
        let corner = numbers(" d=\"M").unwrap();
        let matrix = numbers("matrix(").unwrap_or(vec![1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let (x, y) = (corner[0], corner[1]);
        let [a, b, c, d, e, f] = matrix[..] else {
            panic!("{path}")
        };
        [a * x + c * y + e, b * x + d * y + f].map(f64::round)
    };
    // A box of 200 by 100 from (100, 100), and its top left corner.
    assert_eq!(drawn(""), [100.0, 100.0]);
    assert_eq!(drawn(r#"rot="5400000""#), [250.0, 50.0]);
    assert_eq!(drawn(r#"flipH="1""#), [300.0, 100.0]);
    assert_eq!(drawn(r#"rot="10800000" flipV="1""#), [300.0, 100.0]);
}
