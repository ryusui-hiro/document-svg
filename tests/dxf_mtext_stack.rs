use std::fs;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;

#[test]
fn preserves_dxf_stack_operands_and_warns_about_inline_layout() {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("stack.dxf");
    let output = temporary.path().join("output");
    let mut drawing = String::from("0\nSECTION\n2\nENTITIES\n");
    for (index, label) in [
        r"DIA 10 {\H0.7x;\S+0.05^-0.01;} mm",
        r"Tube \S1/2; in",
        r"Tube \S3#8; in",
        r"Mixed 11\S1/2; in",
        r"Escaped \S甲\/乙#丙\;丁; end",
        r"Tol %%p0.05",
        r"Broken \S+0.12^-0.01 tail label",
        r"Before {\S1/2} after \C1; next",
        r"Literal \\S1/2; remains literal",
    ]
    .into_iter()
    .enumerate()
    {
        drawing.push_str(&format!(
            "0\nMTEXT\n10\n10\n20\n{}\n40\n2\n1\n{label}\n",
            index * 6
        ));
    }
    drawing.push_str("0\nENDSEC\n0\nEOF\n");
    fs::write(&input, drawing).unwrap();

    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let svg = fs::read_to_string(output.join("page-0001.svg")).unwrap();
    for expected in [
        "DIA 10 (upper +0.05; lower -0.01) mm",
        "Tube 1/2 in",
        "Tube 3/8 in",
        "Mixed 11(1/2) in",
        "Escaped (甲/乙)/丙;丁 end",
        "Tol ±0.05",
        r"Broken \S+0.12^-0.01 tail label",
        r"Before \S1/2 after  next",
        r"Literal \S1/2; remains literal",
    ] {
        assert!(svg.contains(expected), "missing {expected:?} in {svg}");
    }
    assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("original vertical layout"))
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("malformed text stack"))
    );
}
