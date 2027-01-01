//! Objects a DXF drawing keeps in a form of their own: solids, meshes, and
//! what other programs draw, which leaves its picture for everyone else.

use std::fs;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;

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

fn convert(entities: &str, rest: &str) -> (String, Vec<String>) {
    let source = pairs(
        "0 SECTION; 2 TABLES; 0 TABLE; 2 LAYER; 0 LAYER; 2 0; 70 0; 62 7; 6 CONTINUOUS
         0 LAYER; 2 PIPES; 70 0; 62 5; 6 CONTINUOUS; 0 ENDTAB; 0 ENDSEC; 0 SECTION; 2 ENTITIES
         0 LINE; 8 0; 10 0; 20 0; 11 100; 21 100",
    ) + entities
        + &pairs("0 ENDSEC")
        + rest
        + &pairs("0 EOF");
    let folder = TempDir::new().unwrap();
    let input = folder.path().join("drawing.dxf");
    fs::write(&input, source).unwrap();
    let output = folder.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let page = fs::read_to_string(output.join("page-0001.svg")).unwrap();
    (page, report.warnings)
}

/// The corners of every path of a layer, in drawing units.
fn paths(page: &str, layer: &str) -> Vec<Vec<f64>> {
    let unit = 1200.0 / 110.0;
    let Some(group) = page.split(&format!("id=\"layer-{layer}\"")).nth(1) else {
        return Vec::new();
    };
    group
        .split("</g>")
        .next()
        .unwrap()
        .split(" d=\"")
        .skip(1)
        .map(|d| corners(d.split('"').next().unwrap()))
        .map(|corners| {
            corners
                .into_iter()
                .flat_map(|(x, y)| [x / unit - 5.0, 105.0 - y / unit])
                .map(|value| (value * 100.0).round() / 100.0)
                .collect()
        })
        .collect()
}

/// Where the commands of a path lead, each in turn.
fn corners(d: &str) -> Vec<(f64, f64)> {
    let (mut x, mut y) = (0.0, 0.0);
    let mut corners = Vec::new();
    let starts: Vec<usize> = d
        .match_indices(|c: char| c.is_ascii_alphabetic())
        .map(|(at, _)| at)
        .chain([d.len()])
        .collect();
    for range in starts.windows(2) {
        let command = &d[range[0]..range[0] + 1];
        let numbers: Vec<f64> = d[range[0] + 1..range[1]]
            .replace('-', " -")
            .split([' ', ','])
            .filter_map(|number| number.parse().ok())
            .collect();
        let count = match command.to_ascii_uppercase().as_str() {
            "H" | "V" => 1,
            "M" | "L" => 2,
            "A" => 7,
            _ => continue,
        };
        for values in numbers.chunks(count) {
            let last = values[count - 1];
            let before = if count > 1 { values[count - 2] } else { last };
            match command {
                "H" => x = last,
                "h" => x += last,
                "V" => y = last,
                "v" => y += last,
                "M" | "L" | "A" => (x, y) = (before, last),
                _ => (x, y) = (x + before, y + last),
            }
            corners.push((x, y));
        }
    }
    corners
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .chunks(127)
        .map(|chunk| {
            let digits: String = chunk.iter().map(|byte| format!("{byte:02X}")).collect();
            format!("310\n{digits}\n")
        })
        .collect()
}

