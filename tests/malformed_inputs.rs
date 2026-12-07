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
