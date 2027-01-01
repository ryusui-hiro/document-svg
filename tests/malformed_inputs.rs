//! Hostile inputs that used to panic, hang or allocate without bound.
//!
//! Every fixture is generated here and kept small. Each case must end in a
//! page (possibly with a warning) or a clean `Error` that names the problem;
//! `scripts/malformed-inputs.py` generates the wider corpus these came from.

use std::io::{Cursor, Write};
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use document_svg::{ConversionReport, ConvertOptions, Error, convert_path};

/// Long enough for a debug build on a slow CI runner; the hangs this guards
/// against ran for minutes in a release build.
const DEADLINE: Duration = Duration::from_secs(120);

fn convert(name: &str, bytes: &[u8]) -> Result<ConversionReport, Error> {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join(name);
    std::fs::write(&input, bytes).unwrap();
    let output = directory.path().join("out");
    let (sender, receiver) = mpsc::channel();
    let worker = thread::spawn(move || {
        let result = convert_path(&input, &output, &ConvertOptions::default());
        let _ = sender.send(result);
    });
    match receiver.recv_timeout(DEADLINE) {
        Ok(result) => {
            worker.join().unwrap();
            result
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            panic!("{name}: conversion did not finish within {DEADLINE:?}")
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            // The worker dropped the sender without sending: it panicked.
            let panic = worker.join().unwrap_err();
            let message = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
                .unwrap_or_default();
            panic!("{name}: conversion panicked: {message}")
        }
    }
}

fn expect_error(name: &str, bytes: &[u8], needle: &str) {
    match convert(name, bytes) {
        Ok(report) => panic!(
            "{name}: expected an error, got {} page(s)",
            report.page_count
        ),
        Err(error) => {
            let message = error.to_string();
            assert!(
                message.contains(needle),
                "{name}: error {message:?} does not mention {needle:?}"
            );
        }
    }
}

