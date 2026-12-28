use std::fs;
use std::process::Command;

use tempfile::TempDir;

fn ascii_dxf(version: &str, code_page: &str, text: &[u8]) -> Vec<u8> {
    let mut buffer = format!(
        "0\r\nSECTION\r\n2\r\nHEADER\r\n9\r\n$DWGCODEPAGE\r\n3\r\n{code_page}\r\n9\r\n$ACADVER\r\n1\r\n{version}\r\n0\r\nENDSEC\r\n0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nTEXT\r\n8\r\n0\r\n10\r\n10\r\n20\r\n10\r\n40\r\n2\r\n1\r\n"
    )
    .into_bytes();
    buffer.extend_from_slice(text);
    buffer.extend_from_slice(b"\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n");
    buffer
}

/// The texts of a page, one per `<text>`, without the runs they are set in.
fn texts(svg: &str) -> Vec<String> {
    svg.split("<text ")
        .skip(1)
        .map(|element| {
            let element = element.split("</text>").next().unwrap();
            element[element.find('>').unwrap() + 1..]
                .split('<')
                .map(|part| part.split_once('>').map_or(part, |(_, text)| text))
                .collect()
        })
        .collect()
}

fn convert_text(version: &str, encoding: &str, text: &[u8]) -> Vec<String> {
    convert(&ascii_dxf(version, encoding, text))
}

fn convert(drawing: &[u8]) -> Vec<String> {
    let workspace = TempDir::new().unwrap();
    let input = workspace.path().join("drawing.dxf");
    let output = workspace.path().join("out");
    fs::write(&input, drawing).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg(&input)
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    texts(&fs::read_to_string(output.join("page-0001.svg")).unwrap())
}

#[test]
fn legacy_ascii_dxf_uses_its_declared_japanese_code_page() {
    // “耐圧試験 ﾃｩ”. The last two bytes are also UTF-8 for “é”;
    // the DXF header, not a per-line guess, determines their meaning.
    let expected = "耐圧試験 ﾃｩ";
    let drawn = convert_text(
        "AC1018",
        "ANSI_932",
        b"\x91\xcf\x88\xb3\x8e\x8e\x8c\xb1 \xc3\xa9",
    );
    assert!(drawn == [expected]);
    let drawn = convert_text("AC1018", "ANSI_932", b"\xc3\xa9");
    assert!(drawn == ["ﾃｩ"]);
}

#[test]
fn r2007_keeps_utf8_even_with_the_legacy_japanese_header() {
    let expected = "耐圧試験 é";
    let drawn = convert_text("AC1021", "ANSI_932", expected.as_bytes());
    assert!(drawn == [expected]);
}

#[test]
fn ansi_1252_fallback_still_reads_legacy_labels() {
    let drawn = convert_text("AC1018", "ANSI_1252", b"Angle 45\xb0");
    assert!(drawn == ["Angle 45°"]);
}

#[test]
fn japanese_labels_are_read_where_no_code_page_is_declared() {
    // Jw_cad writes Shift_JIS and no $DWGCODEPAGE.
    let label = b"\x91\xcf\x88\xb3\x8e\x8e\x8c\xb1 A-1";
    let mut drawing = b"0\r\nSECTION\r\n2\r\nENTITIES\r\n".to_vec();
    for height in 0..8 {
        drawing.extend_from_slice(
            format!("0\r\nTEXT\r\n8\r\n0\r\n10\r\n0\r\n20\r\n{height}0\r\n40\r\n2\r\n1\r\n")
                .as_bytes(),
        );
        drawing.extend_from_slice(label);
        drawing.extend_from_slice(b"\r\n");
    }
    drawing.extend_from_slice(b"0\r\nENDSEC\r\n0\r\nEOF\r\n");
    assert_eq!(convert(&drawing), vec!["耐圧試験 A-1"; 8]);
}
