//! EMF and WMF pictures drawn the way Windows and Office draw them. The
//! rules these tests check come from MS-EMF, MS-EMFPLUS and MS-WMF, and were
//! compared with PDFs that Word and PowerPoint exported.

use std::fs;
use std::io::Write;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;

/// The SVG of a metafile, which the page holds as a picture.
fn drawn(name: &str, bytes: &[u8]) -> String {
    try_drawn(name, bytes).unwrap()
}

fn try_drawn(name: &str, bytes: &[u8]) -> Result<String, String> {
    let directory = TempDir::new().unwrap();
    let input = directory.path().join(name);
    fs::write(&input, bytes).unwrap();
    let output = directory.path().join("out");
    convert_path(&input, &output, &ConvertOptions::default()).map_err(|error| error.to_string())?;
    let page = fs::read_to_string(output.join("page-0001.svg")).unwrap();
    let start = "data:image/svg+xml;base64,";
    let from = page.find(start).unwrap() + start.len();
    let to = from + page[from..].find('"').unwrap();
    Ok(String::from_utf8(BASE64_STANDARD.decode(&page[from..to]).unwrap()).unwrap())
}

fn words(values: &[i32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn record(kind: u32, data: &[u8]) -> Vec<u8> {
    let mut record = kind.to_le_bytes().to_vec();
    record.extend((data.len() as u32 + 8).to_le_bytes());
    record.extend(data);
    record
}

/// An EMF of 100 by 100 dots, each a millimetre wide.
fn emf(records: &[Vec<u8>]) -> Vec<u8> {
    let mut data = words(&[0, 0, 99, 99, 0, 0, 10_000, 10_000]);
    data.extend(b" EMF");
    data.extend(words(&[0x10000, 0, 0, 0, 0, 0, 0, 100, 100, 100, 100]));
    let mut file = record(1, &data);
    file.extend(records.concat());
    file.extend(record(14, &words(&[0, 16, 20])));
    file
}

const RED: i32 = 0x0000FF;
const SELECT: u32 = 37;

fn solid_brush(id: i32, color: i32) -> Vec<u8> {
    record(39, &words(&[id, 0, color, 0]))
}

fn rectangle(frame: [i32; 4]) -> Vec<u8> {
    record(43, &words(&frame))
}

fn plus_record(kind: u16, flags: u16, data: &[u8]) -> Vec<u8> {
    let mut record = kind.to_le_bytes().to_vec();
    record.extend(flags.to_le_bytes());
    record.extend((data.len() as u32 + 12).to_le_bytes());
    record.extend((data.len() as u32).to_le_bytes());
    record.extend(data);
    record
}

/// An EMF comment with EMF+ records.
fn plus(records: &[Vec<u8>]) -> Vec<u8> {
    let records = records.concat();
    let mut data = (records.len() as u32 + 4).to_le_bytes().to_vec();
    data.extend(b"EMF+");
    data.extend(records);
    record(70, &data)
}

fn floats(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

const VERSION: u32 = 0xDBC0_1002;

fn plus_header() -> Vec<u8> {
    let mut data = VERSION.to_le_bytes().to_vec();
    data.extend(words(&[0, 96, 96]));
    plus_record(0x4001, 1, &data)
}

/// Fills a rectangle with a colour that the record holds itself.
fn plus_rectangle(argb: u32, frame: [f32; 4]) -> Vec<u8> {
    let mut data = argb.to_le_bytes().to_vec();
    data.extend(1u32.to_le_bytes());
    data.extend(floats(&frame));
    plus_record(0x400A, 0x8000, &data)
}

#[test]
fn shapes_take_the_pen_and_the_brush_in_dots_of_the_device() {
    let svg = drawn(
        "shapes.emf",
        &emf(&[
            solid_brush(1, RED),
            record(SELECT, &words(&[1])),
            // No pen.
            record(SELECT, &words(&[0x8000_0008u32 as i32])),
            // Ten units to a dot.
            record(17, &words(&[8])),
            record(9, &words(&[1000, 1000])),
            record(11, &words(&[100, 100])),
            rectangle([100, 200, 500, 600]),
        ]),
    );
    assert!(svg.contains(r#"viewBox="0 0 100 100""#), "{svg}");
    // 100 mm in points.
    assert!(svg.contains(r#"width="283.46"#), "{svg}");
    assert!(svg.contains(r##"fill="#FF0000""##), "{svg}");
    assert!(!svg.contains("stroke=\"#"), "{svg}");
    assert!(svg.contains("M10 20"), "{svg}");
}

#[test]
fn a_picture_that_says_everything_twice_is_drawn_from_its_emf_plus_records() {
    let svg = drawn(
        "twice.emf",
        &emf(&[
            plus(&[
                plus_header(),
                plus_rectangle(0x8000_FF00, [10.0, 20.0, 30.0, 40.0]),
            ]),
            // The same in fewer colours, for programs that know no EMF+.
            solid_brush(1, RED),
            record(SELECT, &words(&[1])),
            rectangle([10, 20, 40, 60]),
        ]),
    );
    assert!(
        svg.contains(r##"fill="#00FF00" fill-opacity="0.502""##),
        "{svg}"
    );
    assert!(!svg.contains("#FF0000"), "{svg}");
}

#[test]
fn plain_records_count_after_get_dc_until_the_next_emf_plus_record() {
    let svg = drawn(
        "between.emf",
        &emf(&[
            solid_brush(1, RED),
            solid_brush(2, 0xFF0000),
            plus(&[plus_header(), plus_record(0x4004, 0, &[])]),
            record(SELECT, &words(&[1])),
            rectangle([10, 20, 40, 60]),
            plus(&[plus_rectangle(0xFF00_FF00, [0.0, 0.0, 5.0, 5.0])]),
            record(SELECT, &words(&[2])),
            rectangle([10, 20, 40, 60]),
        ]),
    );
    assert!(svg.contains("#FF0000"), "{svg}");
    assert!(svg.contains("#00FF00"), "{svg}");
    assert!(!svg.contains("#0000FF"), "{svg}");
}

#[test]
fn emf_plus_gradients_keep_their_stops_and_their_place() {
    // A linear gradient from red to blue, 20 wide, moved 10 to the right.
    let mut brush = VERSION.to_le_bytes().to_vec();
    brush.extend(words(&[4, 2, 4]));
    brush.extend(floats(&[0.0, 0.0, 20.0, 20.0]));
    for color in [0xFFFF_0000u32, 0xFF00_00FF, 0, 0] {
        brush.extend(color.to_le_bytes());
    }
    brush.extend(floats(&[1.0, 0.0, 0.0, 1.0, 10.0, 0.0]));
    let mut fill = words(&[0, 1]);
    fill.extend(floats(&[10.0, 0.0, 20.0, 20.0]));
    let svg = drawn(
        "gradient.emf",
        &emf(&[plus(&[
            plus_header(),
            plus_record(0x4008, 0x0100, &brush),
            plus_record(0x400A, 0, &fill),
        ])]),
    );
    assert!(
        svg.contains(r#"x1="0" x2="20" y1="0" y2="0" spreadMethod="pad" gradientUnits="userSpaceOnUse" gradientTransform="matrix(1 0 0 1 10 0)""#),
        "{svg}"
    );
    assert!(
        svg.contains(
            r##"<stop offset="0" stop-color="#FF0000"/><stop offset="1" stop-color="#0000FF"/>"##
        ),
        "{svg}"
    );
}

#[test]
fn emf_plus_lines_end_in_their_arrows() {
    // A pen two wide, with the triangle that GDI+ has ready at its end.
    let mut pen = VERSION.to_le_bytes().to_vec();
    pen.extend(words(&[0, 4, 0]));
    pen.extend(floats(&[2.0]));
    pen.extend(words(&[0x14]));
    pen.extend(VERSION.to_le_bytes());
    pen.extend(words(&[0]));
    pen.extend(0xFF00_0000u32.to_le_bytes());
    let mut line = words(&[2]);
    line.extend(floats(&[10.0, 50.0, 90.0, 50.0]));
    let svg = drawn(
        "arrow.emf",
        &emf(&[plus(&[
            plus_header(),
            plus_record(0x4008, 0x0200, &pen),
            plus_record(0x400D, 0, &line),
        ])]),
    );
    // The line stops inside of the head, whose tip is where the line ends.
    assert!(svg.contains("M10 50L88 50"), "{svg}");
    assert!(svg.contains("M90 50L"), "{svg}");
}

/// Blends a bitmap of two by two dots, of which the source is the last one.
fn blended(dots: &[u32; 4], moved: f32) -> Vec<u8> {
    let mut data = words(&[0, 0, 99, 99, 10, 10, 20, 20]);
    data.extend([0, 0, 255, 1]);
    data.extend(words(&[1, 1]));
    data.extend(floats(&[1.0, 0.0, 0.0, 1.0, moved, moved]));
    data.extend(words(&[0xFF_FFFF, 0, 108, 40, 148, 16, 1, 1]));
    data.extend(words(&[40, 2, 2]));
    data.extend([1, 0, 32, 0]);
    data.extend(words(&[0, 0, 0, 0, 0, 0]));
    data.extend(dots.iter().flat_map(|dot| dot.to_le_bytes()));
    record(114, &data)
}

#[test]
fn a_blended_bitmap_keeps_what_is_seen_through_it() {
    let pixel = |svg: &str| {
        let start = "data:image/png;base64,";
        let from = svg.find(start).unwrap() + start.len();
        let to = from + svg[from..].find('"').unwrap();
        let png = BASE64_STANDARD.decode(&svg[from..to]).unwrap();
        let picture = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(picture.dimensions(), (1, 1));
        picture.get_pixel(0, 0).0
    };
    // Lines go from the last one up, and hold colours times how much is seen.
    let dots = [0x8080_0000, 0x8000_8000, 0xFF00_00FF, 0x8000_0080];
    let svg = drawn("blend.emf", &emf(&[blended(&dots, 0.0)]));
    assert_eq!(pixel(&svg), [0, 255, 0, 128]);
    // The place in the source has a transform of its own.
    let svg = drawn("moved.emf", &emf(&[blended(&dots, -1.0)]));
    assert_eq!(pixel(&svg), [0, 0, 255, 255]);
}

/// A placeable WMF of 100 by 100 units, 100 to the inch.
fn wmf(records: &[(u16, Vec<i16>)]) -> Vec<u8> {
    let mut file = 0x9AC6_CDD7u32.to_le_bytes().to_vec();
    for value in [0i16, 0, 0, 100, 100, 100, 0, 0, 0] {
        file.extend(value.to_le_bytes());
    }
    for value in [1i16, 9, 0x300, 0, 0, 4, 0, 0, 0] {
        file.extend(value.to_le_bytes());
    }
    for (function, parameters) in records {
        file.extend((parameters.len() as u32 + 3).to_le_bytes());
        file.extend(function.to_le_bytes());
        file.extend(parameters.iter().flat_map(|value| value.to_le_bytes()));
    }
    file.extend([3, 0, 0, 0, 0, 0]);
    file
}

#[test]
fn wmf_shapes_and_japanese_text_are_drawn() {
    let mut font = vec![-20i16, 0, 0, 0, 400, 0, i16::from_le_bytes([0, 128]), 0, 0];
    // ＭＳ ゴシック, as Shift JIS has it.
    let face = [
        0x82u8, 0x6C, 0x82, 0x72, 0x20, 0x83, 0x53, 0x83, 0x56, 0x83, 0x62, 0x83, 0x4E, 0,
    ];
    font.extend(
        face.chunks(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]])),
    );
    let svg = drawn(
        "drawing.wmf",
        &wmf(&[
            // The window, and a brush that is picked.
            (0x020B, vec![0, 0]),
            (0x020C, vec![100, 100]),
            (0x02FC, vec![0, 0xFF, 0, 0]),
            (0x012D, vec![0]),
            (0x0324, vec![3, 10, 10, 50, 10, 30, 40]),
            (0x02FB, font),
            (0x012D, vec![1]),
            // 図面
            (
                0x0521,
                vec![
                    4,
                    i16::from_le_bytes([0x90, 0x7D]),
                    i16::from_le_bytes([0x96, 0xCA]),
                    60,
                    20,
                ],
            ),
        ]),
    );
    assert!(svg.contains(r##"fill="#FF0000""##), "{svg}");
    assert!(svg.contains("M10 10L50 10"), "{svg}");
    assert!(svg.contains("図面"), "{svg}");
    assert!(svg.contains("ゴシック"), "{svg}");
}

#[test]
fn packed_metafiles_are_unpacked() {
    let plain = emf(&[
        solid_brush(1, RED),
        record(SELECT, &words(&[1])),
        rectangle([10, 20, 40, 60]),
    ]);
    let mut packer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    packer.write_all(&plain).unwrap();
    let packed = packer.finish().unwrap();
    assert_eq!(drawn("packed.emf", &packed), drawn("plain.emf", &plain));
}

#[test]
fn damaged_metafiles_neither_stop_the_program_nor_break_the_picture() {
    let mut pen = VERSION.to_le_bytes().to_vec();
    pen.extend(words(&[0, 0x1FFF, 0]));
    pen.extend(floats(&[2.0]));
    pen.extend([7u8; 64]);
    let whole = emf(&[
        plus(&[
            plus_header(),
            plus_record(0x4008, 0x0200, &pen),
            plus_rectangle(0xFF00_FF00, [0.0, 0.0, 5.0, 5.0]),
            plus_record(0x4004, 0, &[]),
        ]),
        solid_brush(1, RED),
        record(SELECT, &words(&[1])),
        rectangle([10, 20, 40, 60]),
        blended(&[1, 2, 3, 4], 0.0),
    ]);
    let check = |bytes: &[u8]| {
        if let Ok(svg) = try_drawn("damaged.emf", bytes) {
            let mut reader = quick_xml::Reader::from_str(&svg);
            loop {
                match reader.read_event() {
                    Ok(quick_xml::events::Event::Eof) => break,
                    Ok(_) => {}
                    Err(error) => panic!("{error}: {svg}"),
                }
            }
            assert!(!svg.contains("NaN") && !svg.contains("inf"), "{svg}");
        }
    };
    for end in (44..whole.len()).step_by(7) {
        check(&whole[..end]);
    }
    // Every number in turn as the largest, the smallest and one below zero.
    for at in (108..whole.len() - 4).step_by(4) {
        for value in [i32::MAX, i32::MIN, -1] {
            let mut damaged = whole.clone();
            damaged[at..at + 4].copy_from_slice(&value.to_le_bytes());
            check(&damaged);
        }
    }
}

#[test]
fn a_pen_is_as_thin_as_it_says_and_one_without_a_width_a_pixel() {
    let width = |pen: Vec<u8>| {
        let svg = drawn(
            "pen.emf",
            &emf(&[
                pen,
                record(SELECT, &words(&[1])),
                // Ten units to a dot.
                record(17, &words(&[8])),
                record(9, &words(&[1000, 1000])),
                record(11, &words(&[100, 100])),
                rectangle([100, 200, 500, 600]),
            ]),
        );
        let (_, rest) = svg.split_once("stroke-width=\"").unwrap();
        rest.split('"').next().unwrap().parse::<f64>().unwrap()
    };
    // CreatePen: its id, its style, its width and its colour.
    let pen = |width: i32| record(38, &words(&[1, 0, width, 0, RED]));
    assert_eq!(width(pen(20)), 2.0);
    assert_eq!(width(pen(5)), 0.5);
    // A printer's dot is the least.
    assert_eq!(width(pen(1)), 0.2);
    assert_eq!(width(pen(0)), 1.0);
    // A cosmetic pen of ExtCreatePen is a pixel wide whatever it says.
    let cosmetic = record(95, &words(&[1, 0, 0, 0, 0, 0, 1, 0, RED, 0, 0]));
    assert_eq!(width(cosmetic), 1.0);
}