fn expect_page(name: &str, bytes: &[u8]) -> ConversionReport {
    match convert(name, bytes) {
        Ok(report) => {
            assert!(report.page_count > 0, "{name}: no page written");
            report
        }
        Err(error) => panic!("{name}: expected a page, got {error}"),
    }
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

fn all_warnings(report: &ConversionReport) -> Vec<String> {
    report
        .warnings
        .iter()
        .cloned()
        .chain(report.pages.iter().flat_map(|page| page.warnings.clone()))
        .collect()
}

// --- diagrams --------------------------------------------------------------

#[test]
fn dot_with_a_lone_minus_or_slash_terminates() {
    // The tokenizer never advanced past a `-` not followed by `>`/`-`, nor a
    // `/` not followed by `/`, so these looped forever.
    expect_page("negative.dot", b"digraph G { a [width=-1]; a -> b; }");
    expect_page("slash.dot", b"digraph G { a/b -> c; }");
    let _ = convert("xml.gv", b"<?xml version='1.0'?><root/>");
}

// --- CAD ---------------------------------------------------------------------

fn dxf(pairs: &[(i32, &str)]) -> Vec<u8> {
    pairs
        .iter()
        .flat_map(|(code, value)| format!("{code}\n{value}\n").into_bytes())
        .collect()
}

#[test]
fn dxf_arc_with_huge_angles_terminates() {
    // Adding 360 to 1e308 no longer changes it, so normalising the sweep by
    // repeated addition or subtraction never ended.
    let bytes = dxf(&[
        (0, "SECTION"),
        (2, "ENTITIES"),
        (0, "ARC"),
        (8, "0"),
        (10, "0"),
        (20, "0"),
        (40, "1"),
        (50, "0"),
        (51, "1e308"),
        (0, "ARC"),
        (8, "0"),
        (10, "0"),
        (20, "0"),
        (40, "1"),
        (50, "1e308"),
        (51, "0"),
        (0, "ENDSEC"),
        (0, "EOF"),
    ]);
    expect_page("arc.dxf", &bytes);
}

#[test]
fn dxf_nested_block_fan_out_is_bounded() {
    // Seven levels of blocks that each insert the next ten times expand to
    // ten million lines from a file of a few kilobytes.
    let mut pairs: Vec<(i32, String)> = vec![(0, "SECTION".into()), (2, "BLOCKS".into())];
    for level in 0..8 {
        let name = format!("L{level}");
        pairs.extend([
            (0, "BLOCK".into()),
            (8, "0".into()),
            (2, name.clone()),
            (70, "0".into()),
            (10, "0".into()),
            (20, "0".into()),
            (3, name),
            (0, "LINE".into()),
            (8, "0".into()),
            (10, "0".into()),
            (20, "0".into()),
            (11, "1".into()),
            (21, "1".into()),
        ]);
        if level < 7 {
            for _ in 0..10 {
                pairs.extend([
                    (0, "INSERT".into()),
                    (8, "0".into()),
                    (2, format!("L{}", level + 1)),
                    (10, "1".into()),
                    (20, "1".into()),
                ]);
            }
        }
        pairs.push((0, "ENDBLK".into()));
    }
    pairs.extend([
        (0, "ENDSEC".into()),
        (0, "SECTION".into()),
        (2, "ENTITIES".into()),
        (0, "INSERT".into()),
        (8, "0".into()),
        (2, "L0".into()),
        (10, "0".into()),
        (20, "0".into()),
        (0, "ENDSEC".into()),
        (0, "EOF".into()),
    ]);
    let pairs = pairs
        .iter()
        .map(|(code, value)| (*code, value.as_str()))
        .collect::<Vec<_>>();
    let report = expect_page("fanout.dxf", &dxf(&pairs));
    assert!(
        all_warnings(&report)
            .iter()
            .any(|warning| warning.contains("block references expand")),
        "fan-out was not reported: {:?}",
        all_warnings(&report)
    );
}

#[test]
fn iges_line_with_a_multibyte_character_at_column_73_is_skipped() {
    // Column 73 is a byte offset; slicing there inside `ÿ` panicked.
    let mut line = "x".repeat(72);
    line.insert(71, 'ÿ');
    let text = format!("{line}S      1\n");
    let _ = convert("multibyte.igs", text.as_bytes());
}

#[test]
fn huge_finite_coordinates_are_written() {
    // 3.4e38 has 39 integer digits: more than the number formatter's
    // 32-byte stack buffer, which panicked on the write.
    let mut stl = vec![0u8; 80];
    stl.extend(1u32.to_le_bytes());
    for value in [
        0.0f32, 0.0, 1.0, 3.4e38, 0.0, 0.0, 0.0, 3.4e38, 0.0, 0.0, 0.0, 3.4e38,
    ] {
        stl.extend(value.to_le_bytes());
    }
    stl.extend([0, 0]);
    expect_page("huge.stl", &stl);
}

// --- images ------------------------------------------------------------------

#[test]
fn dicom_rle_fragment_with_bad_offsets_is_an_error() {
    // The RLE decoder sliced the fragment at the offsets its header gave.
    let full = fixture("sample_rle.dcm");
    let truncated = &full[..full.len() * 9 / 10];
    match convert("truncated.dcm", truncated) {
        Ok(report) => panic!("expected an error, got {} page(s)", report.page_count),
        Err(error) => {
            let message = error.to_string();
            assert!(
                message.contains("RLE") || message.contains("DICOM"),
                "{message}"
            );
        }
    }
}

#[test]
fn dicom_pixel_fragment_longer_than_the_file_is_an_error() {
    // The object reader zero-fills a buffer of the declared fragment length
    // before reading it: 4 GiB for this 600-byte file.
    let mut bytes = fixture("sample_rle.dcm");
    let item = bytes
        .windows(4)
        .rposition(|window| window == [0xfe, 0xff, 0x00, 0xe0])
        .unwrap();
    bytes[item + 4..item + 8].copy_from_slice(&0xffff_fff0u32.to_le_bytes());
    expect_error("long-fragment.dcm", &bytes, "longer than the file");
}

#[test]
fn dicom_meta_element_with_an_unknown_vr_is_an_error() {
    // An unknown VR was read with a 32-bit length taken from the value bytes.
    let mut bytes = fixture("sample_encapsulated_pdf.dcm");
    let element = bytes
        .windows(6)
        .position(|window| window == [0x02, 0x00, 0x03, 0x00, b'U', b'I'])
        .unwrap();
    bytes[element + 4] = 0xac;
    expect_error("bad-vr.dcm", &bytes, "unknown value representation");
}

#[test]
fn pam_without_endhdr_is_an_error() {
    // An empty line at end of input was skipped as a blank header line, so
    // the header loop never reached its end.
    expect_error(
        "truncated.pam",
        b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 4\nMAXVAL 2",
        "terminator",
    );
}

// --- documents ---------------------------------------------------------------

#[test]
fn oversized_standalone_math_is_refused() {
    expect_error("long.tex", &vec![b'a'; 300 * 1024], "standalone LaTeX math");
}

#[test]
fn deeply_nested_docx_part_is_refused() {
    let body = format!("{}{}", "<w:r>".repeat(5_000), "</w:r>".repeat(5_000));
    let document = format!(
        r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p>{body}</w:p></w:body></w:document>"#
    );
    let bytes = zip(&[
        (
            "[Content_Types].xml",
            br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        ),
        ("word/document.xml", document.as_bytes()),
    ]);
    expect_error("deep.docx", &bytes, "deeper than 256 levels");
}

#[test]
fn deeply_nested_html_is_refused() {
    let html = format!("{}x{}", "<div>".repeat(5_000), "</div>".repeat(5_000));
    expect_error("deep.html", html.as_bytes(), "deeper than 512 levels");
}

#[test]
fn markdown_line_of_unclosed_brackets_is_linear() {
    // Each `[`, `<` and `` `![ `` used to rescan the rest of the line.
    let line = format!(
        "{}{}{}\n",
        "[".repeat(200_000),
        "<".repeat(200_000),
        "`![".repeat(100_000)
    );
    expect_page("brackets.md", line.as_bytes());
}

#[test]
fn xlsx_references_past_the_sheet_grid_and_full_sheet_merges_finish() {
    let worksheet = br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="ZZZZZZ99999999999"><v>2</v></c></row></sheetData><mergeCells><mergeCell ref="A1:XFD1048576"/></mergeCells></worksheet>"#;
    let bytes = zip(&[
        (
            "[Content_Types].xml",
            br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
        ),
        (
            "xl/workbook.xml",
            br#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="a" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
        ),
        ("xl/worksheets/sheet1.xml", worksheet),
    ]);
    // Marking the 17 billion cells of a whole-grid merge never finished; now
    // the sheet's page count is the limit it reaches, before any rendering.
    expect_error("merge.xlsx", &bytes, "pagination exceeds");
}

// --- drawable output ---------------------------------------------------------
//
// These inputs converted, but into pages no renderer would draw: `inf` and
// `NaN` in path data, or a page size rsvg and browsers refuse.

/// Converts and returns the report with every page's SVG text.
fn convert_svgs(name: &str, bytes: &[u8]) -> (ConversionReport, Vec<String>) {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join(name);
    std::fs::write(&input, bytes).unwrap();
    let output = directory.path().join("out");
    let report = convert_path(&input, &output, &ConvertOptions::default())
        .unwrap_or_else(|error| panic!("{name}: expected a page, got {error}"));
    assert!(report.page_count > 0, "{name}: no page written");
    let pages = report
        .pages
        .iter()
        .map(|page| std::fs::read_to_string(output.join(&page.svg)).unwrap())
        .collect();
    (report, pages)
}

fn assert_finite_pages(name: &str, report: &ConversionReport, pages: &[String]) {
    for (page, svg) in report.pages.iter().zip(pages) {
        assert!(
            page.width_points.is_finite()
                && page.width_points > 0.0
                && page.height_points.is_finite()
                && page.height_points > 0.0,
            "{name}: page size {} x {}",
            page.width_points,
            page.height_points
        );
        for path in svg.split(" d=\"").skip(1) {
            let data = &path[..path.find('"').unwrap()];
            assert!(
                !data.contains(['n', 'N', 'i', 'I']),
                "{name}: non-finite path data {data:?}"
            );
        }
    }
}

const OBJ_TRIANGLES: &str = "v 0 0 0\nv 10 0 0\nv 0 10 0\nv 10 10 5\nf 1 2 3\nf 2 3 4\n";

#[test]
fn cad_number_that_overflows_is_not_a_coordinate() {
    // `146e1203` parses to `inf`; one such vertex made the bounding box, and
    // so every path on the page, infinite.
    let obj = format!("{OBJ_TRIANGLES}v 146e1203 0 0\nv 0 inf NaN\nf 4 5 6\n");
    let (report, pages) = convert_svgs("overflow.obj", obj.as_bytes());
    assert_finite_pages("overflow.obj", &report, &pages);

    let stl = "solid s\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 10 0 1\n\
               vertex 1e999 10 2\nendloop\nendfacet\nfacet normal 0 0 1\nouter loop\n\
               vertex 0 0 0\nvertex 10 0 2\nvertex 0 10 1\nendloop\nendfacet\nendsolid s\n";
    let (report, pages) = convert_svgs("overflow.stl", stl.as_bytes());
    assert_finite_pages("overflow.stl", &report, &pages);
}

#[test]
fn svg_path_with_an_overflowing_number_is_omitted_with_a_warning() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><path d="M 0 0 L 1e999 10 L 20 0" fill="red"/><rect width="10" height="10"/></svg>"#;
    let (report, pages) = convert_svgs("overflow.svg", svg);
    assert_finite_pages("overflow.svg", &report, &pages);
    assert!(
        all_warnings(&report)
            .iter()
            .any(|warning| warning.contains("non-finite coordinates")),
        "{:?}",
        all_warnings(&report)
    );
}

