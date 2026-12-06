use std::fs;
use std::process::Command;

#[test]
fn transform_replaces_output_only_after_success() {
    let temporary = tempfile::tempdir().unwrap();
    let input = temporary.path().join("input.svg");
    let output = temporary.path().join("output.svg");
    fs::write(&input, br#"<svg viewBox="0 0 10.123 10"/>"#).unwrap();
    fs::write(&output, "previous output").unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("transform")
        .arg(&input)
        .arg("--output")
        .arg(&output)
        .arg("--precision")
        .arg(usize::MAX.to_string())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("precision must be between 0 and 12"));
    assert_eq!(fs::read_to_string(&output).unwrap(), "previous output");

    fs::write(&input, br#"<svg width="100%" height="100%"/>"#).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("transform")
        .arg(&input)
        .arg("--output")
        .arg(&output)
        .arg("--responsive")
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("requires a viewBox"));
    assert_eq!(fs::read_to_string(&output).unwrap(), "previous output");

    fs::write(&input, br#"<html/>"#).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("transform")
        .arg(&input)
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("not an SVG element"));
    assert_eq!(fs::read_to_string(&output).unwrap(), "previous output");

    fs::write(&input, br#"<svg viewBox="0 0 10.123 10"/>"#).unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("transform")
        .arg(&input)
        .arg("--output")
        .arg(&input)
        .arg("--precision")
        .arg("2")
        .output()
        .unwrap();
    assert!(result.status.success());
    assert!(
        fs::read_to_string(&input)
            .unwrap()
            .contains("viewBox=\"0 0 10.12 10\"")
    );
    assert_eq!(fs::read_dir(temporary.path()).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn transform_keeps_output_symlink_and_target_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let temporary = tempfile::tempdir().unwrap();
    let input = temporary.path().join("input.svg");
    let target = temporary.path().join("target.svg");
    let output = temporary.path().join("alias.svg");
    fs::write(&input, br#"<svg viewBox="0 0 10.123 10"/>"#).unwrap();
    fs::write(&target, "old").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
    symlink(&target, &output).unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("transform")
        .arg(&input)
        .arg("--output")
        .arg(&output)
        .arg("--precision")
        .arg("2")
        .output()
        .unwrap();
    assert!(result.status.success());
    assert!(output.is_symlink());
    assert!(
        fs::read_to_string(&target)
            .unwrap()
            .contains("viewBox=\"0 0 10.12 10\"")
    );
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o644
    );
}

#[test]
fn transform_converts_between_svg_and_svgz_without_changing_the_svg() {
    let temporary = tempfile::tempdir().unwrap();
    // Spacing and a comment a rewrite would be free to normalise away.
    let svg = "<svg  xmlns=\"http://www.w3.org/2000/svg\" viewBox='0 0 10 10'>\n  <!-- kept -->\n  <path d=\"m1 1h8v8z\"/>\n</svg>\n";
    let plain = temporary.path().join("page.svg");
    let packed = temporary.path().join("page.svgz");
    let unpacked = temporary.path().join("unpacked.svg");
    fs::write(&plain, svg).unwrap();

    let run = |input: &std::path::Path, output: &std::path::Path, extra: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .arg("transform")
            .arg(input)
            .arg("--output")
            .arg(output)
            .args(extra)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };

    run(&plain, &packed, &[]);
    let packed_bytes = fs::read(&packed).unwrap();
    assert!(document_svg::svgz::is_compressed(&packed_bytes));
    assert_eq!(
        document_svg::svgz::decompress(&packed_bytes, 1 << 20).unwrap(),
        svg.as_bytes()
    );

    run(&packed, &unpacked, &[]);
    assert_eq!(fs::read_to_string(&unpacked).unwrap(), svg);

    // A transform still applies on the way through.
    let minified = temporary.path().join("minified.svg");
    run(&packed, &minified, &["--minify"]);
    let minified = fs::read_to_string(&minified).unwrap();
    assert!(!minified.contains("kept"));
    assert!(minified.contains("m1 1h8v8z"));
}

#[test]
fn transform_rejects_svgz_that_does_not_hold_svg() {
    let temporary = tempfile::tempdir().unwrap();
    let input = temporary.path().join("page.svgz");
    let output = temporary.path().join("page.svg");
    fs::write(
        &input,
        document_svg::svgz::compress(b"not an svg document").unwrap(),
    )
    .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("transform")
        .arg(&input)
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!output.exists());
}
