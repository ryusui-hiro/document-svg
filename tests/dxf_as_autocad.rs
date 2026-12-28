//! What a DXF drawing looks like against its plot by AutoCAD. The rules and
//! figures checked here were read from PDFs that AutoCAD 2020, 2021 and 2026
//! plotted: the weight of lines, how dashes are fitted to a line, the size
//! and place of text, colors inside blocks, and what lies over what.

use std::collections::BTreeMap;
use std::fs;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;

type Codes<'a> = &'a [(i32, &'a str)];

fn record(codes: Codes<'_>) -> String {
    codes
        .iter()
        .map(|(code, value)| format!("{code}\n{value}\n"))
        .collect()
}

fn section(name: &str, contents: &[String]) -> String {
    format!("0\nSECTION\n2\n{name}\n{}0\nENDSEC\n", contents.concat())
}

/// A drawing with the layers PIPE (red, dashed, 0.5 mm) and ZONE (green) and
/// a line type that repeats a word. The scale of line types is 2.
fn drawing(blocks: &[String], entities: &[String], objects: &[String]) -> String {
    let layer = |name: &str, color: &str, linetype: &str, weight: &str| {
        record(&[
            (0, "LAYER"),
            (2, name),
            (70, "0"),
            (62, color),
            (6, linetype),
            (370, weight),
        ])
    };
    [
        section(
            "HEADER",
            &[record(&[
                (9, "$ACADVER"),
                (1, "AC1032"),
                (9, "$LTSCALE"),
                (40, "2.0"),
            ])],
        ),
        section(
            "TABLES",
            &[
                record(&[(0, "TABLE"), (2, "LTYPE"), (70, "2")]),
                record(&[(0, "LTYPE"), (2, "DASHED"), (72, "65"), (73, "2")]),
                record(&[(40, "9.0"), (49, "6.0"), (74, "0"), (49, "-3.0"), (74, "0")]),
                record(&[(0, "LTYPE"), (2, "GAS_LINE"), (72, "65"), (73, "3")]),
                record(&[
                    (40, "20.0"),
                    (49, "10.0"),
                    (74, "0"),
                    (49, "-4.0"),
                    (74, "2"),
                ]),
                record(&[(75, "0"), (340, "0"), (46, "2.0"), (50, "0.0")]),
                record(&[
                    (44, "-2.0"),
                    (45, "-1.0"),
                    (9, "GAS"),
                    (49, "-6.0"),
                    (74, "0"),
                ]),
                record(&[(0, "ENDTAB"), (0, "TABLE"), (2, "LAYER"), (70, "3")]),
                layer("0", "7", "CONTINUOUS", "-3"),
                layer("PIPE", "1", "DASHED", "50"),
                layer("ZONE", "3", "CONTINUOUS", "-3"),
                layer("NOTES", "2", "CONTINUOUS", "-3") + &record(&[(290, "0")]),
                record(&[(0, "ENDTAB")]),
            ],
        ),
        section("BLOCKS", blocks),
        section("ENTITIES", entities),
        section("OBJECTS", objects),
        "0\nEOF\n".into(),
    ]
    .concat()
}

fn line(layer: &str, [x1, y1, x2, y2]: [f64; 4]) -> String {
    format!("0\nLINE\n8\n{layer}\n10\n{x1}\n20\n{y1}\n11\n{x2}\n21\n{y2}\n")
}

/// A solid hatch, with an island in it when there are two boxes.
fn hatch(layer: &str, boxes: &[[f64; 4]]) -> String {
    let mut hatch = record(&[(0, "HATCH"), (8, layer), (100, "AcDbHatch"), (2, "SOLID")]);
    hatch += &format!("70\n1\n71\n0\n91\n{}\n", boxes.len());
    for [x1, y1, x2, y2] in boxes {
        hatch += "92\n2\n72\n0\n73\n1\n93\n4\n";
        for (x, y) in [(x1, y1), (x2, y1), (x2, y2), (x1, y2)] {
            hatch += &format!("10\n{x}\n20\n{y}\n");
        }
        hatch += "97\n0\n";
    }
    hatch + "75\n0\n76\n1\n98\n0\n"
}

struct Drawn {
    pages: Vec<String>,
    warnings: Vec<String>,
}

fn convert(source: &str) -> Drawn {
    let workspace = TempDir::new().unwrap();
    let input = workspace.path().join("drawing.dxf");
    let output = workspace.path().join("out");
    fs::write(&input, source).unwrap();
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let mut files: Vec<_> = fs::read_dir(&output)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "svg"))
        .collect();
    files.sort();
    Drawn {
        pages: files
            .iter()
            .map(|path| fs::read_to_string(path).unwrap())
            .collect(),
        warnings: report.warnings,
    }
}