#[test]
fn page_too_large_to_render_is_scaled_down() {
    // Finite but astronomically large: rsvg refuses a page past about
    // 1e38 px, browsers far sooner.
    let obj = format!("{OBJ_TRIANGLES}v 1e95 -1e95 0\nf 1 2 5\n");
    let (report, pages) = convert_svgs("huge.obj", obj.as_bytes());
    assert_finite_pages("huge.obj", &report, &pages);
    let page = &report.pages[0];
    assert!(
        page.width_points <= 10_000_000.0 && page.height_points <= 10_000_000.0,
        "page is {} x {}",
        page.width_points,
        page.height_points
    );
    assert!(
        all_warnings(&report)
            .iter()
            .any(|warning| warning.contains("scaled by")),
        "{:?}",
        all_warnings(&report)
    );
}

#[test]
fn docx_margins_wider_than_the_page_are_clamped() {
    // 4294967295 twips is 2e8 points: every block landed that far off the
    // page, where rsvg ran out of memory drawing the picture.
    let document = br#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="99999999" w:h="5250"/><w:pgMar w:top="4294967295" w:right="4294967295" w:bottom="4294967295" w:left="-4294967295"/></w:sectPr></w:body></w:document>"#;
    let bytes = zip(&[
        (
            "[Content_Types].xml",
            br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        ),
        ("word/document.xml", document),
    ]);
    let (report, _) = convert_svgs("margins.docx", &bytes);
    assert!(
        all_warnings(&report)
            .iter()
            .any(|warning| warning.contains("DOCX page size or margins")),
        "{:?}",
        all_warnings(&report)
    );
    for page in &report.pages {
        assert!(page.width_points <= 14_400.0, "{}", page.width_points);
    }
}

#[test]
fn emf_header_bounds_wider_than_i32_are_an_error() {
    // `right - left` over i32::MIN..i32::MAX overflowed inside emf-core: a
    // panic in a debug build, and in a release build a 4294967295-point page
    // past what rsvg draws.
    let bounds = [i32::MIN, i32::MIN, i32::MAX, i32::MAX];
    let mut emf = Vec::new();
    emf.extend(1u32.to_le_bytes());
    emf.extend(108u32.to_le_bytes());
    for value in bounds.iter().chain(&bounds) {
        emf.extend(value.to_le_bytes());
    }
    emf.extend(b" EMF");
    emf.extend(0x10000u32.to_le_bytes());
    emf.extend(u32::MAX.to_le_bytes());
    emf.extend(u32::MAX.to_le_bytes());
    emf.extend(1u16.to_le_bytes());
    emf.extend(0u16.to_le_bytes());
    emf.extend([0u8; 12]);
    for value in [1i32, 1, 1, 1] {
        emf.extend(value.to_le_bytes());
    }
    emf.extend([0u8; 20]);
    assert_eq!(emf.len(), 108);
    emf.extend(14u32.to_le_bytes());
    emf.extend(20u32.to_le_bytes());
    emf.extend([0u8; 12]);
    expect_error("huge-bounds.emf", &emf, "wider than 2^31 device units");
}

#[test]
fn oversized_svg_picture_is_drawn_through_its_transform() {
    // rsvg refuses an embedded SVG picture past 32,767 user units, whatever
    // scales it down; this one is a million tall.
    let drawio = r#"<mxfile><diagram id="p" name="Page 1"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/><mxCell id="2" value="" style="shape=image;imageAspect=0;image=data:image/svg+xml,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAxMCAxMCI+PHJlY3Qgd2lkdGg9IjUiIGhlaWdodD0iNSIvPjwvc3ZnPg==;" vertex="1" parent="1"><mxGeometry x="0" y="0" width="1600" height="1000000" as="geometry"/></mxCell></root></mxGraphModel></diagram></mxfile>"#;
    let (report, pages) = convert_svgs("tall.drawio", drawio.as_bytes());
    assert_finite_pages("tall.drawio", &report, &pages);
    let images: Vec<&str> = pages[0].split("<image ").skip(1).collect();
    assert!(!images.is_empty(), "no picture written");
    for image in images {
        let tag = &image[..image.find('>').unwrap()];
        for attribute in [" width=\"", " height=\""] {
            let start = tag.find(attribute).unwrap() + attribute.len();
            let value: f64 = tag[start..start + tag[start..].find('"').unwrap()]
                .parse()
                .unwrap();
            assert!(value <= 32_767.0, "picture{attribute}{value}");
        }
    }
}

// --- time and memory ---------------------------------------------------------
//
// `scripts/stress-inputs.py` measures these at full size. Here each is cut
// to a size that a debug build finishes in seconds after the fix, and that
// cost gigabytes or minutes before it.

fn docx_body(body: &str) -> Vec<u8> {
    let document = format!(
        r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#
    );
    zip(&[
        (
            "[Content_Types].xml",
            br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        ),
        ("word/document.xml", document.as_bytes()),
    ])
}

fn pptx_slide(tree: &str) -> Vec<u8> {
    let slide = format!(
        r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree>{tree}</p:spTree></p:cSld></p:sld>"#
    );
    zip(&[
        (
            "[Content_Types].xml",
            br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/></Relationships>"#,
        ),
        (
            "ppt/presentation.xml",
            br#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/></p:presentation>"#,
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/></Relationships>"#,
        ),
        ("ppt/slides/slide1.xml", slide.as_bytes()),
    ])
}

#[test]
fn docx_word_of_many_characters_is_linear() {
    // Every character carried a copy of its whole run: a 100,000-character
    // word copied 10^10 bytes and peaked at 2 GiB, and 10^6 characters
    // exhausted memory.
    let word = "x".repeat(200_000);
    let report = expect_page(
        "word.docx",
        &docx_body(&format!("<w:p><w:r><w:t>{word}</w:t></w:r></w:p>")),
    );
    assert!(report.page_count > 1);
}

#[test]
fn pptx_paragraph_wrapped_to_a_line_per_character_is_cut() {
    // A 9525-EMU box is narrower than a character, so every character wrapped
    // onto its own line and became its own text node.
    let tree = format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="t"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="9525" cy="9525"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:t>{}</a:t></a:r></a:p></p:txBody></p:sp>"#,
        "x".repeat(200_000)
    );
    let report = expect_page("narrow.pptx", &pptx_slide(&tree));
    assert!(
        all_warnings(&report)
            .iter()
            .any(|warning| warning.contains("wraps to more than 5000 lines")),
        "{:?}",
        all_warnings(&report)
    );
    assert!(
        report.pages[0].node_count < 6_000,
        "{}",
        report.pages[0].node_count
    );
}

