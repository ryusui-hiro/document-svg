use std::fs;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;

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

#[test]
fn stacks_tolerances_and_keeps_every_operand_of_a_fraction() {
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
    let drawn = texts(&svg);
    for expected in [
        "DIA 10 ",
        "+0.05",
        "-0.01",
        " mm",
        "Tube 1/2 in",
        "Tube 3/8 in",
        "Mixed 11 1/2 in",
        "Escaped (甲/乙)/丙;丁 end",
        "Tol ±0.05",
        r"Broken \S+0.12^-0.01 tail label",
        r"Before \S1/2 after  next",
        r"Literal \S1/2; remains literal",
    ] {
        assert!(
            drawn.iter().any(|text| text == expected),
            "missing {expected:?} in {drawn:?}"
        );
    }
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    // The upper tolerance stands above the lower one, both at one place.
    let place = |label: &str| {
        let element = svg
            .split("<text ")
            .find(|element| element.contains(&format!(">{label}<")))
            .unwrap();
        let number = |name: &str| {
            let value = element.split_once(&format!("{name}=\"")).unwrap().1;
            value.split('"').next().unwrap().parse::<f64>().unwrap()
        };
        (number("x"), number("y"))
    };
    let (upper, lower) = (place("+0.05"), place("-0.01"));
    assert!((upper.0 - lower.0).abs() < 1e-6 && upper.1 < lower.1 - 1.0);
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("malformed text stack"))
    );
}
