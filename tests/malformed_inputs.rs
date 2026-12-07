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