#[test]
fn excalidraw_with_too_many_elements_is_cut() {
    let elements = vec![r#"{"type":"line","x":1,"y":1,"points":[[0,0],[1,1]]}"#; 200_001];
    let json = format!(
        r#"{{"type":"excalidraw","elements":[{}]}}"#,
        elements.join(",")
    );
    let report = expect_page("many.excalidraw", json.as_bytes());
    assert!(
        all_warnings(&report)
            .iter()
            .any(|warning| warning.contains("only the first 200000 are drawn")),
        "{:?}",
        all_warnings(&report)
    );

    let points = vec!["[0,0]"; 5_000_001].join(",");
    let json = format!(
        r#"{{"type":"excalidraw","elements":[{{"type":"freedraw","points":[{points}]}}]}}"#
    );
    expect_error(
        "points.excalidraw",
        json.as_bytes(),
        "more than 5000000 points",
    );
}

#[test]
fn dxf_blocks_nested_past_the_recursion_limit_say_so() {
    let mut blocks = String::new();
    for level in 0..20 {
        blocks.push_str(&format!(
            "0\nBLOCK\n8\n0\n2\nB{level}\n70\n0\n10\n0\n20\n0\n"
        ));
        if level < 19 {
            blocks.push_str(&format!(
                "0\nINSERT\n8\n0\n2\nB{}\n10\n1\n20\n0\n",
                level + 1
            ));
        }
        blocks.push_str("0\nLINE\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n0\nENDBLK\n");
    }
    let dxf = format!(
        "0\nSECTION\n2\nBLOCKS\n{blocks}0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nINSERT\n8\n0\n2\nB0\n10\n0\n20\n0\n0\nENDSEC\n0\nEOF\n"
    );
    let report = expect_page("deep-blocks.dxf", dxf.as_bytes());
    assert!(
        all_warnings(&report)
            .iter()
            .any(|warning| warning.contains("nested more than 16 levels")),
        "{:?}",
        all_warnings(&report)
    );
}

// --- round 4: diagrams, Visio, SVG input and archive entries -------------------

#[test]
fn mermaid_edge_chain_on_one_line_is_linear() {
    // Each arrow of `a-->b-->c...` searched the rest of the line once per
    // arrow spelling: 20,000 nodes took 7 s in a release build, and 100,000
    // did not finish in 30 s.
    let chain = (0..30_000)
        .map(|index| format!("n{index}"))
        .collect::<Vec<_>>()
        .join("-->");
    expect_page("chain.mmd", format!("flowchart LR\n{chain}\n").as_bytes());
}

fn drawio_compressed(xml: &str) -> String {
    use base64::Engine;
    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(xml.as_bytes()).unwrap();
    base64::engine::general_purpose::STANDARD.encode(encoder.finish().unwrap())
}

const MX_CELLS: &str = r#"<mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/><mxCell id="2" value="x" vertex="1" parent="1"><mxGeometry width="80" height="40" as="geometry"/></mxCell></root></mxGraphModel>"#;

#[test]
fn truncated_compressed_drawio_body_says_so() {
    // The decoder returned what the truncated stream held, which then failed
    // as an XML syntax error that said nothing about compression.
    let mut body = drawio_compressed(&MX_CELLS.repeat(20));
    body.truncate(body.len() / 2 / 4 * 4);
    expect_error(
        "truncated.drawio",
        format!(r#"<mxfile><diagram id="a">{body}</diagram></mxfile>"#).as_bytes(),
        "drawio diagram is truncated",
    );
}

#[test]
fn drawio_document_type_is_reported_and_not_expanded() {
    let model = MX_CELLS.replace(r#"value="x""#, r#"value="&big;""#);
    let body = drawio_compressed(&format!(
        r#"<!DOCTYPE m [<!ENTITY big "aaaaaaaaaa">]>{model}"#
    ));
    let (report, pages) = convert_svgs(
        "doctype.drawio",
        format!(r#"<mxfile><diagram id="a">{body}</diagram></mxfile>"#).as_bytes(),
    );
    assert!(
        all_warnings(&report)
            .iter()
            .any(|warning| warning.contains("declares a document type")),
        "{:?}",
        all_warnings(&report)
    );
    assert!(!pages[0].contains("aaaaaaaaaa"));
}

#[test]
fn embedded_source_too_long_for_one_attribute_is_left_out() {
    // SVG input is embedded in the root element's `content` attribute. Past
    // 10,000,000 bytes once escaped, libxml2 refuses the attribute and rsvg
    // the whole page; each `"` here is escaped to six bytes.
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"/><text x="1" y="9">{}</text></svg>"#,
        "\"".repeat(1_700_000)
    );
    let (report, pages) = convert_svgs("long-source.svg", svg.as_bytes());
    assert!(
        all_warnings(&report)
            .iter()
            .any(|warning| warning.contains("it is not embedded in the SVG")),
        "{:?}",
        all_warnings(&report)
    );
    assert!(!pages[0].contains(" content=\""));
    assert!(pages[0].contains("<path"));
}

#[test]
fn visio_shape_geometry_rows_are_capped() {
    // 500,000 rows made one path over 10,000,000 bytes, which rsvg refuses.
    let rows = r#"<Row T="LineTo"><Cell N="X" V="1"/><Cell N="Y" V="1"/></Row>"#.repeat(100_010);
    let vdx = format!(
        r#"<?xml version="1.0"?><VisioDocument xmlns="urn:visio"><Pages><Page ID="1" NameU="P"><PageSheet><Cell N="PageWidth" V="4"/><Cell N="PageHeight" V="3"/></PageSheet><Shapes><Shape ID="2" NameU="Long" Type="Shape"><Cell N="PinX" V="2"/><Cell N="PinY" V="1.5"/><Cell N="Width" V="2"/><Cell N="Height" V="1"/><Section N="Geometry"><Row T="MoveTo"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row>{rows}</Section></Shape></Shapes></Page></Pages></VisioDocument>"#
    );
    let report = expect_page("rows.vdx", vdx.as_bytes());
    assert!(
        all_warnings(&report)
            .iter()
            .any(|warning| warning.contains("more than 100000 geometry rows")),
        "{:?}",
        all_warnings(&report)
    );
}

/// Sets the compression method and flags of one entry in both its headers.
fn patch_zip_entry(bytes: &mut [u8], name: &str, method: u16, flags: u16) {
    let mut offset = 0;
    while let Some(found) = bytes[offset..]
        .windows(4)
        .position(|window| window == b"PK\x01\x02")
    {
        let central = offset + found;
        let name_length = u16::from_le_bytes([bytes[central + 28], bytes[central + 29]]) as usize;
        if &bytes[central + 46..central + 46 + name_length] == name.as_bytes() {
            bytes[central + 8..central + 10].copy_from_slice(&flags.to_le_bytes());
            bytes[central + 10..central + 12].copy_from_slice(&method.to_le_bytes());
            let local =
                u32::from_le_bytes(bytes[central + 42..central + 46].try_into().unwrap()) as usize;
            bytes[local + 6..local + 8].copy_from_slice(&flags.to_le_bytes());
            bytes[local + 8..local + 10].copy_from_slice(&method.to_le_bytes());
        }
        offset = central + 4;
    }
}

#[test]
fn unreadable_package_entry_is_named_rather_than_called_missing() {
    let document = br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>x</w:t></w:r></w:p></w:body></w:document>"#;
    let package = zip(&[
        (
            "_rels/.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        ),
        ("word/document.xml", document),
    ]);
    // bzip2 is not a method the zip crate was built with: the bare error
    // was "compression method not supported: 12".
    let mut bzip2 = package.clone();
    patch_zip_entry(&mut bzip2, "word/document.xml", 12, 0);
    expect_error(
        "bzip2.docx",
        &bzip2,
        "ZIP entry word/document.xml cannot be read",
    );
    // An encrypted entry was reported as "DOCX is missing word/document.xml".
    let mut encrypted = package;
    patch_zip_entry(&mut encrypted, "word/document.xml", 8, 1);
    expect_error(
        "encrypted.docx",
        &encrypted,
        "ZIP entry word/document.xml cannot be read",
    );
}

#[test]
fn missing_package_part_is_named() {
    // This was "ZIP error: specified file not found in archive", with no
    // word of which part the package lacks.
    let package = zip(&[
        (
            "_rels/.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.microsoft.com/visio/2010/relationships/visioDocument" Target="visio/document.xml"/></Relationships>"#,
        ),
        ("visio/document.xml", br#"<VisioDocument xmlns="urn:visio"/>"#),
        (
            "visio/_rels/document.xml.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId2" Type="http://schemas.microsoft.com/visio/2010/relationships/pages" Target="pages/pages.xml"/></Relationships>"#,
        ),
    ]);
    expect_error(
        "no-pages.vsdx",
        &package,
        "ZIP package has no entry visio/pages/pages.xml",
    );
}

// --- round 5: draw.io reader from #96, and CMMN ---------------------------------

fn drawio_cell(value: &str, style: &str) -> String {
    format!(
        r#"<mxfile><diagram id="a"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/><mxCell id="2" value="{value}" style="{style}" vertex="1" parent="1"><mxGeometry x="10" y="10" width="160" height="80" as="geometry"/></mxCell></root></mxGraphModel></diagram></mxfile>"#
    )
}

#[test]
fn picture_with_no_area_is_left_out() {
    // A draw.io image cell 1e-320 high was written as an `<image>` with
    // `height="0"`. SVG draws nothing for it, but rsvg failed the whole page
    // with "InvalidSize" because the picture was itself an SVG.
    use base64::Engine;
    let image = base64::engine::general_purpose::STANDARD
        .encode(r#"<svg xmlns="http://www.w3.org/2000/svg" width="192" height="99"/>"#);
    let page = drawio_cell("", &format!("table;image=data:image/svg+xml,{image}"))
        .replace(r#"height="80""#, r#"height="1e-320""#);
    let (report, pages) = convert_svgs("empty-image.drawio", page.as_bytes());
    assert_finite_pages("empty-image.drawio", &report, &pages);
    for image in pages[0].split("<image ").skip(1) {
        let tag = &image[..image.find('>').unwrap()];
        assert!(
            !tag.contains(r#"width="0""#) && !tag.contains(r#"height="0""#),
            "{tag}"
        );
    }
}

#[test]
fn compressed_drawio_body_in_cdata_is_read() {
    // A CDATA section was taken to hold a readable model only, so compressed
    // data in one failed as "not a drawio document". draw.io reads it.
    let body = drawio_compressed(MX_CELLS);
    let file = format!(r#"<mxfile><diagram id="a"><![CDATA[ {body} ]]></diagram></mxfile>"#);
    let (report, pages) = convert_svgs("cdata.drawio", file.as_bytes());
    assert_finite_pages("cdata.drawio", &report, &pages);
    assert!(pages[0].contains(">x</tspan>"), "{}", pages[0]);
}

#[test]
fn drawio_label_font_size_is_bounded() {
    // `font-size:1e400px` in a label's HTML reached the page as an infinite
    // size, written `font-size="0"`, and `fontSize=1000000` drew a long label
    // at a size rsvg took over a minute on.
    let label = "&lt;span style=&quot;font-size:1e400px&quot;&gt;ab&lt;/span&gt; &lt;span style=&quot;font-size:4294967296px&quot;&gt;cd&lt;/span&gt;";
    for style in ["html=1;whiteSpace=wrap;", "fontSize=1000000;"] {
        let (report, pages) = convert_svgs("font.drawio", drawio_cell(label, style).as_bytes());
        assert_finite_pages("font.drawio", &report, &pages);
        for size in pages[0].split(r#"font-size=""#).skip(1) {
            let size: f64 = size[..size.find('"').unwrap()].parse().unwrap();
            assert!((1.0..=10_000.0).contains(&size), "{style}: {size}");
        }
    }
}

fn longest_text_run(page: &str) -> usize {
    page.split("<tspan")
        .skip(1)
        .filter_map(|piece| piece.split_once('>'))
        .map(|(_, rest)| rest.split('<').next().unwrap_or("").chars().count())
        .max()
        .unwrap_or(0)
}

#[test]
fn unbroken_word_in_a_cmmn_or_bpmn_shape_is_cut() {
    // The shape label wrapper kept a word longer than the line whole, so a
    // name of one 20,000-character word became one text run, which rsvg took
    // over 30 s to lay out.
    let word = "x".repeat(20_000);
    let cmmn = format!(
        r#"<definitions xmlns="http://www.omg.org/spec/CMMN/20151109/MODEL" xmlns:cmmndi="http://www.omg.org/spec/CMMN/20151109/CMMNDI" xmlns:dc="http://www.omg.org/spec/CMMN/20151109/DC"><case id="c"><casePlanModel id="p" name="Plan"><planItem id="i" name="{word}" definitionRef="t"/><humanTask id="t" name="{word}"/></casePlanModel></case><cmmndi:CMMNDI><cmmndi:CMMNDiagram id="d"><cmmndi:CMMNShape id="s" cmmnElementRef="i"><dc:Bounds x="10" y="10" width="140" height="70"/></cmmndi:CMMNShape></cmmndi:CMMNDiagram></cmmndi:CMMNDI></definitions>"#
    );
    let bpmn = format!(
        r#"<definitions xmlns="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI" xmlns:dc="http://www.omg.org/spec/DD/20100524/DC"><process id="p"><task id="t" name="{word}"/></process><bpmndi:BPMNDiagram id="d"><bpmndi:BPMNPlane id="pl" bpmnElement="p"><bpmndi:BPMNShape id="s" bpmnElement="t"><dc:Bounds x="10" y="10" width="140" height="70"/></bpmndi:BPMNShape></bpmndi:BPMNPlane></bpmndi:BPMNDiagram></definitions>"#
    );
    for (name, source) in [("long-word.cmmn", cmmn), ("long-word.bpmn", bpmn)] {
        let (report, pages) = convert_svgs(name, source.as_bytes());
        assert_finite_pages(name, &report, &pages);
        let longest = pages.iter().map(|page| longest_text_run(page)).max();
        assert!(longest.unwrap_or(0) <= 40, "{name}: {longest:?}");
    }
}

#[test]
fn drawio_label_clips_have_usable_and_unique_ids() {
    // A cell id with a space or `)` ended `url(#...)` early, so the clip was
    // ignored; two cells with the same id wrote two clip paths with the same
    // id, so the second label was cut to the first cell's box.
    let cell = |id: &str, x: u32, y: u32| {
        format!(
            r#"<mxCell id="{id}" value="A label that overflows its box" style="whiteSpace=wrap;html=1;overflow=hidden;" vertex="1" parent="1"><mxGeometry x="{x}" y="{y}" width="40" height="30" as="geometry"/></mxCell>"#
        )
    };
    let drawio = format!(
        r#"<mxfile><diagram id="d" name="P"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>{}{}{}</root></mxGraphModel></diagram></mxfile>"#,
        cell("a b)", 10, 10),
        cell("x", 10, 100),
        cell("x", 200, 200)
    );
    let (_, pages) = convert_svgs("clip-ids.drawio", drawio.as_bytes());
    let page = &pages[0];
    let ids: Vec<&str> = page
        .split("<clipPath id=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect();
    assert_eq!(ids.len(), 3, "{page}");
    for (index, id) in ids.iter().enumerate() {
        assert!(
            id.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')),
            "{id}"
        );
        assert!(!ids[..index].contains(id), "{id} is repeated");
        assert!(
            page.contains(&format!("clip-path=\"url(#{id})\"")),
            "{id} is not used"
        );
    }
}

#[test]
fn noncharacters_in_text_are_left_out_of_the_svg() {
    // U+FFFE and U+FFFF are not XML characters, so a page that carried one
    // in a text run or a title was refused whole by every XML reader.
    let text = "hello \u{fffe} world \u{ffff}!\n";
    let drawio = "<mxfile><diagram id=\"d\" name=\"P&#xFFFE;\"><mxGraphModel><root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/><mxCell id=\"2\" value=\"A&#xFFFF;B\" vertex=\"1\" parent=\"1\"><mxGeometry x=\"10\" y=\"10\" width=\"80\" height=\"30\" as=\"geometry\"/></mxCell></root></mxGraphModel></diagram></mxfile>";
    for (name, source) in [("nonchar.txt", text), ("nonchar.drawio", drawio)] {
        let (_, pages) = convert_svgs(name, source.as_bytes());
        for page in &pages {
            assert!(
                !page.contains(['\u{fffe}', '\u{ffff}']),
                "{name}: a noncharacter reached the SVG"
            );
            resvg::usvg::roxmltree::Document::parse(page)
                .unwrap_or_else(|error| panic!("{name}: the SVG is not XML: {error}"));
        }
    }
}

// --- ZIP container limits shared through `ZipPackage` (#556) -------------------

/// Sets the expanded size one entry declares in the central directory, so a
/// few bytes can stand in for an entry of any size.
fn declare_zip_entry_size(bytes: &mut [u8], name: &str, size: u32) {
    let mut offset = 0;
    let mut patched = false;
    while let Some(found) = bytes[offset..]
        .windows(4)
        .position(|window| window == b"PK\x01\x02")
    {
        let central = offset + found;
        let name_length = u16::from_le_bytes([bytes[central + 28], bytes[central + 29]]) as usize;
        if &bytes[central + 46..central + 46 + name_length] == name.as_bytes() {
            bytes[central + 24..central + 28].copy_from_slice(&size.to_le_bytes());
            patched = true;
        }
        offset = central + 4;
    }
    assert!(patched, "no central directory entry named {name}");
}

/// A ZIP of `count` empty entries, plus the parts a reader looks for.
fn zip_with_many_entries(count: usize, parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in parts {
        writer.start_file(*name, options).unwrap();
        writer.write_all(data).unwrap();
    }
    for index in parts.len()..count {
        writer.start_file(format!("e/{index}"), options).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

const MIB: u32 = 1024 * 1024;

#[test]
fn zip_formats_refuse_an_entry_over_their_own_limit_in_the_same_words() {
    // (file name, the part the reader opens first, that format's entry limit)
    let cases: &[(&str, &str, u32)] = &[
        ("big.omex", "manifest.xml", 32 * MIB),
        ("big.bcfzip", "bcf.version", 16 * MIB),
        ("big.aasx", "_rels/.rels", 16 * MIB),
        ("big.idml", "designmap.xml", 32 * MIB),
        ("big.hwpx", "Contents/section0.xml", 64 * MIB),
        ("big.xmind", "content.xml", 64 * MIB),
        ("big.cbz", "page1.png", 96 * MIB),
        ("big.fb2.zip", "book.fb2", 128 * MIB),
        ("big.kmz", "doc.kml", 32 * MIB),
        ("big.xlsb", "xl/workbook.bin", 64 * MIB),
        ("big.3mf", "3D/3dmodel.model", 128 * MIB),
        ("big-rels.3mf", "_rels/.rels", 4 * MIB),
        ("big.ifczip", "model.ifc", 64 * MIB),
    ];
    for &(file, part, limit) in cases {
        let mut package = zip(&[(part, b"<x/>")]);
        declare_zip_entry_size(&mut package, part, limit + 1);
        expect_error(
            file,
            &package,
            &format!(
                "ZIP entry {part} is {} bytes; maximum is {limit} bytes",
                limit + 1
            ),
        );
        // At the limit the size is accepted and the reader goes on to the
        // content; whether that content is a valid document is not the point.
        let mut package = zip(&[(part, b"<x/>")]);
        declare_zip_entry_size(&mut package, part, limit);
        if let Err(error) = convert(file, &package) {
            let message = error.to_string();
            assert!(!message.contains("maximum is"), "{file}: {message}");
        }
    }
}

#[test]
fn zip_formats_refuse_more_entries_than_their_own_limit_in_the_same_words() {
    let cases: &[(&str, usize)] = &[
        ("many.omex", 100_000),
        ("many.bcfzip", 100_000),
        ("many.aasx", 100_000),
        ("many.idml", 100_000),
        ("many.hwpx", 100_000),
        ("many.xmind", 100_000),
        ("many.cbz", 100_000),
        ("many.fb2.zip", 10_000),
        ("many.kmz", 10_000),
        ("many.xlsb", 10_000),
        ("many.3mf", 100_000),
        ("many.ifczip", 10_000),
    ];
    for &(file, limit) in cases {
        let package = zip_with_many_entries(limit + 1, &[]);
        expect_error(
            file,
            &package,
            &format!(
                "ZIP package contains {} entries; maximum is {limit}",
                limit + 1
            ),
        );
    }
}

#[test]
fn a_file_that_is_not_a_zip_names_the_format_it_was_read_as() {
    for (file, format) in [
        ("text.omex", "OMEX"),
        ("text.bcfzip", "BCFZIP"),
        ("text.aasx", "AASX"),
        ("text.idml", "IDML"),
        ("text.hwpx", "HWPX"),
        ("text.xmind", "XMind"),
        ("text.cbz", "CBZ"),
        ("text.fb2.zip", "FictionBook"),
        ("text.kmz", "KMZ"),
        ("text.xlsb", "XLSB"),
        ("text.3mf", "3MF"),
        ("text.ifczip", "IfcZIP"),
    ] {
        expect_error(
            file,
            b"this is plain text, not an archive",
            &format!("invalid {format} ZIP package"),
        );
    }
}

#[test]
fn zip_formats_that_bound_every_entry_refuse_a_declared_total_over_their_limit() {
    // KMZ, XLSB and IfcZIP add up the sizes the central directory declares
    // for every entry, read or not, before reading anything.
    let cases: &[(&str, &[&str], u32)] = &[
        (
            "total.kmz",
            &["doc.kml", "a.png", "b.png", "c.png", "d.png"],
            32 * MIB,
        ),
        (
            "total.xlsb",
            &["xl/workbook.bin", "a.bin", "b.bin"],
            64 * MIB,
        ),
        ("total.ifczip", &["model.ifc", "side.txt"], 40 * MIB),
    ];
    let totals = [128 * MIB, 128 * MIB, 64 * MIB];
    for (&(file, names, each), total) in cases.iter().zip(totals) {
        let parts: Vec<(&str, &[u8])> = names.iter().map(|name| (*name, &b"<x/>"[..])).collect();
        let mut package = zip(&parts);
        for name in names {
            declare_zip_entry_size(&mut package, name, each);
        }
        let last = names.last().unwrap();
        expect_error(
            file,
            &package,
            &format!("ZIP package expands beyond {total} bytes in total at entry {last}"),
        );
        // One entry fewer stays within the total.
        let parts = &parts[..parts.len() - 1];
        let mut package = zip(parts);
        for (name, _) in parts {
            declare_zip_entry_size(&mut package, name, each);
        }
        if let Err(error) = convert(file, &package) {
            let message = error.to_string();
            assert!(!message.contains("in total"), "{file}: {message}");
        }
    }
}

#[test]
fn cbz_stops_at_the_total_of_the_images_it_has_read() {
    // The total of the images read is the input limit when that is below
    // 384 MiB; three 400-byte pages compress to far less than that.
    let page = [0_u8; 400];
    let package = zip(&[
        ("1.png", &page[..]),
        ("2.png", &page[..]),
        ("3.png", &page[..]),
    ]);
    assert!(package.len() < 1_000, "{} bytes", package.len());
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("total.cbz");
    std::fs::write(&input, &package).unwrap();
    let options = ConvertOptions {
        max_input_bytes: 1_000,
        ..ConvertOptions::default()
    };
    let error = convert_path(&input, directory.path().join("out"), &options).unwrap_err();
    assert!(
        matches!(&error, Error::LimitExceeded(message)
            if message == "ZIP package expands beyond 1000 bytes in total at entry 3.png"),
        "{error}"
    );
}

// --- what a picture may bring along ------------------------------------------
//
// The hidden data here is made-up text. Nothing in these files can run.

const HIDDEN: &[u8] = b"MZ harmless test data, not a program. ";

fn red_png() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[200, 30, 30]).unwrap();
    writer.finish().unwrap();
    bytes
}

fn pptx_with_picture(name: &str, picture: &[u8]) -> Vec<u8> {
    let relationships = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/{name}"/></Relationships>"#
    );
    zip(&[
        (
            "ppt/presentation.xml",
            br#"<p:presentation xmlns:p="p" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/></p:presentation>"#,
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            br#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/></Relationships>"#,
        ),
        (
            "ppt/slides/slide1.xml",
            br#"<p:sld xmlns:p="p" xmlns:a="a" xmlns:r="r"><p:cSld><p:spTree><p:pic><p:nvPicPr><p:cNvPr id="2" name="Logo"/></p:nvPicPr><p:blipFill><a:blip r:embed="rId1"/></p:blipFill><p:spPr><a:xfrm><a:off x="127000" y="127000"/><a:ext cx="1270000" cy="635000"/></a:xfrm></p:spPr></p:pic></p:spTree></p:cSld></p:sld>"#,
        ),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            relationships.as_bytes(),
        ),
        (&format!("ppt/media/{name}"), picture),
    ])
}

/// The bytes of the only picture on the only page.
fn picture_on(page: &str) -> Vec<u8> {
    use base64::Engine as _;
    let start = page.find(";base64,").expect("no picture") + ";base64,".len();
    let end = start + page[start..].find('"').unwrap();
    base64::engine::general_purpose::STANDARD
        .decode(&page[start..end])
        .unwrap()
}

#[test]
fn a_picture_keeps_its_drawing_and_leaves_hidden_data_behind() {
    let png = red_png();
    let (report, pages) = convert_svgs("plain.pptx", &pptx_with_picture("image1.png", &png));
    assert!(
        all_warnings(&report).is_empty(),
        "{:?}",
        all_warnings(&report)
    );
    assert_eq!(picture_on(&pages[0]), png);

    let mut padded = png.clone();
    padded.extend(HIDDEN.repeat(4_000));
    let (report, pages) = convert_svgs("hidden.pptx", &pptx_with_picture("image1.png", &padded));
    assert_eq!(picture_on(&pages[0]), png);
    let warnings = all_warnings(&report);
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("not part of the drawing")),
        "{warnings:?}"
    );
}

#[test]
fn a_file_under_a_picture_name_is_left_out_with_a_warning() {
    let (report, pages) = convert_svgs(
        "renamed.pptx",
        &pptx_with_picture("image1.png", &HIDDEN.repeat(4_000)),
    );
    assert!(!pages[0].contains("<image"), "{}", pages[0]);
    let warnings = all_warnings(&report);
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("not an image, though it is declared as image/png")),
        "{warnings:?}"
    );
}

#[test]
fn an_svg_picture_of_a_slide_only_draws() {
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><metadata>{}</metadata><script>x()</script><rect width="10" height="10" fill="#c81e1e" onclick="x()"/><image href="https://example.invalid/a.png" width="1" height="1"/></svg>"##,
        "QUJD".repeat(60_000)
    );
    let (report, pages) = convert_svgs(
        "logo.pptx",
        &pptx_with_picture("image1.svg", svg.as_bytes()),
    );
    let kept = String::from_utf8(picture_on(&pages[0])).unwrap();
    assert!(
        kept.contains(r##"<rect width="10" height="10" fill="#c81e1e"/>"##),
        "{kept}"
    );
    for gone in ["script", "onclick", "example.invalid", "QUJDQUJD"] {
        assert!(!kept.contains(gone), "{gone} is still there");
    }
    let warnings = all_warnings(&report);
    for said in ["scripts and event handlers", "links and references"] {
        assert!(
            warnings.iter().any(|warning| warning.contains(said)),
            "{said}: {warnings:?}"
        );
    }
}

#[test]
fn the_source_kept_in_an_svg_page_leaves_long_metadata_out() {
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256"><metadata id="payload">{}</metadata><rect width="256" height="256" fill="#2060c0"/></svg>"##,
        "QUJD".repeat(60_000)
    );
    let (report, pages) = convert_svgs("logo.svg", svg.as_bytes());
    assert!(!pages[0].contains("QUJDQUJD"));
    assert!(
        pages[0].contains("content=\"") && pages[0].contains("#2060c0"),
        "{}",
        pages[0]
    );
    let warnings = all_warnings(&report);
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("240000 byte(s)")),
        "{warnings:?}"
    );

    let small = svg.replace(&"QUJD".repeat(60_000), "an ordinary note");
    let (report, pages) = convert_svgs("small.svg", small.as_bytes());
    assert!(
        all_warnings(&report).is_empty(),
        "{:?}",
        all_warnings(&report)
    );
    assert!(pages[0].contains("an ordinary note"));
}

/// An EMF of a red rectangle: header, solid brush, rectangle, end of file.
fn rectangle_emf() -> Vec<u8> {
    let words: [i32; 40] = [
        1,
        88,
        0,
        0,
        200,
        100,
        0,
        0,
        5292,
        2646,
        0x464D_4520,
        0x10000,
        160,
        5,
        2,
        0,
        0,
        0,
        1024,
        768,
        270,
        203,
        39,
        24,
        1,
        0,
        0xFF,
        0,
        37,
        12,
        1,
        43,
        24,
        10,
        10,
        190,
        90,
        14,
        20,
        0,
    ];
    let mut bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    bytes.extend(16i32.to_le_bytes());
    bytes.extend(20i32.to_le_bytes());
    bytes
}

fn visio_with_picture(emf: &[u8]) -> Vec<u8> {
    zip(&[
        (
            "_rels/.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.microsoft.com/visio/2010/relationships/document" Target="visio/document.xml"/></Relationships>"#,
        ),
        (
            "visio/document.xml",
            br#"<VisioDocument xmlns="http://schemas.microsoft.com/office/visio/2012/main"/>"#,
        ),
        (
            "visio/_rels/document.xml.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId2" Type="http://schemas.microsoft.com/visio/2010/relationships/pages" Target="pages/pages.xml"/></Relationships>"#,
        ),
        (
            "visio/pages/pages.xml",
            br#"<Pages xmlns="http://schemas.microsoft.com/office/visio/2012/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><Page ID="0" NameU="Page-1"><PageSheet><Cell N="PageWidth" V="8.5"/><Cell N="PageHeight" V="11"/></PageSheet><Rel r:id="rId1"/></Page></Pages>"#,
        ),
        (
            "visio/pages/_rels/pages.xml.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.microsoft.com/visio/2010/relationships/page" Target="page1.xml"/></Relationships>"#,
        ),
        (
            "visio/pages/page1.xml",
            br#"<PageContents xmlns="http://schemas.microsoft.com/office/visio/2012/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><Shapes><Shape ID="1" Type="Foreign"><Cell N="PinX" V="2"/><Cell N="PinY" V="9"/><Cell N="Width" V="2"/><Cell N="Height" V="1"/><Cell N="LocPinX" V="1"/><Cell N="LocPinY" V="0.5"/><ForeignData ForeignType="EnhMetaFile"><Rel r:id="rId7"/></ForeignData></Shape></Shapes></PageContents>"#,
        ),
        (
            "visio/pages/_rels/page1.xml.rels",
            br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId7" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.emf"/></Relationships>"#,
        ),
        ("visio/media/image1.emf", emf),
    ])
}

#[test]
fn a_damaged_metafile_in_a_visio_drawing_is_a_warning() {
    let good = rectangle_emf();
    let (_, pages) = convert_svgs("good.vsdx", &visio_with_picture(&good));
    assert!(
        pages[0].contains("data:image/svg+xml;base64,"),
        "{}",
        pages[0]
    );
    // One damaged word at a time: the reader of metafiles gives up on some
    // of them with a panic, which must stay with the picture.
    let mut refused = 0;
    for offset in (0..good.len()).step_by(4) {
        for value in [u32::MAX, 0x7FFF_FFFF, 0] {
            let mut damaged = good.clone();
            damaged[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            let report = expect_page("damaged.vsdx", &visio_with_picture(&damaged));
            refused += usize::from(!all_warnings(&report).is_empty());
        }
    }
    assert!(refused > 0);
}

#[test]
fn macros_and_controls_of_an_office_file_are_named() {
    let plain = docx_body("<w:p><w:r><w:t>Hello</w:t></w:r></w:p>");
    let report = expect_page("plain.docx", &plain);
    assert!(
        all_warnings(&report).is_empty(),
        "{:?}",
        all_warnings(&report)
    );

    let mut writer = zip::ZipWriter::new_append(Cursor::new(plain)).unwrap();
    for name in ["word/vbaProject.bin", "word/activeX/activeX1.xml"] {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(HIDDEN).unwrap();
    }
    let bytes = writer.finish().unwrap().into_inner();
    let warnings = all_warnings(&expect_page("macros.docm", &bytes));
    for said in ["contains macros", "ActiveX controls"] {
        assert!(
            warnings.iter().any(|warning| warning.contains(said)),
            "{said}: {warnings:?}"
        );
    }
}

fn pdf_with_catalog(entries: &str) -> Vec<u8> {
    format!(
        "%PDF-1.7\n1 0 obj\n<</Type/Catalog/Pages 2 0 R{entries}>>\nendobj\n2 0 obj\n<</Type/Pages/Kids[3 0 R]/Count 1>>\nendobj\n3 0 obj\n<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]>>\nendobj\n4 0 obj\n<</S/JavaScript/JS(app.beep\\(0\\))>>\nendobj\ntrailer\n<</Size 5/Root 1 0 R>>\n%%EOF\n"
    )
    .into_bytes()
}

#[test]
fn a_pdf_that_would_run_a_script_when_opened_says_so() {
    let says = |entries: &str| {
        all_warnings(&expect_page("open.pdf", &pdf_with_catalog(entries)))
            .iter()
            .any(|warning| warning.contains("script or an action"))
    };
    for entries in [
        "/OpenAction 4 0 R",
        "/OpenAction<</S/GoTo/D[3 0 R/Fit]/Next 4 0 R>>",
        "/OpenAction<</S/Launch/F(a.txt)>>",
        "/AA<</WC 4 0 R>>",
        "/Names<</JavaScript<</Names[(a)4 0 R]>>>>",
    ] {
        assert!(says(entries), "{entries}");
    }
    for entries in [
        "",
        "/OpenAction[3 0 R/Fit]",
        "/OpenAction<</S/GoTo/D[3 0 R/Fit]>>",
    ] {
        assert!(!says(entries), "{entries}");
    }
}
