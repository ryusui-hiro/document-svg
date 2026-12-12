//! SXF (P21) dimensions, leaders, Japanese annotations, symbols, line types
//! and widths, checked by value and position, not by the SVG opening. The
//! comparison sheet (`docs/sxf-fidelity.json`, `docs/SXF_FIDELITY.md`) names
//! these tests; `the_fidelity_sheet_points_at_fixtures_and_tests_that_exist`
//! keeps it honest.
use std::fs;
use std::path::Path;
use std::process::Command;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn fixture(name: &str) -> String {
    fs::read_to_string(Path::new(ROOT).join("tests/fixtures/sxf").join(name)).unwrap()
}

struct Converted {
    manifest: serde_json::Value,
    svg: String,
}

fn convert(contents: &str, output: &str) -> Converted {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::write(root.join("drawing.p21"), contents).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["drawing.p21", "--output", output, "--json"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Converted {
        manifest: serde_json::from_slice(
            &fs::read(root.join(output).join("conversion.json")).unwrap(),
        )
        .unwrap(),
        svg: fs::read_to_string(root.join(output).join("page-0001.svg")).unwrap(),
    }
}

fn report(converted: &Converted) -> &serde_json::Value {
    &converted.manifest["pages"][0]["source_report"]
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// `(source id, role, text)` of every `<text>` whose role is one of
/// `roles`, read from the SVG alone.
fn svg_texts(svg: &str, roles: &[&str]) -> Vec<(String, String, String)> {
    let mut found = Vec::new();
    for chunk in svg.split("<text ").skip(1) {
        let (head, rest) = chunk.split_once('>').unwrap();
        let attribute = |name: &str| {
            head.split(&format!(" {name}=\""))
                .nth(1)
                .and_then(|value| value.split('"').next())
                .unwrap_or("")
                .to_string()
        };
        let role = attribute("data-semantic-role");
        if !roles.contains(&role.as_str()) {
            continue;
        }
        let body = rest.split("</text>").next().unwrap();
        let mut text = String::new();
        for piece in body.split('<') {
            if let Some((_, content)) = piece.split_once('>') {
                text.push_str(content);
            }
        }
        found.push((attribute("data-source-id"), role, unescape(&text)));
    }
    found
}

const CALLOUT_TEXT: &[&str] = &["sxf:dimension-text", "sxf:leader-text", "sxf:callout-text"];

fn callout<'a>(
    report: &'a serde_json::Value,
    id: &str,
    placement: &[&str],
) -> &'a serde_json::Value {
    report["callouts"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id && item["placement"] == serde_json::json!(placement))
        .unwrap_or_else(|| panic!("no callout {id} at {placement:?}: {}", report["callouts"]))
}

#[test]
fn dimension_values_units_and_tolerances_are_read_from_the_drawn_text() {
    let converted = convert(&fixture("dimensions.p21"), "out");
    let report = report(&converted);
    let horizontal = callout(report, "#210", &["#303"]);
    assert_eq!(horizontal["drawn"], true);
    assert_eq!(horizontal["entity"], "LINEAR_DIMENSION");
    assert_eq!(horizontal["texts"], serde_json::json!(["12,500"]));
    assert_eq!(
        horizontal["value"],
        serde_json::json!({"number": 12500.0, "decimals": 0})
    );
    assert_eq!(horizontal["dimension_line"]["length_mm"], 12500.0);
    assert_eq!(horizontal["check"], "agrees");
    assert_eq!(horizontal["curves"], 3);
    assert_eq!(horizontal["terminators"]["drawn_approximate"], 2);

    let tolerance = callout(report, "#260", &["#303"]);
    assert_eq!(
        tolerance["texts"],
        serde_json::json!(["2500", "+0.5", "-0.2"])
    );
    assert_eq!(tolerance["value"]["upper_tolerance"], 0.5);
    assert_eq!(tolerance["value"]["lower_tolerance"], -0.2);
    assert_eq!(tolerance["check"], "agrees");

    let diameter = callout(report, "#284", &["#303"]);
    assert_eq!(diameter["entity"], "DIAMETER_DIMENSION");
    assert_eq!(diameter["value"]["prefix"], "φ");
    assert_eq!(diameter["value"]["number"], 1200.0);
    assert_eq!(diameter["check"], "agrees");
    // No unit is written, so none is reported: the value is not assumed
    // to be millimetres, only compared as such.
    assert!(diameter["value"].get("unit").is_none());

    // 3,200 written on a 3000 mm line: drawn as written, reported, warned.
    let wrong = callout(report, "#250", &["#303"]);
    assert_eq!(wrong["check"], "differs");
    let warnings = converted.manifest["pages"][0]["warnings"].to_string();
    assert!(
        warnings.contains(
            r##"dimension #250 \"3,200\" reads 3200 mm but its dimension line is 3000 mm long"##
        ),
        "{warnings}"
    );
    assert!(
        svg_texts(&converted.svg, CALLOUT_TEXT)
            .iter()
            .any(|(id, _, text)| id == "#253" && text == "3,200")
    );

    // In a subfigure drawn at scale 2 the value is compared in the
    // subfigure's own millimetres, not on paper.
    for placement in ["#359", "#364"] {
        let local = callout(report, "#340", &[placement]);
        assert_eq!(local["dimension_line"]["length_mm"], 20.0);
        assert_eq!(local["check"], "agrees");
    }
}

