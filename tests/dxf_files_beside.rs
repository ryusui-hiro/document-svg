//! A DXF drawing keeps its pictures, the drawings it refers to and its plot
//! styles in files of their own. Those lying beside it are used, and nothing
//! outside its folder is opened.

use std::fs;
use std::io::Write;
use std::path::Path;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;

/// Group codes and values, one pair to a line.
fn pairs(text: &str) -> String {
    text.split(['\n', ';'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (code, value) = line.split_once(' ').unwrap_or((line, ""));
            format!("{code}\n{value}\n")
        })
        .collect()
}

fn drawing(layers: &str, blocks: &str, entities: &str, objects: &str) -> String {
    pairs(&format!(
        "0 SECTION; 2 HEADER; 9 $ACADVER; 1 AC1032; 0 ENDSEC
         0 SECTION; 2 TABLES
         0 TABLE; 2 BLOCK_RECORD; 0 BLOCK_RECORD; 5 1F; 2 *Model_Space; 0 ENDTAB
         0 TABLE; 2 LAYER; {layers}; 0 ENDTAB; 0 ENDSEC
         0 SECTION; 2 BLOCKS; {blocks}; 0 ENDSEC
         0 SECTION; 2 ENTITIES; {entities}; 0 ENDSEC
         0 SECTION; 2 OBJECTS; {objects}; 0 ENDSEC; 0 EOF"
    ))
}

fn convert(folder: &Path, source: &str) -> (String, Vec<String>) {
    let input = folder.join("drawing.dxf");
    fs::write(&input, source).unwrap();
    let output = TempDir::new().unwrap();
    let output = output.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let page = fs::read_to_string(output.join("page-0001.svg")).unwrap();
    (page, report.warnings)
}