impl Drawn {
    fn warns(&self, words: &[&str]) -> bool {
        self.warnings
            .iter()
            .any(|warning| words.iter().all(|word| warning.contains(word)))
    }
}

/// The attributes of each element of one name, in the order they are drawn.
fn elements(svg: &str, name: &str) -> Vec<BTreeMap<String, String>> {
    svg.split(&format!("<{name} "))
        .skip(1)
        .map(|rest| {
            let tag = rest.split('>').next().unwrap();
            let mut parts = tag.split('"');
            let mut attributes = BTreeMap::new();
            while let (Some(key), Some(value)) = (parts.next(), parts.next()) {
                attributes.insert(
                    key.trim().trim_end_matches('=').to_owned(),
                    value.to_owned(),
                );
            }
            attributes
        })
        .collect()
}

fn number(value: &str) -> f64 {
    value.parse().unwrap()
}

fn numbers(value: &str) -> Vec<f64> {
    value.split_whitespace().map(number).collect()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.02
}

#[test]
fn line_weights_are_those_of_the_paper_whatever_the_size_of_the_drawing() {
    let widths = |size: f64| -> Vec<f64> {
        let drawn = convert(&drawing(
            &[],
            &[
                line("0", [0.0, 0.0, size, 0.0]),
                line("PIPE", [0.0, size, size, size]),
            ],
            &[],
        ));
        elements(&drawn.pages[0], "path")
            .iter()
            .map(|path| number(&path["stroke-width"]))
            .collect()
    };
    let small = widths(10.0);
    // The usual 0.25 mm, and the 0.5 mm of the layer.
    assert!(close(small[1], 2.0 * small[0]), "{small:?}");
    assert_eq!(small, widths(100_000.0));
}

#[test]
fn a_dashed_line_begins_and_ends_with_a_dash() {
    // 100 long, with a pattern of 9 at the scale 2: five patterns fit, and
    // the two ends share what is left, (100 - 5 * 18 + 12) / 2 = 11 each.
    let drawn = convert(&drawing(
        &[],
        &[
            line("PIPE", [0.0, 0.0, 100.0, 0.0]),
            // Shorter than the pattern: AutoCAD draws it through.
            line("PIPE", [0.0, 10.0, 15.0, 10.0]),
        ],
        &[],
    ));
    let paths = elements(&drawn.pages[0], "path");
    let unit = 1200.0 / 110.0;
    let dashes = numbers(&paths[0]["stroke-dasharray"]);
    assert!(close(dashes[0], 11.0 * unit), "{dashes:?}");
    assert!(close(dashes[1], 6.0 * unit) && close(dashes[2], 12.0 * unit));
    assert!(close(dashes[10], 11.0 * unit), "{dashes:?}");
    assert!(!paths[1].contains_key("stroke-dasharray"));
}

#[test]
fn a_line_type_repeats_its_word_in_the_gaps() {
    let gas = "0\nLINE\n8\n0\n6\nGAS_LINE\n10\n0\n20\n0\n11\n100\n21\n0\n";
    let drawn = convert(&drawing(&[], &[gas.into()], &[]));
    assert_eq!(drawn.pages[0].matches(">GAS<").count(), 2);
    // Each stands in the gap after a dash of 20: at 24 less an offset of 4
    // from where the pattern of 40 has its place for it.
    let unit = 1200.0 / 110.0;
    let places: Vec<f64> = elements(&drawn.pages[0], "text")
        .iter()
        .map(|text| number(&text["x"]))
        .collect();
    assert!(close(places[1] - places[0], 40.0 * unit), "{places:?}");
}

#[test]
fn what_lies_in_a_block_takes_the_layer_and_the_color_of_the_reference() {
    let block = record(&[
        (0, "BLOCK"),
        (8, "0"),
        (2, "TAG"),
        (70, "2"),
        (10, "0"),
        (20, "0"),
    ]) + "0\nCIRCLE\n8\n0\n62\n0\n10\n0\n20\n0\n40\n5\n"
        + "0\nCIRCLE\n8\n0\n10\n0\n20\n0\n40\n4\n"
        + "0\nCIRCLE\n8\nZONE\n10\n0\n20\n0\n40\n3\n"
        + "0\nENDBLK\n8\n0\n";
    let insert = "0\nINSERT\n8\nPIPE\n62\n5\n66\n1\n2\nTAG\n10\n50\n20\n40\n".to_owned()
        + "0\nATTRIB\n8\n0\n10\n50\n20\n40\n40\n3\n1\nP-101\n2\nNO\n70\n0\n"
        + "0\nATTRIB\n8\n0\n10\n50\n20\n40\n40\n3\n1\nhidden\n2\nX\n70\n1\n"
        + "0\nSEQEND\n";
    let drawn = convert(&drawing(&[block], &[insert], &[]));
    let svg = &drawn.pages[0];
    let colors: Vec<_> = elements(svg, "path")
        .iter()
        .map(|path| path["stroke"].clone())
        .collect();
    // BYBLOCK: the blue of the reference. BYLAYER on layer 0: the red of the
    // layer the reference is on. BYLAYER on another layer: its own green.
    assert_eq!(colors, ["#0000ff", "#ff0000", "#00ff00"]);
    assert!(svg.contains(">P-101<") && !svg.contains("hidden"));
}