fn doubles(values: &[f64]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn part(kind: u32, data: &[u8]) -> Vec<u8> {
    let mut part = (data.len() as u32 + 8).to_le_bytes().to_vec();
    part.extend(kind.to_le_bytes());
    part.extend(data);
    part
}

fn long(value: u32) -> Vec<u8> {
    value.to_le_bytes().to_vec()
}

#[test]
fn an_object_of_another_program_is_drawn_by_the_picture_it_leaves() {
    let mut text = doubles(&[60.0, 10.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 5.0, 1.0, 0.0]);
    text.extend("管\0".encode_utf16().flat_map(u16::to_le_bytes));
    let square = [
        long(4),
        doubles(&[
            10.0, 10.0, 0.0, 20.0, 10.0, 0.0, 20.0, 20.0, 9.0, 10.0, 20.0, 9.0,
        ]),
    ]
    .concat();
    let parts = [
        // Moved by 30 to the right.
        part(
            29,
            &doubles(&[
                1.0, 0.0, 0.0, 30.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ]),
        ),
        part(6, &square),
        part(31, &[]),
        part(14, &long(1)),
        part(20, &long(1)),
        part(7, &square),
        part(16, &long(0)),
        part(36, &text),
        // One that is not known, and one cut short.
        part(99, &[1, 2, 3]),
        part(6, &long(1000)),
    ]
    .concat();
    let picture = [long(parts.len() as u32 + 8), long(10), parts].concat();
    let object = pairs("0 AECC_PIPE; 5 A0; 100 AcDbEntity; 8 PIPES")
        + &format!("160\n{}\n", picture.len())
        + &hex(&picture)
        + &pairs("100 AecDbPipe; 10 999999");
    let (page, warnings) = convert(&object, "");
    assert!(warnings.is_empty(), "{warnings:?}");
    let pipes = paths(&page, "PIPES");
    assert_eq!(pipes[0], [40.0, 10.0, 50.0, 10.0, 50.0, 20.0, 40.0, 20.0]);
    assert_eq!(pipes[1], [10.0, 10.0, 20.0, 10.0, 20.0, 20.0, 10.0, 20.0]);
    let group = page.split("id=\"layer-PIPES\"").nth(1).unwrap();
    let group = group.split("</g>").next().unwrap();
    // The line takes the color of the layer, the area is red.
    assert!(group.contains("stroke=\"#0000ff\"") && group.contains("fill=\"#ff0000\""));
    assert!(page.contains(">管<"));

    let (_, warnings) = convert(&pairs("0 AECC_PIPE; 5 A0; 8 PIPES; 10 5; 20 5"), "");
    assert!(warnings.iter().any(|w| w.contains("AECC_PIPE (1)")));
}

#[test]
fn a_mesh_is_drawn_by_its_edges() {
    let mesh = "0 MESH; 5 B0; 100 AcDbEntity; 8 PIPES; 100 AcDbSubDMesh; 71 2; 72 1; 91 0; 92 4
                10 0; 20 0; 30 0; 10 30; 20 0; 30 0; 10 30; 20 30; 30 5; 10 0; 20 30; 30 5
                93 8; 90 3; 90 0; 90 1; 90 2; 90 3; 90 0; 90 2; 90 3; 94 1; 90 0; 90 1; 95 1; 140 0";
    let (page, warnings) = convert(&pairs(mesh), "");
    assert!(warnings.is_empty(), "{warnings:?}");
    // Two triangles share an edge.
    assert_eq!(paths(&page, "PIPES").len(), 5);
}

/// Letters are kept out of plain sight, each as another one.
fn hidden(text: &str) -> String {
    text.lines()
        .map(|line| {
            let line: String = line
                .chars()
                .map(|c| match c as u32 {
                    code @ 33..=126 => char::from_u32(159 - code).unwrap(),
                    _ => c,
                })
                .collect();
            format!("1\n{}\n", line.replace('^', "^ "))
        })
        .collect()
}

#[test]
fn a_solid_is_drawn_by_its_edges_seen_from_above() {
    let solid = "\
        21500 7 1 24\n\
        16 Autodesk AutoCAD 7 ASM 230 24 Tue Dec 01 00:00:00 2026\n\
        25.4 1e-06 1e-10\n\
        asmheader $-1 -1 @3 230 #\n\
        body $-1 -1 $-1 $-1 $-1 $2 #\n\
        transform $-1 -1 1 0 0 0 1 0 0 0 1 50 50 5 1 no_rotate no_reflect no_shear #\n\
        edge $-1 -1 $-1 $5 -5 $6 5 $-1 $4 forward @7 unknown #\n\
        straight-curve $-1 -1 $-1 0 0 0 1 0 0 I I #\n\
        vertex $-1 -1 $-1 $3 0 $7 #\n\
        vertex $-1 -1 $-1 $3 1 $8 #\n\
        point $-1 -1 $-1 -10 0 0 #\n\
        point $-1 -1 $-1 10 0 0 #\n\
        edge $-1 -1 $-1 $5 -5 $6 5 $-1 $4 forward @7 unknown #\n\
        edge $-1 -1 $-1 $6 0 $5 3.14 $-1 $11 reversed @7 unknown #\n\
        ellipse-curve $-1 -1 $-1 0 0 0 0 0 1 10 0 0 1 I I #\n";
    let head = "0 3DSOLID; 5 C0; 100 AcDbEntity; 8 PIPES; 62 1; 100 AcDbModelerGeometry; 70 1";
    let (page, warnings) = convert(&(pairs(head) + &hidden(solid)), "");
    assert!(warnings.is_empty(), "{warnings:?}");
    let drawn = paths(&page, "PIPES");
    // The line that lies there twice is drawn once.
    assert_eq!(drawn.len(), 2, "{drawn:?}");
    assert_eq!(drawn[0], [40.0, 50.0, 60.0, 50.0]);
    // Against the direction of the circle from the right end to the left is
    // along it from the left to the right: the lower half.
    assert_eq!(drawn[1], [40.0, 50.0, 60.0, 50.0]);
    assert!(page.contains("stroke=\"#ff0000\""));
}

#[test]
fn a_solid_of_the_newer_files_has_its_geometry_at_the_end() {
    let reference = |number: i32| [&[12][..], &number.to_le_bytes()].concat();
    let name = |tag: u8, text: &str| [&[tag, text.len() as u8][..], text.as_bytes()].concat();
    let start = || {
        [
            reference(-1),
            [&[4][..], &(-1_i32).to_le_bytes()].concat(),
            reference(-1),
        ]
        .concat()
    };
    let place = |x: f64, y: f64| [vec![0x13], doubles(&[x, y, 3.0])].concat();
    let mut data = b"ASM BinaryFile4".to_vec();
    data.extend([0; 16]);
    for piece in [
        [
            name(7, "Autodesk"),
            name(13, "asmheader"),
            start(),
            vec![17],
        ]
        .concat(),
        [
            name(13, "edge"),
            start(),
            reference(2),
            [vec![6], doubles(&[0.0])].concat(),
            reference(3),
            [vec![6], doubles(&[1.0])].concat(),
            reference(-1),
            reference(6),
            vec![11, 17],
        ]
        .concat(),
        [
            name(13, "vertex"),
            start(),
            reference(1),
            reference(4),
            vec![17],
        ]
        .concat(),
        [
            name(13, "vertex"),
            start(),
            reference(1),
            reference(5),
            vec![17],
        ]
        .concat(),
        [name(13, "point"), start(), place(10.0, 20.0), vec![17]].concat(),
        [name(13, "point"), start(), place(70.0, 80.0), vec![17]].concat(),
        [name(14, "straight"), name(13, "curve"), start(), vec![17]].concat(),
    ] {
        data.extend(piece);
    }
    let entity = pairs("0 REGION; 5 d0; 100 AcDbEntity; 8 PIPES; 100 AcDbModelerGeometry; 290 1");
    let store = pairs("0 SECTION; 2 ACDSDATA; 70 2; 0 ACDSRECORD; 90 1; 2 AcDbDs::ID; 280 10")
        + &pairs("320 D0; 2 ASM_Data; 280 15")
        + &format!("94\n{}\n", data.len())
        + &hex(&data)
        + &pairs("0 ENDSEC");
    let (page, warnings) = convert(&entity, &store);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(paths(&page, "PIPES"), [[10.0, 20.0, 70.0, 80.0]]);

    let (_, warnings) = convert(&entity, "");
    assert!(warnings.iter().any(|w| w.contains("REGION (1)")));
}