#[test]
fn the_text_drawn_in_the_svg_is_the_text_the_report_says_was_drawn() {
    let converted = convert(&fixture("dimensions.p21"), "out");
    let report = report(&converted);
    // From the report: every drawn callout's texts, by placement.
    let mut reported: Vec<String> = report["callouts"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["drawn"] == true)
        .flat_map(|item| item["texts"].as_array().unwrap().clone())
        .map(|text| text.as_str().unwrap().to_string())
        .collect();
    // From the SVG alone.
    let mut extracted: Vec<String> = svg_texts(&converted.svg, CALLOUT_TEXT)
        .into_iter()
        .map(|(_, _, text)| text)
        .collect();
    reported.sort();
    extracted.sort();
    assert_eq!(reported, extracted);
    assert_eq!(extracted.len(), 12);
    // And each SVG text sits where the report puts it.
    let texts = report["texts"].as_array().unwrap();
    let rotated = texts.iter().find(|t| t["text"] == "5000").unwrap();
    assert_eq!(rotated["rotation_degrees"], 90.0);
    assert_eq!(
        (rotated["x_mm"].clone(), rotated["y_mm"].clone()),
        (89.0.into(), 125.0.into())
    );
    // (89, 125) mm on a 297 mm page, turned a quarter turn.
    assert!(
        converted
            .svg
            .contains(r##"transform="matrix(0 -1 1 0 252.28346 487.55906)" data-source-id="#243" data-semantic-role="sxf:dimension-text""##),
        "{}",
        converted.svg
    );
    // The shared text has two owners: not drawn, not in the report.
    assert!(!converted.svg.contains("SHARED-999"));
    assert!(!report.to_string().contains("SHARED-999"));
    for id in ["#500", "#501"] {
        let item = callout(report, id, &[]);
        assert_eq!(item["drawn"], false);
        assert_eq!(item["reason"], "text occurrence #502 belongs to 2 callouts");
    }
    assert_eq!(
        report["unsupported"],
        serde_json::json!([{"entity": "DRAUGHTING_CALLOUT", "count": 2, "sheet": "#650"}])
    );
    assert_eq!(report["partial"], true);
}

#[test]
fn japanese_annotations_and_symbols_keep_their_characters_size_and_turn() {
    let converted = convert(&fixture("dimensions.p21"), "out");
    let report = report(&converted);
    let texts = svg_texts(&converted.svg, &["sxf:leader-text"]);
    assert_eq!(
        texts
            .iter()
            .filter(|(_, _, t)| t == "ひび割れ 幅0.2mm")
            .count(),
        2
    );
    assert!(texts.iter().any(|(_, _, t)| t == "注1 ±5 ∠45° □100"));
    let leader: Vec<&serde_json::Value> = report["texts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["text"] == "ひび割れ 幅0.2mm")
        .collect();
    // Scale 2, turned 30 degrees: 2.5 mm text is 5 mm high and turned.
    assert_eq!(leader[0]["height_mm"], 5.0);
    assert_eq!(leader[0]["rotation_degrees"], 30.0);
    assert_eq!(leader[0]["callout"], "#320");
    assert_eq!(leader[1]["height_mm"], 2.5);
    assert_eq!(leader[1]["rotation_degrees"], 0.0);
    // Leader at scale 1 from (250, 60): the dot sits on (260, 62) mm.
    let dot = "M737.7165 666.1417A0.7087 0.7087 0 1 0 736.2992 666.1417";
    assert!(converted.svg.contains(dot), "{}", converted.svg);
    for placement in ["#359", "#364"] {
        let item = callout(report, "#320", &[placement]);
        assert_eq!(item["kind"], "leader");
        assert!(item.get("check").is_none());
        assert_eq!(item["terminators"]["drawn_approximate"], 1);
    }
}

#[test]
fn dimension_and_leader_lines_and_terminators_are_drawn_where_the_file_puts_them() {
    let converted = convert(&fixture("dimensions.p21"), "out");
    let svg = &converted.svg;
    // 1:100 view from (100, 100) mm: (0,-1000)-(12500,-1000) model mm is
    // (100, 90)-(225, 90) mm on paper.
    assert!(svg.contains(r##"d="M283.4646 586.7717L637.7953 586.7717" fill="none" stroke="#000000" stroke-width="0.3685" data-source-id="#211" data-semantic-role="sxf:dimension-curve""##), "{svg}");
    // Arrow tips on the line ends, pointing out at the projection lines;
    // 250 model mm long is 2.5 mm, a third of that wide.
    assert!(
        svg.contains(
            r##"d="M290.5512 587.9528L283.4646 586.7717L290.5512 585.5906Z" fill="#000000""##
        ),
        "{svg}"
    );
    assert!(
        svg.contains(r##"d="M630.7087 585.5906L637.7953 586.7717L630.7087 587.9528Z""##),
        "{svg}"
    );
    assert_eq!(
        svg.matches(r##"data-semantic-role="sxf:projection-curve""##)
            .count(),
        2
    );
    assert_eq!(
        svg.matches(r##"data-semantic-role="sxf:leader-curve""##)
            .count(),
        3
    );
    assert_eq!(
        svg.matches(r##"data-semantic-role="sxf:terminator""##)
            .count(),
        4
    );
    let report = report(&converted);
    assert_eq!(report["drawn"]["terminators"], 4);
    let notes = report["notes"].to_string();
    assert!(notes.contains("terminator symbols"), "{notes}");
}

#[test]
fn line_types_and_widths_are_drawn_at_their_paper_sizes() {
    let converted = convert(&fixture("dimensions.p21"), "out");
    let svg = &converted.svg;
    // 0.25 mm dashed (3/1 mm), 0.7 mm red long dashed dotted (6/1/0.5/1),
    // 0.5 mm user pattern 4/2 mm, in points.
    assert!(svg.contains(r##"stroke="#000000" stroke-width="0.70866" stroke-dasharray="8.50394 2.83465" data-source-id="#413""##), "{svg}");
    assert!(svg.contains(r##"stroke="#FF0000" stroke-width="1.98425" stroke-dasharray="17.00787 2.83465 1.41732 2.83465" data-source-id="#417""##), "{svg}");
    assert!(
        svg.contains(
            r##"stroke-width="1.41732" stroke-dasharray="11.33858 5.66929" data-source-id="#421""##
        ),
        "{svg}"
    );
    let notes = report(&converted)["notes"].to_string();
    assert!(!notes.contains("is not known"), "{notes}");
    assert!(notes.contains("fixed dash lengths"), "{notes}");
}

#[test]
fn hidden_dimensions_are_counted_not_drawn_and_output_is_deterministic() {
    let input = fixture("dimensions.p21").replace(
        "#650=DRAWING_SHEET_REVISION",
        "#602=INVISIBILITY((#600));\n#650=DRAWING_SHEET_REVISION",
    );
    let hidden = convert(&input, "out");
    let report = report(&hidden);
    // Six dimension placements on the hidden layer: #210, #240, #250,
    // #260, #284 in the view and #340 in both subfigure placements.
    assert_eq!(report["hidden_elements"], 7);
    assert!(svg_texts(&hidden.svg, &["sxf:dimension-text"]).is_empty());
    assert_eq!(svg_texts(&hidden.svg, &["sxf:leader-text"]).len(), 3);

    let first = convert(&fixture("dimensions.p21"), "one");
    let second = convert(&fixture("dimensions.p21"), "two");
    assert_eq!(first.svg, second.svg);
    assert_eq!(first.manifest["pages"], second.manifest["pages"]);
}

#[test]
fn the_fidelity_sheet_points_at_fixtures_and_tests_that_exist() {
    let sheet: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(Path::new(ROOT).join("docs/sxf-fidelity.json")).unwrap(),
    )
    .unwrap();
    let markdown = fs::read_to_string(Path::new(ROOT).join("docs/SXF_FIDELITY.md")).unwrap();
    let mut sources = String::new();
    for directory in [
        "tests",
        "src/cad/sxf",
        "src/cad/sxf/drawing",
        "src/cad/sxf/sfc",
    ] {
        for entry in fs::read_dir(Path::new(ROOT).join(directory)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "rs") {
                sources.push_str(&fs::read_to_string(path).unwrap());
            }
        }
    }
    let rows = sheet["features"].as_array().unwrap();
    assert!(rows.len() >= 30);
    let mut ids = std::collections::HashSet::new();
    for row in rows {
        let id = row["id"].as_str().unwrap();
        assert!(ids.insert(id), "duplicate {id}");
        assert!(
            matches!(
                row["status"].as_str().unwrap(),
                "exact" | "approximate" | "unsupported"
            ),
            "{row}"
        );
        assert!(!row["reason"].as_str().unwrap().is_empty(), "{row}");
        assert!(
            markdown.contains(&format!("`{id}`")),
            "{id} is not in SXF_FIDELITY.md"
        );
        for fixture in row["fixtures"].as_array().unwrap() {
            let path = Path::new(ROOT).join(fixture.as_str().unwrap());
            assert!(path.exists(), "{id}: {} does not exist", path.display());
        }
        let tests = row["tests"].as_array().unwrap();
        assert!(!tests.is_empty(), "{id} names no test");
        for test in tests {
            let name = test.as_str().unwrap();
            assert!(
                sources.contains(&format!("fn {name}(")),
                "{id}: no test {name}"
            );
        }
    }
}

#[test]
fn what_cannot_be_drawn_whole_is_reported_not_dropped() {
    let base = fixture("dimensions.p21");
    let notes = |converted: &Converted| report(converted)["notes"].to_string();
    let plain = convert(&base, "out");
    assert!(notes(&plain).contains(r##"text font \"ISO 3098\" is drawn with a substitute font"##));

    // A terminator this reader has no shape for: the leader is still drawn,
    // the terminator is counted.
    let other = convert(&base.replace("'filled dot'", "'integral symbol'"), "out");
    let report_other = report(&other);
    for placement in ["#359", "#364"] {
        let item = callout(report_other, "#320", &[placement]);
        assert_eq!(item["drawn"], true);
        assert_eq!(item["terminators"]["not_drawn"], 1);
    }
    assert!(
        report_other["unsupported"].to_string().contains(
            r##"{"count":2,"entity":"terminator symbol \"integral symbol\"","sheet":"#650"}"##
        ),
        "{}",
        report_other["unsupported"]
    );
    assert_eq!(svg_texts(&other.svg, &["sxf:leader-text"]).len(), 3);

    // A datum callout: not drawn, said why, counted.
    let datum = convert(
        &base.replace(
            "#400=(DRAUGHTING_CALLOUT((#401,#403))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()LEADER_DIRECTED_CALLOUT()",
            "#400=(DATUM_FEATURE_CALLOUT()DRAUGHTING_CALLOUT((#401,#403))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()",
        ),
        "out",
    );
    let item = callout(report(&datum), "#400", &[]);
    assert_eq!(item["drawn"], false);
    assert_eq!(
        item["reason"],
        "DATUM_FEATURE_CALLOUT frames and datum symbols are not drawn"
    );
    assert!(!datum.svg.contains("注1"));
    assert_eq!(report(&datum)["unsupported"][0]["count"], 3);

    // White, slant: drawn with a stated approximation.
    let styled = convert(
        &base.replace("COLOUR('red')", "COLOUR('white')").replace(
            "(BOX_HEIGHT(350.))",
            "(BOX_HEIGHT(350.),BOX_SLANT_ANGLE(15.))",
        ),
        "out",
    );
    let styled_notes = notes(&styled);
    assert!(
        styled_notes.contains("'white' is drawn black"),
        "{styled_notes}"
    );
    assert!(
        styled_notes.contains("BOX_SLANT_ANGLE is not drawn"),
        "{styled_notes}"
    );
}