#[test]
fn a_filled_area_leaves_its_island_open_and_lies_under_later_lines() {
    let drawn = convert(&drawing(
        &[],
        &[
            hatch("ZONE", &[[0.0, 0.0, 100.0, 60.0], [20.0, 20.0, 40.0, 40.0]]),
            line("0", [0.0, 30.0, 100.0, 30.0]),
        ],
        &[],
    ));
    let paths = elements(&drawn.pages[0], "path");
    assert_eq!(paths[0]["fill"], "#00ff00");
    assert_eq!(paths[0]["d"].matches(['M', 'm']).count(), 2);
    assert_eq!(paths[0]["fill-rule"], "evenodd");
    // Layer 0 comes first by name, but its line was drawn last.
    let place = |id: &str| drawn.pages[0].find(&format!("id=\"layer-{id}\"")).unwrap();
    assert!(place("ZONE") < place("0"));
}

#[test]
fn a_capital_is_as_high_as_the_text_and_lines_stand_five_thirds_apart() {
    let style = record(&[
        (0, "MTEXT"),
        (8, "0"),
        (10, "0"),
        (20, "0"),
        (40, "3"),
        (41, "60"),
        (71, "1"),
        (1, r"{\fArial|b0|i0;FIRST LINE\PSECOND}"),
    ]);
    let drawn = convert(&drawing(
        &[],
        &[style, line("0", [0.0, 0.0, 100.0, 0.0])],
        &[],
    ));
    let texts = elements(&drawn.pages[0], "text");
    let unit = 1200.0 / 110.0;
    let top = number(
        &elements(&drawn.pages[0], "path")[0]["d"][1..]
            .split([' ', 'h'])
            .nth(1)
            .unwrap(),
    );
    let baselines: Vec<f64> = texts.iter().map(|text| number(&text["y"])).collect();
    // The insertion point is the top of the capitals.
    assert!(close(baselines[0] - top, 3.0 * unit), "{baselines:?} {top}");
    assert!(close(baselines[1] - baselines[0], 5.0 * unit));
}

/// The LEADER part of the context of a multileader, and what follows it.
const MULTILEADER: &str = r"0
MULTILEADER
8
0
100
AcDbMLeader
300
CONTEXT_DATA{
40
1.0
10
30.0
20
20.0
41
3.0
140
2.0
145
1.0
290
1
304
WELD 6 mm
340
0
12
32.0
22
21.5
13
1.0
23
0.0
42
0.0
43
0.0
45
1.0
170
1
90
-1056964608
171
1
296
0
302
LEADER{
290
1
10
28.0
20
20.0
11
1.0
21
0.0
40
4.0
304
LEADER_LINE{
10
0.0
20
0.0
91
0
305
}
303
}
301
}
170
1
91
-1056964608
171
-2
290
1
291
1
41
4.0
42
2.0
172
2
292
1
";

#[test]
fn a_multileader_has_its_line_arrow_text_and_frame() {
    let drawn = convert(&drawing(&[], &[MULTILEADER.into()], &[]));
    let svg = &drawn.pages[0];
    assert!(svg.contains(">WELD 6 mm<"), "{svg}");
    let paths = elements(svg, "path");
    let is_filled = |path: &&BTreeMap<_, _>| path["fill"] != "none";
    // The arrow; the line and the frame.
    assert_eq!(paths.iter().filter(is_filled).count(), 1, "{svg}");
    assert_eq!(paths.len(), 3, "{svg}");
    assert!(drawn.warnings.is_empty(), "{:?}", drawn.warnings);
}

#[test]
fn a_text_with_a_background_hides_what_lies_below_it() {
    let label = record(&[
        (0, "MTEXT"),
        (8, "0"),
        (10, "50"),
        (20, "5"),
        (40, "3"),
        (71, "5"),
    ]) + &record(&[(1, "A-A"), (90, "17"), (63, "2"), (45, "1.5")]);
    let drawn = convert(&drawing(
        &[],
        &[line("0", [0.0, 5.0, 100.0, 5.0]), label],
        &[],
    ));
    let paths = elements(&drawn.pages[0], "path");
    let fills: Vec<_> = paths.iter().map(|path| path["fill"].as_str()).collect();
    assert_eq!(fills, ["none", "#ffff00", "none"]);
}