fn png() -> Vec<u8> {
    let picture = image::RgbImage::from_pixel(4, 2, image::Rgb([10, 200, 30]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

const FRAME: &str = "0 LINE; 8 0; 10 0; 20 0; 11 100; 21 100";
/// Four pixels by two, 10 units to a pixel, with its corner at 20, 30.
const PICTURE: &str = "0 IMAGE; 5 A0; 8 PHOTO; 10 20; 20 30; 11 10; 21 0; 12 0; 22 10; 13 4; \
                       23 2; 340 B0; 70 7; 280 0; 283 0; 71 1; 91 2; 14 -0.5; 24 -0.5; 14 3.5; 24 1.5";

#[test]
fn a_picture_beside_the_drawing_is_shown_in_its_place() {
    let folder = TempDir::new().unwrap();
    fs::create_dir(folder.path().join("Photos")).unwrap();
    fs::write(folder.path().join("Photos/site.PNG"), png()).unwrap();
    let source = drawing(
        "",
        "",
        &format!("{FRAME}; {PICTURE}"),
        r"0 IMAGEDEF; 5 B0; 1 .\photos\Site.png; 10 4; 20 2",
    );
    let (page, warnings) = convert(folder.path(), &source);
    assert!(page.contains("data:image/png;base64,"), "{warnings:?}");
    let image = page.split("<image").nth(1).unwrap();
    let number = |name: &str| -> f64 {
        let value = image.split(&format!(" {name}=\"")).nth(1).unwrap();
        value.split('"').next().unwrap().parse().unwrap()
    };
    // Twice as wide as high, and 40 of the 100 units wide.
    assert!((number("width") / number("height") - 2.0).abs() < 1e-3);
    assert!((number("width") - 1200.0 / 1.1 * 0.4).abs() < 0.5);
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn a_picture_shows_only_what_its_outline_leaves() {
    let folder = TempDir::new().unwrap();
    fs::write(folder.path().join("site.png"), png()).unwrap();
    // A triangle.
    let clipped = PICTURE.replace(
        "280 0; 283 0; 71 1; 91 2; 14 -0.5; 24 -0.5; 14 3.5; 24 1.5",
        "280 1; 283 40; 71 2; 91 3; 14 0; 24 0; 14 3; 24 0; 14 0; 24 1",
    );
    assert_ne!(clipped, PICTURE);
    let source = drawing(
        "",
        "",
        &format!("{FRAME}; {clipped}"),
        r"0 IMAGEDEF; 5 B0; 1 D:\jobs\2026\site.png; 10 4; 20 2
          0 RASTERVARIABLES; 5 C0; 70 0",
    );
    let (page, _) = convert(folder.path(), &source);
    assert!(page.contains("<clipPath") && page.contains("clip-path=\"url(#clip-1)\""));
    // Faded by 40 per cent, and without a frame.
    assert!(page.contains("opacity=\"0.6\""), "{page}");
    let photo = page.split("id=\"layer-PHOTO\"").nth(1).unwrap();
    assert!(!photo.contains("<path"), "{photo}");
}

#[test]
fn a_file_outside_the_folder_is_not_opened() {
    let folder = TempDir::new().unwrap();
    fs::write(folder.path().join("secret.png"), png()).unwrap();
    let inside = folder.path().join("drawings");
    fs::create_dir(&inside).unwrap();
    for path in [
        r"..\secret.png".to_owned(),
        folder.path().join("secret.png").display().to_string(),
        "%2e%2e/secret.png".to_owned(),
        "https://example.invalid/secret.png".to_owned(),
    ] {
        let source = drawing(
            "",
            "",
            &format!("{FRAME}; {PICTURE}"),
            &format!("0 IMAGEDEF; 5 B0; 1 {path}; 10 4; 20 2"),
        );
        let (page, warnings) = convert(&inside, &source);
        assert!(!page.contains("<image"), "{path}");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("pictures were not found") && w.contains("secret.png")),
            "{warnings:?}"
        );
    }
}

/// A circle on layer WALL, a line on layer 0 and a block of its own.
fn site() -> String {
    drawing(
        "0 LAYER; 2 WALL; 70 0; 62 5; 6 CONTINUOUS; 0 LAYER; 2 HIDDEN; 70 0; 62 3; 6 CONTINUOUS",
        "0 BLOCK; 8 0; 2 DOOR; 70 0; 10 0; 20 0; 0 CIRCLE; 8 0; 10 0; 20 0; 40 2; 0 ENDBLK; 8 0",
        "0 CIRCLE; 8 WALL; 10 10; 20 10; 40 5
         0 LINE; 8 0; 10 0; 20 0; 11 20; 21 0
         0 CIRCLE; 8 HIDDEN; 10 10; 20 10; 40 1
         0 INSERT; 8 WALL; 2 DOOR; 10 3; 20 3",
        "",
    )
}

#[test]
fn a_drawing_referred_to_is_drawn_with_layers_named_after_it() {
    let folder = TempDir::new().unwrap();
    fs::write(folder.path().join("site.dxf"), site()).unwrap();
    // The reference names the original format; its DXF lies beside. The
    // outer drawing freezes one of its layers and refers to it twice.
    let source = drawing(
        "0 LAYER; 2 PLAN; 70 0; 62 1; 6 CONTINUOUS; 0 LAYER; 2 SITE|HIDDEN; 70 1; 62 3",
        r"0 BLOCK; 8 0; 2 SITE; 70 4; 10 0; 20 0; 1 C:\plans\Site.dwg; 0 ENDBLK; 8 0",
        "0 INSERT; 8 PLAN; 2 SITE; 10 0; 20 0; 0 INSERT; 8 PLAN; 2 SITE; 10 50; 20 0; 50 90",
        "",
    );
    let (page, warnings) = convert(folder.path(), &source);
    assert!(warnings.is_empty(), "{warnings:?}");
    let group = |role: &str| {
        page.split(&format!("data-semantic-role=\"cad:layer:{role}\""))
            .nth(1)
            .map(|rest| rest.split("</g>").next().unwrap().to_owned())
    };
    let wall = group("SITE|WALL").expect("the layer of the other drawing");
    assert_eq!(wall.matches("<path").count(), 4, "{wall}");
    assert!(wall.contains("#0000ff"));
    // What lies on layer 0 there takes the layer of the reference.
    assert!(group("PLAN").is_some_and(|plan| plan.contains("#ff0000")));
    assert!(group("SITE|HIDDEN").is_none());
}

#[test]
fn drawings_that_refer_to_each_other_come_to_an_end() {
    let folder = TempDir::new().unwrap();
    let refers = |name: &str| {
        drawing(
            "",
            &format!("0 BLOCK; 8 0; 2 X{name}; 70 4; 10 0; 20 0; 1 {name}.dxf; 0 ENDBLK; 8 0"),
            &format!("{FRAME}; 0 INSERT; 8 0; 2 X{name}; 10 5; 20 5"),
            "",
        )
    };
    fs::write(folder.path().join("a.dxf"), refers("b")).unwrap();
    fs::write(folder.path().join("b.dxf"), refers("a")).unwrap();
    let (page, _) = convert(folder.path(), &refers("a"));
    assert_eq!(page.matches("<path").count(), 3, "{page}");
}

#[test]
fn a_clipped_reference_shows_the_part_inside_its_outline() {
    let folder = TempDir::new().unwrap();
    let source = drawing(
        "",
        "0 BLOCK; 8 0; 2 GRID; 70 0; 10 0; 20 0; 0 LINE; 8 0; 10 -1000; 20 5; 11 1000; 21 5
         0 ENDBLK; 8 0",
        "0 LINE; 8 0; 10 0; 20 0; 11 100; 21 50
         0 INSERT; 5 A1; 102 {ACAD_XDICTIONARY; 360 D1; 102 }; 8 0; 2 GRID; 10 10; 20 10; 41 2; 42 2",
        "0 DICTIONARY; 5 D1; 3 ACAD_FILTER; 360 D2; 0 DICTIONARY; 5 D2; 3 SPATIAL; 360 D3
         0 SPATIAL_FILTER; 5 D3; 100 AcDbFilter; 100 AcDbSpatialFilter; 70 2; 10 30; 20 14; 10 50
         20 34; 210 0; 220 0; 230 1; 11 0; 21 0; 31 0; 71 1; 72 0; 73 0
         40 0.5; 40 0; 40 0; 40 -5; 40 0; 40 0.5; 40 0; 40 -5; 40 0; 40 0; 40 0.5; 40 0
         40 1; 40 0; 40 0; 40 0; 40 0; 40 1; 40 0; 40 0; 40 0; 40 0; 40 1; 40 0",
    );
    let (page, _) = convert(folder.path(), &source);
    // The clip runs from 30 to 50, and the hidden rest of the line does not
    // make the page any larger.
    let clip = page.split("<clipPath").nth(1).expect("a clip");
    let d = clip.split(" d=\"").nth(1).unwrap();
    let unit = 1200.0 / 110.0;
    let start: f64 = d[1..].split([' ', ',']).next().unwrap().parse().unwrap();
    assert!((start - 35.0 * unit).abs() < 0.1, "{d}");
}

fn plot_table(pens: &str, weights: &str) -> Vec<u8> {
    let text = format!(
        "description=\"\naci_table_available=TRUE\nplot_style{{\n{pens}}}\n\
         custom_lineweight_table{{\n{weights}}}\n"
    );
    let mut bytes = b"PIAFILEVERSION_2.0,CTBVER1,compress\r\npmzlibcodec".to_vec();
    bytes.extend([0; 12]);
    let mut encoder = flate2::write::ZlibEncoder::new(bytes, flate2::Compression::default());
    encoder.write_all(text.as_bytes()).unwrap();
    encoder.finish().unwrap()
}

/// A red line, one of the same red given in full, and an area that hides.
fn plotted_with(table: &str, flags: u32) -> String {
    drawing(
        "",
        "",
        "0 LINE; 8 A; 62 1; 370 30; 10 0; 20 0; 11 100; 21 100
         0 LINE; 8 B; 420 16711680; 370 30; 10 0; 20 0; 11 100; 21 90
         0 WIPEOUT; 8 C; 10 20; 20 20; 11 9; 21 0; 12 0; 22 9; 13 1; 23 1",
        &format!(
            "0 LAYOUT; 5 E1; 100 AcDbPlotSettings; 2 none_device; 70 {flags}; 7 {table}
             100 AcDbLayout; 1 Model; 71 0"
        ),
    )
}

fn layer(page: &str, name: &str) -> String {
    let rest = page.split(&format!("id=\"layer-{name}\"")).nth(1).unwrap();
    rest.split("</g>").next().unwrap().to_owned()
}

#[test]
fn a_drawing_plotted_in_monochrome_is_black() {
    let folder = TempDir::new().unwrap();
    let (page, warnings) = convert(folder.path(), &plotted_with("monochrome.ctb", 1712));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(layer(&page, "A").contains("#000000"));
    // Plot styles go by the number of a color, which this one has not.
    assert!(layer(&page, "B").contains("#ff0000"));
    assert!(layer(&page, "C").contains("#ffffff"));
    // A sheet that is not plotted with plot styles keeps its colors.
    let (page, _) = convert(folder.path(), &plotted_with("monochrome.ctb", 0));
    assert!(layer(&page, "A").contains("#ff0000"));
}

#[test]
fn a_plot_style_table_beside_the_drawing_sets_colors_and_weights() {
    let folder = TempDir::new().unwrap();
    let pens = " 0{\n  name=\"Color_1\n  color=-1040187137\n  color_policy=1\n  screen=50\n  \
                lineweight=2\n }\n";
    let source = plotted_with("Office Style.ctb", 1712);
    let (page, warnings) = convert(folder.path(), &source);
    assert!(layer(&page, "A").contains("#ff0000"));
    assert!(warnings.iter().any(|w| w.contains("Office Style.ctb")));

    let table = plot_table(pens, " 0=0.0\n 1=0.05\n 2=0.6\n");
    fs::write(folder.path().join("office style.CTB"), table).unwrap();
    let (page, warnings) = convert(folder.path(), &source);
    assert!(warnings.is_empty(), "{warnings:?}");
    // Blue at half strength, and twice as heavy as the line of 0.3 mm.
    let styled = layer(&page, "A");
    assert!(styled.contains("#8080ff"), "{styled}");
    let width = |group: &str| -> f64 {
        let value = group.split("stroke-width=\"").nth(1).unwrap();
        value.split('"').next().unwrap().parse().unwrap()
    };
    assert!((width(&styled) / width(&layer(&page, "B")) - 2.0).abs() < 0.01);
}

#[test]
fn an_area_hides_what_was_drawn_before_it_and_nothing_later() {
    let folder = TempDir::new().unwrap();
    let area = "0 SOLID; 5 11; 8 B; 62 3; 10 0; 20 0; 11 100; 21 0; 12 0; 22 100; 13 100; 23 100";
    let entities = format!(
        "0 LINE; 5 10; 8 A; 62 1; 10 0; 20 50; 11 100; 21 50; {area}
         0 LINE; 5 12; 8 A; 62 1; 10 50; 20 0; 11 50; 21 100"
    );
    let (page, _) = convert(folder.path(), &drawing("", "", &entities, ""));
    let at = |text: &str| {
        page.find(text)
            .unwrap_or_else(|| panic!("{text} in {page}"))
    };
    assert!(at("id=\"layer-A\"") < at("id=\"layer-B\""));
    assert!(at("id=\"layer-B\"") < at("id=\"layer-A.2\""));

    // Brought to the front, the area hides both, and one group is enough.
    let order = "0 SORTENTSTABLE; 5 F0; 330 E0; 100 AcDbSortentsTable; 330 1F; 331 11; 5 20";
    let (page, _) = convert(folder.path(), &drawing("", "", &entities, order));
    assert!(!page.contains("layer-A.2"));
    assert!(page.find("id=\"layer-A\"") < page.find("id=\"layer-B\""));
}

/// A shape font of the older kind, with capitals 8 units high.
fn shape_font(shapes: &[(u16, &[u8])]) -> Vec<u8> {
    let mut font = b"AutoCAD-86 shapes V1.0\r\n\x1a".to_vec();
    let word = |number: u16| number.to_le_bytes();
    let header: &[u8] = b"TEST\0\x08\x02\x00\x00";
    let mut records = vec![(0, header.to_vec())];
    for (number, program) in shapes {
        records.push((*number, [b"\0", *program, b"\0"].concat()));
    }
    font.extend(word(0));
    font.extend(word(records.last().unwrap().0));
    font.extend(word(records.len() as u16));
    for (number, record) in &records {
        font.extend(word(*number));
        font.extend(word(record.len() as u16));
    }
    for (_, record) in records {
        font.extend(record);
    }
    font.extend(b"EOF");
    font
}

/// A big font, whose numbers are the two bytes of Shift JIS.
fn big_font(number: u16, program: &[u8]) -> Vec<u8> {
    let mut font = b"AutoCAD-86 bigfont 1.0\r\n\x1a".to_vec();
    let start = (font.len() + 6 + 4 + 16) as u32;
    let header: &[u8] = b"BIG\0\x0a\x00\x00\x00";
    let glyph = [b"\0", program, b"\0"].concat();
    for number in [8_u16, 2, 1, 0x81, 0x9f] {
        font.extend(number.to_le_bytes());
    }
    for (number, size, offset) in [
        (0, header.len(), start),
        (number, glyph.len(), start + header.len() as u32),
    ] {
        font.extend(number.to_le_bytes());
        font.extend((size as u16).to_le_bytes());
        font.extend(offset.to_le_bytes());
    }
    font.extend(header);
    font.extend(glyph);
    font
}

#[test]
fn letters_are_drawn_with_the_strokes_of_a_shape_font_beside_the_drawing() {
    let folder = TempDir::new().unwrap();
    let source = drawing(
        "0 LAYER; 2 T; 70 0; 62 5; 6 CONTINUOUS",
        "",
        &format!("{FRAME}; 0 TEXT; 8 T; 370 50; 10 10; 20 20; 40 16; 1 LO山; 7 JP"),
        "",
    )
    .replace(
        "0\nTABLE\n2\nLAYER\n",
        &(pairs("0 TABLE; 2 STYLE; 0 STYLE; 2 JP; 3 simplex.shx; 4 bigfont.shx; 0 ENDTAB")
            + "0\nTABLE\n2\nLAYER\n"),
    );
    let (page, warnings) = convert(folder.path(), &source);
    assert!(!page.contains("cad:letters"));
    assert!(warnings.iter().any(|w| w.contains("simplex.shx")));

    // L is 8 up, back, 5 to the right and on by 2. O is an arc of four
    // eighths and one drawn with a bulge. Mountain is a single stroke.
    let up = [2, 0x84, 1, 0x8c, 0x50, 2, 0x20];
    let round = [
        2, 0x40, 1, 10, 4, 0x64, 2, 8, 0, 0xf8, 1, 12, 0, 8, 127, 2, 0x80,
    ];
    let font = shape_font(&[(76, &up), (79, &round)]);
    fs::write(folder.path().join("SIMPLEX.SHX"), font).unwrap();
    let kanji = big_font(0x8e52, &[0xa4, 2, 0xa0]);
    fs::write(folder.path().join("bigfont.shx"), kanji).unwrap();
    let (page, warnings) = convert(folder.path(), &source);
    assert!(warnings.is_empty(), "{warnings:?}");
    let letters: Vec<Vec<f64>> = page
        .split("data-semantic-role=\"cad:letters\"")
        .zip(page.split("data-semantic-role=\"cad:letters\"").skip(1))
        .map(|(before, after)| {
            let from = before.rfind("<path").unwrap();
            let to = after.find('>').unwrap();
            let element = format!("{}{}", &before[from..], &after[..to]);
            assert!(element.contains("#0000ff"), "{element}");
            let d = element.split(" d=\"").nth(1).unwrap();
            d.split('"')
                .next()
                .unwrap()
                .split(|c: char| c.is_ascii_alphabetic() || c == ' ' || c == ',')
                .filter_map(|number| number.parse().ok())
                .collect()
        })
        .collect();
    assert_eq!(letters.len(), 2, "{page}");
    // The top left of the L, 16 above the baseline at 20.
    let unit = 1200.0 / 110.0;
    let (x, y) = (letters[0][0], letters[0][1]);
    assert!((x - 15.0 * unit).abs() < 0.05, "{x}");
    assert!((y - (105.0 - 36.0) * unit).abs() < 0.05, "{y}");
    // The letters can still be found, though they are not seen.
    let text = page.split("<text").nth(1).unwrap();
    assert!(
        text.contains("LO") && text.contains("fill-opacity=\"0\""),
        "{text}"
    );
}

#[test]
fn a_damaged_shape_font_leaves_the_text_as_it_was() {
    let folder = TempDir::new().unwrap();
    let source = drawing(
        "",
        "",
        &format!("{FRAME}; 0 TEXT; 8 0; 10 10; 20 20; 40 16; 1 LOOP"),
        "",
    );
    let (plain, _) = convert(folder.path(), &source);
    let font = shape_font(&[(76, &[7, 76]), (79, &[6, 0x10]), (80, &[11, 1])]);
    for length in 0..font.len() {
        fs::write(folder.path().join("txt.shx"), &font[..length]).unwrap();
        let (page, _) = convert(folder.path(), &source);
        assert!(!page.contains("cad:letters"));
        assert_eq!(page, plain);
    }
    // None of its programs can be followed to the end.
    fs::write(folder.path().join("txt.shx"), &font).unwrap();
    assert!(!convert(folder.path(), &source).0.contains("cad:letters"));
}

fn weight(page: &str, layer_name: &str) -> f64 {
    let group = layer(page, layer_name);
    let start = group.find("stroke-width=\"").unwrap() + 14;
    group[start..].split('"').next().unwrap().parse().unwrap()
}

#[test]
fn a_border_of_the_size_of_a_sheet_tells_how_wide_lines_are() {
    let framed = |right: f64, top: f64| {
        let line = format!("0 LINE; 8 0; 10 0; 20 0; 11 {right}; 21 {top}; 370 50");
        let folder = TempDir::new().unwrap();
        let (page, _) = convert(folder.path(), &drawing("", "", &line, ""));
        let width: f64 = page
            .split("viewBox=\"0 0 ")
            .nth(1)
            .and_then(|rest| rest.split(' ').next())
            .unwrap()
            .parse()
            .unwrap();
        weight(&page, "0") / width
    };
    // Half a millimetre is a larger part of an A4 sheet than of an A1.
    let (a4, a1) = (framed(297.0, 210.0), framed(8410.0, 5940.0));
    assert!((a4 / a1 - 841.0 / 297.0).abs() < 0.01, "{a4} {a1}");
    // Neither the size of a sheet nor of one at a scale: taken as an A3.
    let other = framed(300.0, 200.0);
    assert!((a4 / other - 420.0 / 297.0).abs() < 0.02, "{a4} {other}");
}

#[test]
fn a_shape_is_drawn_from_its_file_and_named_without_it() {
    let folder = TempDir::new().unwrap();
    let shapes = "0 SHAPE; 8 S; 10 20; 20 20; 40 2; 2 VALVE; 50 90; \
                  0 SHAPE; 8 B; 10 50; 20 50; 40 3; 2 BOX; 0 LINE; 8 W; 6 PIPE; 10 0; 20 80; 11 100; 21 80";
    let source = drawing("", "", &format!("{FRAME}; {shapes}"), "").replace(
        "0\nTABLE\n2\nLAYER\n",
        &(pairs(
            "0 TABLE; 2 STYLE; 0 STYLE; 5 9A; 2; 70 1; 3 pipes.shx; 0 ENDTAB
             0 TABLE; 2 LTYPE; 0 LTYPE; 2 PIPE; 70 0; 73 2; 40 25; 49 20; 74 0; 49 -5; 74 4; \
             75 7; 340 9A; 46 1; 50 0; 44 -2.5; 45 0; 0 ENDTAB",
        ) + "0\nTABLE\n2\nLAYER\n"),
    );
    let (page, warnings) = convert(folder.path(), &source);
    assert!(
        warnings.iter().any(|w| w.contains("SHAPE (1)")),
        "{warnings:?}"
    );
    assert!(
        warnings.iter().any(|w| w.contains("line types")),
        "{warnings:?}"
    );
    // A box of AutoCAD's own needs no file.
    assert!(page.contains("layer-B\"") && !page.contains("layer-S\""));
    let plain = layer(&page, "W").matches("<path").count();

    // One line, five to the right: up on the page, once turned. A file of
    // symbols has no record of its own size.
    let mut file = b"AutoCAD-86 shapes V1.0\r\n\x1a\x07\0\x07\0\x01\0\x07\0\x08\0".to_vec();
    file.extend(b"VALVE\0\x50\0EOF");
    fs::write(folder.path().join("pipes.shx"), file).unwrap();
    let (page, warnings) = convert(folder.path(), &source);
    assert!(warnings.is_empty(), "{warnings:?}");
    let shape = layer(&page, "S");
    let d = shape
        .split(" d=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let unit = 1200.0 / 110.0;
    let ends: Vec<f64> = d
        .split(|c: char| c.is_ascii_alphabetic() || c == ' ' || c == ',')
        .filter_map(|number| number.parse().ok())
        .collect();
    assert!((ends[0] - 25.0 * unit).abs() < 0.05, "{d}");
    assert!((ends[1] - ends[2] - 10.0 * unit).abs() < 0.05, "{d}");
    assert!(d.contains('V'), "{d}");
    assert_eq!(layer(&page, "W").matches("<path").count(), plain + 1);
}