#[test]
fn a_table_is_drawn_from_the_block_that_holds_its_picture() {
    let block = record(&[
        (0, "BLOCK"),
        (8, "0"),
        (2, "*T1"),
        (70, "1"),
        (10, "0"),
        (20, "0"),
    ]) + &line("0", [0.0, 0.0, 40.0, 0.0])
        + &line("0", [0.0, -8.0, 40.0, -8.0])
        + "0\nMTEXT\n8\n0\n10\n20\n20\n-4\n40\n2.5\n71\n5\n1\nQTY 12\n0\nENDBLK\n8\n0\n";
    let table = record(&[(0, "ACAD_TABLE"), (8, "0"), (100, "AcDbBlockReference")])
        + &record(&[
            (2, "*T1"),
            (10, "5"),
            (20, "50"),
            (100, "AcDbTable"),
            (91, "1"),
        ]);
    let drawn = convert(&drawing(&[block], &[table], &[]));
    assert!(drawn.pages[0].contains(">QTY 12<"));
    assert_eq!(elements(&drawn.pages[0], "path").len(), 2);
}

#[test]
fn every_sheet_with_a_viewport_is_a_page_of_its_own() {
    let on_sheet = "0\nVIEWPORT\n8\n0\n67\n1\n10\n148\n20\n105\n40\n200\n41\n150\n68\n2\n69\n2\n12\n50\n22\n30\n45\n75\n".to_owned()
        + "0\nTEXT\n8\n0\n67\n1\n10\n10\n20\n5\n40\n5\n1\nSHEET 1\n";
    let layout = record(&[(0, "LAYOUT"), (5, "A1"), (100, "AcDbPlotSettings")])
        + &record(&[(2, "none_device"), (44, "297"), (45, "210"), (70, "32")])
        + &record(&[(7, "monochrome.ctb"), (100, "AcDbLayout"), (1, "Plan")])
        + &record(&[(71, "1"), (10, "0"), (20, "0"), (11, "297"), (21, "210")]);
    let drawn = convert(&drawing(
        &[],
        &[line("PIPE", [0.0, 30.0, 100.0, 30.0]), on_sheet],
        &[layout],
    ));
    assert_eq!(drawn.pages.len(), 2, "{:?}", drawn.warnings);
    assert!(!drawn.pages[0].contains("SHEET 1"));
    let sheet = &drawn.pages[1];
    assert!(sheet.contains(">SHEET 1<") && sheet.contains("cad:layer:PIPE"));
    assert!(
        drawn.warns(&["plot styles", "monochrome.ctb"]),
        "{:?}",
        drawn.warnings
    );
}

#[test]
fn what_is_left_out_or_replaced_is_named() {
    let style = record(&[(0, "TEXT"), (8, "0"), (10, "0"), (20, "0"), (40, "3")])
        + &record(&[(1, "NOTE"), (7, "ROMANS")]);
    let table = record(&[
        (0, "TABLE"),
        (2, "STYLE"),
        (70, "1"),
        (0, "STYLE"),
        (2, "ROMANS"),
    ]) + &record(&[(3, "romans.shx"), (4, "bigfont.shx"), (0, "ENDTAB")]);
    let external = record(&[
        (0, "BLOCK"),
        (8, "0"),
        (2, "SITE"),
        (70, "4"),
        (10, "0"),
        (20, "0"),
    ]) + &record(&[(1, r"C:\plans\site.dwg"), (0, "ENDBLK"), (8, "0")]);
    let source = drawing(
        &[external],
        &[
            style,
            line("0", [0.0, 0.0, 100.0, 50.0]),
            line("NOTES", [0.0, 0.0, 900.0, 50.0]),
            record(&[(0, "3DSOLID"), (8, "0")]),
            record(&[(0, "3DSOLID"), (8, "0")]),
            record(&[(0, "INSERT"), (8, "0"), (2, "SITE"), (10, "0"), (20, "0")]),
        ],
        &[],
    )
    .replace(
        "0\nTABLE\n2\nLTYPE\n",
        &format!("{table}0\nTABLE\n2\nLTYPE\n"),
    );
    let drawn = convert(&source);
    for words in [
        ["not drawn", "3DSOLID (2)"],
        ["shape fonts", "romans.shx"],
        ["not to be plotted", "NOTES"],
        ["external references", "site.dwg"],
    ] {
        assert!(drawn.warns(&words), "{words:?} in {:?}", drawn.warnings);
    }
    assert!(!drawn.pages[0].contains("layer-NOTES"));
}
