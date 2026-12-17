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

/// Add AP202 value partners to our own single-owner examples. The drawing
/// should be identical whether the value precedes or follows the dimension.
fn primary_fixture() -> String {
    fixture("dimensions.p21")
        .replace("#204,#210,#240", "#204,#710,#210,#240,#720")
        .replace("#313,#320,#340", "#313,#320,#740,#340")
        .replace("#284,#340", "#284,#340,#710,#720,#740")
        .replace("#227=ANNOTATION_TEXT_OCCURRENCE('',(#50),#228);",
            "#227=(ANNOTATION_OCCURRENCE()ANNOTATION_TEXT_OCCURRENCE()DRAUGHTING_ANNOTATION_OCCURRENCE()GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM('dimension value')STYLED_ITEM((#50),#228));")
        .replace("#243=ANNOTATION_TEXT_OCCURRENCE(''", "#243=ANNOTATION_TEXT_OCCURRENCE('dimension value'")
        .replace("#343=ANNOTATION_TEXT_OCCURRENCE(''", "#343=ANNOTATION_TEXT_OCCURRENCE('dimension value'")
        .replace("#650=DRAWING_SHEET_REVISION", "\
#710=(DRAUGHTING_CALLOUT((#227))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM('')STRUCTURED_DIMENSION_CALLOUT());\n\
#711=DIMENSION_CALLOUT_RELATIONSHIP('primary',' ',#210,#710);\n\
#720=(DRAUGHTING_CALLOUT((#243))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM('')STRUCTURED_DIMENSION_CALLOUT());\n\
#721=DIMENSION_CALLOUT_RELATIONSHIP('primary',' ',#240,#720);\n\
#740=(DRAUGHTING_CALLOUT((#343))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM('')STRUCTURED_DIMENSION_CALLOUT());\n\
#741=DIMENSION_CALLOUT_RELATIONSHIP('primary',' ',#340,#740);\n\
#650=DRAWING_SHEET_REVISION")
}

#[test]
fn primary_pairs_draw_the_same_lines_labels_and_terminators_once_per_placement() {
    let control = convert(&fixture("dimensions.p21"), "control");
    let paired = convert(&primary_fixture(), "paired");
    assert_eq!(control.svg, paired.svg);
    let page = report(&paired);
    assert_eq!(page["drawn"], report(&control)["drawn"]);
    assert_eq!(page["unsupported"], report(&control)["unsupported"]);
    let items = page["callouts"]["items"].as_array().unwrap();
    assert_eq!(
        items
            .iter()
            .filter(|item| item.get("primary").is_some())
            .count(),
        4
    );
    let plan = callout(page, "#210", &["#303"]);
    assert_eq!(
        plan["primary"],
        serde_json::json!({"relationship":"#711","structured_callout":"#710"})
    );
    assert_eq!(plan["curves"], 3);
    assert_eq!(plan["terminators"]["drawn_approximate"], 2);
    assert_eq!(plan["texts"], serde_json::json!(["12,500"]));
    assert_eq!(plan["dimension_line"]["length_mm"], 12500.0);
    assert_eq!(plan["check"], "agrees");
    // Use the normal SXF trimmed line too, not just the simple POLYLINE
    // fallback. No span check is claimed for this representation.
    // The POLYLINE renderer can infer the tip direction from the
    // nearest end; trimmed lines use the explicit symbol target axis.
    let trimmed = convert(&primary_fixture()
        .replace("#220=AXIS2_PLACEMENT_2D('',#230,#21);",
            "#714=DIRECTION('',(-1.,0.));\n#220=AXIS2_PLACEMENT_2D('',#230,#714);")
        .replace("#212=POLYLINE('',(#230,#231));",
        "#712=VECTOR('',#21,1.);\n#713=LINE('',#230,#712);\n#212=TRIMMED_CURVE('',#713,(#230),(#231),.T.,.CARTESIAN.);"), "trim");
    assert_eq!(trimmed.svg, control.svg);
    assert!(
        callout(report(&trimmed), "#210", &["#303"])["check"]
            .as_str()
            .unwrap()
            .starts_with("not compared:")
    );
    let labels = page["texts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["callout"] == "#340")
        .collect::<Vec<_>>();
    assert_eq!(labels.len(), 2);
    for (i, placement, x, y, height, turn) in [
        (0, "#359", 269.8205, 205.6699, 5.0, 30.0),
        (1, "#364", 260.0, 57.5, 2.5, 0.0),
    ] {
        let local = callout(page, "#340", &[placement]);
        assert_eq!(local["primary"]["structured_callout"], "#740");
        assert_eq!(local["dimension_line"]["length_mm"], 20.0);
        assert_eq!(labels[i]["x_mm"], x);
        assert_eq!(labels[i]["y_mm"], y);
        assert_eq!(labels[i]["height_mm"], height);
        assert_eq!(labels[i]["rotation_degrees"], turn);
        let links = page["callout_text_references"]["references"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["occurrence"] == "#343" && r["placement"][0] == placement)
            .unwrap();
        assert_eq!(links["callouts"][0]["id"], "#740");
        assert_eq!(links["callouts"][1]["id"], "#340");
    }
    // The other unlinked, shared occurrence in the same file stays ambiguous.
    assert!(!paired.svg.contains("SHARED-999"));
    let same = convert(&primary_fixture().replace("'12,500'", "'5000'"), "same");
    let ids: Vec<_> = svg_texts(&same.svg, CALLOUT_TEXT)
        .into_iter()
        .filter(|(_, _, s)| s == "5000")
        .map(|(id, _, _)| id)
        .collect();
    assert_eq!(ids, ["#227", "#243"]);
}

#[test]
fn angular_primary_keeps_the_arc_and_displayed_angle_without_a_length_check() {
    let input = primary_fixture()
        .replace("#240=(DIMENSION_CURVE_DIRECTED_CALLOUT()", "#240=(ANGULAR_DIMENSION()DIMENSION_CURVE_DIRECTED_CALLOUT()")
        .replace("#241,#243))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()LINEAR_DIMENSION()", "#241,#243))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()")
        .replace("#242=POLYLINE('',(#244,#245));", "#242=TRIMMED_CURVE('',#282,(PARAMETER_VALUE(0.)),(PARAMETER_VALUE(90.)),.T.,.PARAMETER.);")
        .replace("'5000'", r"'90\X2\00B0\X0\'");
    let angle = convert(&input, "angle");
    let item = callout(report(&angle), "#240", &["#303"]);
    assert_eq!(item["entity"], "ANGULAR_DIMENSION");
    assert_eq!(item["texts"], serde_json::json!(["90°"]));
    assert!(
        item["check"]
            .as_str()
            .unwrap()
            .starts_with("not compared: ANGULAR_DIMENSION")
    );
    assert!(item.get("dimension_line").is_none() && item.get("value").is_none());
    assert_eq!(angle.svg.matches("90°").count(), 1);
    let arc = angle
        .svg
        .split("<path ")
        .skip(1)
        .map(|s| s.split('>').next().unwrap())
        .find(|p| p.contains(r##"data-source-id="#241""##))
        .unwrap();
    assert!(
        arc.contains('A') && arc.contains("sxf:dimension-curve"),
        "{arc}"
    );
}

#[test]
fn radius_primary_inside_styled_wrappers_is_not_a_line_length() {
    let input = primary_fixture()
        .replace("#421,#500,#501", "#421,#792,#793")
        .replace("#501=(DIMENSION_CURVE_DIRECTED_CALLOUT()DRAUGHTING_CALLOUT((#502))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()LINEAR_DIMENSION()",
          "#501=(DIMENSION_CURVE_DIRECTED_CALLOUT()DRAUGHTING_CALLOUT((#790,#502))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()RADIUS_DIMENSION()")
        .replace("#502=ANNOTATION_TEXT_OCCURRENCE(''", "#502=ANNOTATION_TEXT_OCCURRENCE('dimension value'")
        .replace("SHARED-999", "R25")
        .replace("#650=DRAWING_SHEET_REVISION", "\
#790=DIMENSION_CURVE('',(#38),#791);\n\
#791=POLYLINE('',(#344,#345));\n\
#792=STYLED_ITEM('',(#358),#500);\n\
#793=STYLED_ITEM('',(#358),#501);\n\
#794=DIMENSION_CALLOUT_RELATIONSHIP('primary',' ',#501,#500);\n\
#650=DRAWING_SHEET_REVISION");
    let radius = convert(&input, "radius");
    let item = callout(report(&radius), "#501", &[]);
    assert_eq!(item["primary"]["relationship"], "#794");
    assert_eq!(item["texts"], serde_json::json!(["R25"]));
    assert!(
        item["check"]
            .as_str()
            .unwrap()
            .starts_with("not compared: RADIUS_DIMENSION")
    );
    assert!(item.get("dimension_line").is_none() && item.get("value").is_none());
    assert_eq!(radius.svg.matches("R25").count(), 1);
    assert_eq!(radius.svg.matches(r##"data-source-id="#790""##).count(), 1);
    let hidden = convert(
        &input.replace("#794=", "#795=INVISIBILITY((#792));\n#794="),
        "hidden",
    );
    assert!(!hidden.svg.contains("R25"));
    assert_eq!(callout(report(&hidden), "#501", &[])["drawn"], false);
}

#[test]
fn broken_ambiguous_or_separated_primary_links_cannot_authorize_a_label_or_line() {
    let input = primary_fixture();
    for (from, to) in [
        (
            "#741=DIMENSION_CALLOUT_RELATIONSHIP('primary',' ',#340,#740);",
            "",
        ),
        ("'primary',' ',#340,#740", "'secondary',' ',#340,#740"),
        ("#340,#740);", "#740,#340);"),
        ("#340,#740);", "#340,#930);"),
        (
            "#741=",
            "#747=DIMENSION_CALLOUT_RELATIONSHIP('primary',' ',#340,#740);\n#741=",
        ),
        (
            "#741=",
            "#747=DIMENSION_CALLOUT_RELATIONSHIP('secondary',' ',#340,#930);\n#741=",
        ),
        ("#741=", "#747=DRAUGHTING_CALLOUT('',(#343));\n#741="),
        (
            "#741=",
            "#747=ANNOTATION_TEXT_OCCURRENCE('',(#52),#346);\n#741=",
        ),
        ("#741=", "#747=INVISIBILITY((#740));\n#741="),
        (
            "#740=(DRAUGHTING_CALLOUT((#343))",
            "#740=(DRAUGHTING_CALLOUT((#326))",
        ),
        (
            "#740=(DRAUGHTING_CALLOUT((#343))",
            "#740=(DRAUGHTING_CALLOUT((#343,#326))",
        ),
        (
            "#740=(DRAUGHTING_CALLOUT",
            "#740=(LINEAR_DIMENSION()DRAUGHTING_CALLOUT",
        ),
        ("#320,#740,#340", "#320,#740,#740,#340"),
        ("#320,#740,#340", "#320,#740,#340,#343"),
        ("#341,#343", "#341,#343,#343"),
        ("#341,#343", "#343"),
        (
            "#342=POLYLINE('',(#344,#345))",
            "#342=POLYLINE('',(#344,#930))",
        ),
        (
            "#342=POLYLINE('',(#344,#345))",
            "#342=TRIMMED_CURVE('',#930,(#344),(#345),.T.,.CARTESIAN.)",
        ),
        ("#284,#340,#710,#720,#740", "#284,#340,#710,#720"),
        (
            "#343=ANNOTATION_TEXT_OCCURRENCE('dimension value'",
            "#343=ANNOTATION_TEXT_OCCURRENCE('note'",
        ),
        (
            "#347=AXIS2_PLACEMENT_2D('',#348",
            "#347=AXIS2_PLACEMENT_2D('',#930",
        ),
    ] {
        let altered = input.replace(from, to);
        assert_ne!(altered, input, "{from}");
        let result = convert(&altered, "bad");
        assert!(
            !result.svg.contains(r##"data-source-id="#341""##),
            "{from} -> {to}"
        );
        for placement in ["#359", "#364"] {
            let item = callout(report(&result), "#340", &[placement]);
            assert_eq!(item["drawn"], false, "{from} -> {to}");
            assert!(item["reason"].is_string() && item.get("value").is_none());
        }
    }
    let split = input
        .replace("#320,#740,#340", "#320,#340")
        .replace("#421,#500", "#421,#740,#500");
    let result = convert(&split, "split");
    assert_eq!(callout(report(&result), "#740", &[])["drawn"], false);
    assert_eq!(callout(report(&result), "#340", &["#359"])["drawn"], false);
    assert!(!result.svg.contains(r##"data-source-id="#343""##));
}

/// The φ1200 diameter of the plan view, given the structured value partner
/// AP202 allows for every dimension subtype.
fn diameter_fixture() -> String {
    primary_fixture()
        .replace("#283,#284,#22", "#283,#760,#284,#22")
        .replace("#284,#340,#710", "#284,#760,#340,#710")
        .replace("#287=ANNOTATION_TEXT_OCCURRENCE(''", "#287=ANNOTATION_TEXT_OCCURRENCE('dimension value'")
        .replace("#650=DRAWING_SHEET_REVISION", "\
#760=(DRAUGHTING_CALLOUT((#287))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM('')STRUCTURED_DIMENSION_CALLOUT());\n\
#761=DIMENSION_CALLOUT_RELATIONSHIP('primary',' ',#284,#760);\n\
#650=DRAWING_SHEET_REVISION")
}

#[test]
fn diameter_and_arc_length_primaries_are_drawn_once_like_their_unpaired_controls() {
    let control = convert(&fixture("dimensions.p21"), "control");
    let input = diameter_fixture();
    assert!(input.contains("#283,#760,#284,#22") && input.contains("#284,#760,#340,#710"));
    let paired = convert(&input, "diameter");
    // Text, dimension line and placement are those of the same diameter
    // with a single owner: nothing is drawn twice and nothing moves.
    assert_eq!(paired.svg, control.svg);
    assert_eq!(paired.svg.matches("φ1200").count(), 1);
    assert_eq!(paired.svg.matches(r##"data-source-id="#285""##).count(), 1);
    let item = callout(report(&paired), "#284", &["#303"]);
    let plain = callout(report(&control), "#284", &["#303"]);
    assert_eq!(item["entity"], "DIAMETER_DIMENSION");
    assert_eq!(
        item["primary"],
        serde_json::json!({"relationship":"#761","structured_callout":"#760"})
    );
    assert_eq!(item["drawn"], true);
    assert_eq!(item["texts"], serde_json::json!(["φ1200"]));
    for field in ["texts", "value", "dimension_line", "check", "curves"] {
        assert_eq!(item[field], plain[field], "{field}");
    }
    // One report row for the pair; both source references stay listed.
    let rows = report(&paired)["callouts"]["items"].as_array().unwrap();
    assert!(rows.iter().all(|row| row["id"] != "#760"));
    let links = report(&paired)["callout_text_references"]["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["occurrence"] == "#287")
        .unwrap();
    let owners: Vec<_> = links["callouts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(owners, ["#760", "#284"]);

    // An arc length: the dimension line is an arc, and its span is not a
    // length to compare the value with.
    let input = primary_fixture()
        .replace("#240=(DIMENSION_CURVE_DIRECTED_CALLOUT()", "#240=(CURVE_DIMENSION()DIMENSION_CURVE_DIRECTED_CALLOUT()")
        .replace("#241,#243))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()LINEAR_DIMENSION()", "#241,#243))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()")
        .replace("#242=POLYLINE('',(#244,#245));", "#242=TRIMMED_CURVE('',#282,(PARAMETER_VALUE(0.)),(PARAMETER_VALUE(90.)),.T.,.PARAMETER.);")
        .replace("'5000'", "'942'");
    let arc = convert(&input, "arc");
    let item = callout(report(&arc), "#240", &["#303"]);
    assert_eq!(item["entity"], "CURVE_DIMENSION");
    assert_eq!(item["primary"]["relationship"], "#721");
    assert_eq!(item["texts"], serde_json::json!(["942"]));
    assert_eq!(
        item["check"],
        "not compared: CURVE_DIMENSION is not a straight length"
    );
    assert!(item.get("dimension_line").is_none());
    assert_eq!(
        svg_texts(&arc.svg, CALLOUT_TEXT)
            .iter()
            .filter(|(_, _, s)| s == "942")
            .count(),
        1
    );
    let line = arc
        .svg
        .split("<path ")
        .skip(1)
        .map(|s| s.split('>').next().unwrap())
        .filter(|p| p.contains(r##"data-source-id="#241""##))
        .collect::<Vec<_>>();
    assert_eq!(line.len(), 1);
    assert!(line[0].contains('A') && line[0].contains("sxf:dimension-curve"));
}

#[test]
fn every_paired_dimension_kind_follows_the_scale_and_turn_of_each_subfigure_placement() {
    // The 20 mm dimension of the subfigure placed at scale 2 turned 30
    // degrees and at scale 1, as each SXF dimension kind in turn.
    let control = convert(&fixture("dimensions.p21"), "control");
    let from = "#340=(DIMENSION_CURVE_DIRECTED_CALLOUT()DRAUGHTING_CALLOUT((#341,#343))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()LINEAR_DIMENSION()REPRESENTATION_ITEM(''));";
    for (kind, record, check) in [
        (
            "ANGULAR_DIMENSION",
            "#340=(ANGULAR_DIMENSION()DIMENSION_CURVE_DIRECTED_CALLOUT()DRAUGHTING_CALLOUT((#341,#343))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM(''));",
            "not compared: ANGULAR_DIMENSION does not measure the line span",
        ),
        (
            "RADIUS_DIMENSION",
            "#340=(DIMENSION_CURVE_DIRECTED_CALLOUT()DRAUGHTING_CALLOUT((#341,#343))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()RADIUS_DIMENSION()REPRESENTATION_ITEM(''));",
            "not compared: RADIUS_DIMENSION does not measure the line span",
        ),
        (
            "DIAMETER_DIMENSION",
            "#340=(DIAMETER_DIMENSION()DIMENSION_CURVE_DIRECTED_CALLOUT()DRAUGHTING_CALLOUT((#341,#343))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM(''));",
            "agrees",
        ),
        (
            "CURVE_DIMENSION",
            "#340=(CURVE_DIMENSION()DIMENSION_CURVE_DIRECTED_CALLOUT()DRAUGHTING_CALLOUT((#341,#343))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM(''));",
            "not compared: CURVE_DIMENSION is not a straight length",
        ),
    ] {
        let input = primary_fixture().replace(from, record);
        assert!(input.contains(record), "{kind}");
        let result = convert(&input, "kind");
        // The same label, line, position, turn and scale as the linear
        // dimension with one owner, once per placement.
        assert_eq!(result.svg, control.svg, "{kind}");
        assert_eq!(result.svg.matches(r##"data-source-id="#341""##).count(), 2);
        let page = report(&result);
        let labels = page["texts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["callout"] == "#340")
            .collect::<Vec<_>>();
        assert_eq!(labels.len(), 2, "{kind}");
        for (i, placement, x, y, height, turn) in [
            (0, "#359", 269.8205, 205.6699, 5.0, 30.0),
            (1, "#364", 260.0, 57.5, 2.5, 0.0),
        ] {
            let item = callout(page, "#340", &[placement]);
            assert_eq!(item["entity"], kind);
            assert_eq!(item["drawn"], true, "{kind}");
            assert_eq!(item["primary"]["relationship"], "#741");
            assert_eq!(item["primary"]["structured_callout"], "#740");
            assert_eq!(item["texts"], serde_json::json!(["20"]));
            assert_eq!(item["curves"], 1);
            assert_eq!(item["check"], check, "{kind}");
            if matches!(kind, "ANGULAR_DIMENSION" | "RADIUS_DIMENSION") {
                // The displayed angle or radius is not read as a length.
                assert!(item.get("value").is_none() && item.get("dimension_line").is_none());
            }
            assert_eq!(labels[i]["x_mm"], x);
            assert_eq!(labels[i]["y_mm"], y);
            assert_eq!(labels[i]["height_mm"], height);
            assert_eq!(labels[i]["rotation_degrees"], turn);
        }
    }
}

#[test]
fn a_shared_text_without_a_provable_pair_stays_undrawn_for_diameter_and_other_kinds() {
    let input = diameter_fixture();
    let structured = "#760=(DRAUGHTING_CALLOUT((#287))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM('')STRUCTURED_DIMENSION_CALLOUT());";
    let radius = "#760=(DIMENSION_CURVE_DIRECTED_CALLOUT()DRAUGHTING_CALLOUT((#287))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()RADIUS_DIMENSION()REPRESENTATION_ITEM(''));";
    let link = "#761=DIMENSION_CALLOUT_RELATIONSHIP('primary',' ',#284,#760);";
    for (name, altered, reason) in [
        (
            "two independent dimensions that only share the text",
            input.replace(structured, radius).replace(link, ""),
            "text occurrence #287 belongs to 2 callouts",
        ),
        (
            "a relationship between two graphical dimensions",
            input.replace(structured, radius),
            "no unambiguous primary dimension and structured value in this placement",
        ),
        (
            "a structured value without its relationship",
            input.replace(link, ""),
            "text occurrence #287 belongs to 2 callouts",
        ),
        (
            "a diameter with a projection line, which the kind does not have",
            input
                .replace("((#285,#287))", "((#285,#762,#287))")
                .replace(link, &format!("{link}\n#762=PROJECTION_CURVE('',(#38),#286);")),
            "no unambiguous primary dimension and structured value in this placement",
        ),
        (
            "an ordinate dimension, which SXF does not pair",
            input.replace(
                "#284=(DIAMETER_DIMENSION()DIMENSION_CURVE_DIRECTED_CALLOUT()DRAUGHTING_CALLOUT((#285,#287))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()",
                "#284=(DIMENSION_CURVE_DIRECTED_CALLOUT()DRAUGHTING_CALLOUT((#285,#287))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()ORDINATE_DIMENSION()",
            ),
            "no unambiguous primary dimension and structured value in this placement",
        ),
        (
            "the structured value placed in another view than the diameter",
            input
                .replace("#283,#760,#284,#22", "#283,#284,#22")
                .replace("#421,#500", "#421,#760,#500"),
            "no unambiguous primary dimension and structured value in this placement",
        ),
    ] {
        assert_ne!(altered, input, "{name}");
        let result = convert(&altered, "bad");
        let page = report(&result);
        let item = callout(page, "#284", &["#303"]);
        assert_eq!(item["drawn"], false, "{name}");
        assert_eq!(item["reason"], reason, "{name}");
        assert!(item.get("value").is_none() && item.get("texts").is_none());
        assert!(!result.svg.contains("φ1200"), "{name}");
        assert!(
            !result.svg.contains(r##"data-source-id="#285""##),
            "{name}"
        );
        assert_eq!(page["partial"], true, "{name}");
        // The other pairs of the sheet are still drawn.
        assert_eq!(callout(page, "#210", &["#303"])["drawn"], true, "{name}");
    }
}

/// A path drawn for one of `roles`, read from the SVG alone: source id,
/// role, stroke width and the numbers of its `d`, in page points.
struct SvgPath {
    source: String,
    role: String,
    stroke_width: String,
    numbers: Vec<f64>,
}

fn svg_paths(svg: &str, roles: &[&str]) -> Vec<SvgPath> {
    let mut found = Vec::new();
    for chunk in svg.split("<path ").skip(1) {
        let head = chunk.split('>').next().unwrap();
        let attribute = |name: &str| {
            head.split(&format!("{name}=\""))
                .nth(1)
                .and_then(|value| value.split('"').next())
                .unwrap_or("")
                .to_string()
        };
        let role = attribute(" data-semantic-role");
        if !roles.contains(&role.as_str()) {
            continue;
        }
        let d = attribute(" d");
        let numbers = d
            .replace(['M', 'L', 'A', 'Z'], " ")
            .split_whitespace()
            .map(|n| n.parse().unwrap())
            .collect();
        found.push(SvgPath {
            source: attribute(" data-source-id"),
            role,
            stroke_width: attribute(" stroke-width"),
            numbers,
        });
    }
    found
}

/// A point on the sheet in millimetres, y up.
type Mm = (f64, f64);

/// A4 landscape page points (y down) to sheet millimetres (y up).
fn sheet_mm(x: f64, y: f64) -> Mm {
    let mm = 25.4 / 72.0;
    (x * mm, 210.0 - y * mm)
}

fn near(a: Mm, b: Mm) -> bool {
    (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3
}

#[test]
fn predefined_terminators_keep_their_paper_size_in_scaled_turned_and_mirrored_subfigures() {
    let converted = convert(&fixture("terminators.p21"), "out");
    let page = report(&converted);
    assert_eq!(page["partial"], false, "{page}");
    let paths = svg_paths(&converted.svg, &["sxf:terminator", "sxf:dimension-curve"]);

    // Open arrows: the tip is the middle vertex. Every arrow is 3 mm long
    // and 1 mm across on paper (the symbol size of 3 sheet mm, a third of
    // it wide), whatever the subfigure scale, while the tip and direction
    // follow the placement: on the sheet, at 1:50, at 1:200, at 1:100
    // turned 90 degrees, and at 1:100 turned inside a mirroring view.
    // (source, tip, length, width, direction)
    let arrows: Vec<(String, Mm, f64, f64, Mm)> = paths
        .iter()
        .filter(|p| p.role == "sxf:terminator" && p.numbers.len() == 6)
        .map(|p| {
            let n = &p.numbers;
            let first = sheet_mm(n[0], n[1]);
            let tip = sheet_mm(n[2], n[3]);
            let last = sheet_mm(n[4], n[5]);
            let back = ((first.0 + last.0) / 2.0, (first.1 + last.1) / 2.0);
            let length = (tip.0 - back.0).hypot(tip.1 - back.1);
            let width = (first.0 - last.0).hypot(first.1 - last.1);
            let direction = ((tip.0 - back.0) / length, (tip.1 - back.1) / length);
            (p.source.clone(), tip, length, width, direction)
        })
        .collect();
    let expected_arrows = [
        ("#203", (150.0, 150.0), (-1.0, 0.0)),
        ("#207", (180.0, 150.0), (1.0, 0.0)),
        ("#103", (40.0, 150.0), (-1.0, 0.0)),
        ("#107", (80.0, 150.0), (1.0, 0.0)),
        ("#103", (40.0, 100.0), (-1.0, 0.0)),
        ("#107", (50.0, 100.0), (1.0, 0.0)),
        ("#103", (200.0, 60.0), (0.0, -1.0)),
        ("#107", (200.0, 80.0), (0.0, 1.0)),
        // Mirrored: the dimension runs down from (120, 50), so the origin
        // arrow points up and the target arrow down.
        ("#103", (120.0, 50.0), (0.0, 1.0)),
        ("#107", (120.0, 30.0), (0.0, -1.0)),
    ];
    assert_eq!(arrows.len(), expected_arrows.len(), "{}", converted.svg);
    for (source, tip, direction) in expected_arrows {
        let arrow = arrows
            .iter()
            .find(|a| a.0 == source && near(a.1, tip))
            .unwrap_or_else(|| panic!("no arrow {source} at {tip:?}: {arrows:?}"));
        assert!(
            (arrow.2 - 3.0).abs() < 1e-3,
            "{source} at {tip:?}: {arrow:?}"
        );
        assert!(
            (arrow.3 - 1.0).abs() < 1e-3,
            "{source} at {tip:?}: {arrow:?}"
        );
        assert!(near(arrow.4, direction), "{source} at {tip:?}: {arrow:?}");
    }

    // Filled dots: `M c+r y A r r 0 1 0 c-r y ...`, centred on the leader
    // start, 1 mm across (half the symbol size of 2) everywhere.
    let dots: Vec<(String, Mm, f64)> = paths
        .iter()
        .filter(|p| p.role == "sxf:terminator" && p.numbers.len() == 16)
        .map(|p| {
            let n = &p.numbers;
            let centre = sheet_mm((n[0] + n[7]) / 2.0, n[1]);
            (p.source.clone(), centre, (n[0] - n[7]) * 25.4 / 72.0)
        })
        .collect();
    let expected_dots = [
        ("#224", (150.0, 130.0)),
        ("#124", (50.0, 150.0)),
        ("#124", (42.5, 100.0)),
        ("#124", (200.0, 65.0)),
        ("#124", (120.0, 45.0)),
    ];
    assert_eq!(dots.len(), expected_dots.len(), "{}", converted.svg);
    for (source, centre) in expected_dots {
        let dot = dots
            .iter()
            .find(|d| d.0 == source && near(d.1, centre))
            .unwrap_or_else(|| panic!("no dot {source} at {centre:?}: {dots:?}"));
        assert!(
            (dot.2 - 1.0).abs() < 1e-3,
            "{source} at {centre:?}: {dot:?}"
        );
    }
    assert_eq!(page["drawn"]["terminators"], 15);

    // Line widths stay the style's 0.25 mm on every terminator.
    for path in paths.iter().filter(|p| p.role == "sxf:terminator") {
        assert_eq!(path.stroke_width, "0.70866", "{}", path.source);
    }

    // Controls: dimension lines still scale and turn with the placement,
    // and so does the dimension without terminators.
    let lines: Vec<(&str, Mm, Mm)> = paths
        .iter()
        .filter(|p| p.role == "sxf:dimension-curve")
        .map(|p| {
            let n = &p.numbers;
            (
                p.source.as_str(),
                sheet_mm(n[0], n[1]),
                sheet_mm(n[2], n[3]),
            )
        })
        .collect();
    for (source, from, to) in [
        ("#201", (150.0, 150.0), (180.0, 150.0)),
        ("#101", (40.0, 150.0), (80.0, 150.0)),
        ("#141", (40.0, 140.0), (60.0, 140.0)),
        ("#101", (40.0, 100.0), (50.0, 100.0)),
        ("#141", (40.0, 97.5), (45.0, 97.5)),
        ("#101", (200.0, 60.0), (200.0, 80.0)),
        ("#141", (205.0, 60.0), (205.0, 70.0)),
        ("#101", (120.0, 50.0), (120.0, 30.0)),
        ("#141", (125.0, 50.0), (125.0, 40.0)),
    ] {
        assert!(
            lines
                .iter()
                .any(|l| l.0 == source && near(l.1, from) && near(l.2, to)),
            "no dimension line {source} {from:?}-{to:?}: {lines:?}"
        );
    }
    assert_eq!(lines.len(), 9);

    // Values and terminator counts per placement.
    let sheet = callout(page, "#200", &[]);
    assert_eq!(sheet["texts"], serde_json::json!(["30"]));
    assert_eq!(sheet["terminators"]["drawn_approximate"], 2);
    assert!(
        sheet["check"]
            .as_str()
            .unwrap()
            .starts_with("not compared: on sheet paper")
    );
    assert_eq!(
        callout(page, "#220", &[])["terminators"]["drawn_approximate"],
        1
    );
    for placement in [
        vec!["#165"],
        vec!["#175"],
        vec!["#185"],
        vec!["#188", "#195"],
    ] {
        let dimension = callout(page, "#100", &placement);
        assert_eq!(dimension["texts"], serde_json::json!(["2000"]));
        assert_eq!(dimension["dimension_line"]["length_mm"], 2000.0);
        assert_eq!(dimension["check"], "agrees");
        assert_eq!(dimension["terminators"]["drawn_approximate"], 2);
        let leader = callout(page, "#120", &placement);
        assert_eq!(leader["terminators"]["drawn_approximate"], 1);
        let control = callout(page, "#140", &placement);
        assert_eq!(control["drawn"], true);
        assert_eq!(control["texts"], serde_json::json!(["1000"]));
        assert_eq!(control["check"], "agrees");
        assert_eq!(
            control["terminators"],
            serde_json::json!({"drawn_approximate": 0, "not_drawn": 0})
        );
    }

    // A slash is not symmetric: the mirroring view turns it over, and it
    // keeps its 3 mm paper size too (each end 1.5 mm along and across).
    let slashes = convert(
        &fixture("terminators.p21").replace("'open arrow'", "'slash'"),
        "slash",
    );
    let ends: Vec<(String, Mm, Mm)> = svg_paths(&slashes.svg, &["sxf:terminator"])
        .into_iter()
        .filter(|p| p.numbers.len() == 4)
        .map(|p| {
            let n = &p.numbers;
            (p.source, sheet_mm(n[0], n[1]), sheet_mm(n[2], n[3]))
        })
        .collect();
    assert_eq!(ends.len(), 10);
    for (source, from, to) in [
        ("#203", (151.5, 151.5), (148.5, 148.5)),
        ("#103", (198.5, 61.5), (201.5, 58.5)),
        ("#103", (118.5, 48.5), (121.5, 51.5)),
    ] {
        assert!(
            ends.iter()
                .any(|e| e.0 == source && near(e.1, from) && near(e.2, to)),
            "no slash {source} {from:?}-{to:?}: {ends:?}"
        );
    }
}

/// Use only the hand-written sheet. Keep each leader unchanged and put
/// an open arrow and a filled dot on each dimension.
fn factor_sheet() -> String {
    fixture("terminators.p21")
        .replace(
            "document-svg SXF terminator size test sheet",
            "SCADEC level2 AP202_mode",
        )
        .replace(
            "'hand-written','hand-written'",
            "'test$$3.0','hand-written'",
        )
        .replace(
            "TERMINATOR('',(#36),#104",
            "TERMINATOR('$$SXF_arw_1',(#36),#104",
        )
        .replace(
            "TERMINATOR('',(#36),#204",
            "TERMINATOR('$$SXF_arw_1',(#36),#204",
        )
        .replace(
            "TERMINATOR('',(#36),#108",
            "TERMINATOR('$$SXF_arw_2',(#36),#108",
        )
        .replace(
            "TERMINATOR('',(#36),#208",
            "TERMINATOR('$$SXF_arw_2',(#36),#208",
        )
        .replace("#106,3.,3.", "#106,0.2,0.2")
        .replace("#206,3.,3.", "#206,0.2,0.2")
        .replace("#53,#109", "#54,#109")
        .replace("#53,#209", "#54,#209")
        .replace("#112,3.,3.", "#112,0.24,0.24")
        .replace("#212,3.,3.", "#212,0.24,0.24")
}

#[test]
fn sxf_dimension_factors_scale_the_reference_shapes_not_the_placements() {
    let sheet = factor_sheet();
    let old = convert(&fixture("terminators.p21"), "old");
    for version in ["$$3.0", "$$3.1"] {
        let drawing = convert(&sheet.replace("$$3.0", version), "out");
        let page = report(&drawing);
        assert_eq!(page["partial"], false);
        assert_eq!(page["callouts"], report(&old)["callouts"]);
        let paths = svg_paths(&drawing.svg, &["sxf:terminator"]);
        assert_eq!(paths.len(), 15);
        // Direct sheet; 1:50; 1:200; turned 1:100; turned and mirrored.
        for (tip, direction, centre) in [
            ((150., 150.), (-1., 0.), (180., 150.)),
            ((40., 150.), (-1., 0.), (80., 150.)),
            ((40., 100.), (-1., 0.), (50., 100.)),
            ((200., 60.), (0., -1.), (200., 80.)),
            ((120., 50.), (0., 1.), (120., 30.)),
        ] {
            let arrow = paths
                .iter()
                .find(|p| {
                    let n = &p.numbers;
                    n.len() == 6 && near(sheet_mm(n[2], n[3]), tip)
                })
                .unwrap();
            let n = &arrow.numbers;
            let first = sheet_mm(n[0], n[1]);
            let last = sheet_mm(n[4], n[5]);
            let axis = (
                tip.0 - (first.0 + last.0) / 2.,
                tip.1 - (first.1 + last.1) / 2.,
            );
            assert!(
                near(axis, (direction.0 * 1.5, direction.1 * 1.5)),
                "{axis:?}"
            );
            assert!(((first.0 - last.0).hypot(first.1 - last.1) - 0.5).abs() < 1e-3);
            let dot = paths
                .iter()
                .find(|p| {
                    let n = &p.numbers;
                    n.len() == 16 && near(sheet_mm((n[0] + n[7]) / 2., n[1]), centre)
                })
                .unwrap();
            let n = &dot.numbers;
            assert!(((n[0] - n[7]) * 25.4 / 72. - 0.6).abs() < 1e-3);
        }
        for p in paths {
            assert_eq!(p.stroke_width, "0.70866");
            if matches!(p.source.as_str(), "#124" | "#224") {
                let n = &p.numbers;
                assert!(((n[0] - n[7]) * 25.4 / 72. - 1.0).abs() < 1e-3);
            }
        }
        let notes = page["notes"].to_string();
        assert!(notes.contains("SXF dimension terminator symbols"));
    }
}

#[test]
fn a_small_target_alone_does_not_identify_an_sxf_dimension_factor() {
    let sheet = factor_sheet();
    let legacy = convert(
        &sheet.replace("SCADEC level2 AP202_mode", "generic"),
        "legacy",
    );
    for ambiguous in [
        sheet.replace("$$3.0", ""),
        sheet.replace("test$$3.0", "SCADEC_API_Ver3.10$$bad"),
        sheet.replace("$$3.0", "$$3.0$$3.1"),
        sheet.replace("level2", "level1"),
        sheet.replace("$$SXF_arw_", "unknown_"),
        sheet
            .replace(".ORIGIN.", ".TEMP.")
            .replace(".TARGET.", ".ORIGIN.")
            .replace(".TEMP.", ".TARGET."),
        sheet.replace("PRE_DEFINED_TERMINATOR_SYMBOL", "PRE_DEFINED_SYMBOL"),
    ] {
        let drawing = convert(&ambiguous, "out");
        assert_eq!(drawing.svg, legacy.svg);
        let notes = report(&drawing)["notes"].to_string();
        assert!(!notes.contains("SXF dimension terminator symbols"));
    }
    // A terminator referring to a different dimension curve cannot
    // establish its factor through the enclosing callout.
    let wrong_line = sheet.replace("#204,#201,.ORIGIN.", "#204,#101,.ORIGIN.");
    let drawing = convert(&wrong_line, "out");
    let paths = svg_paths(&drawing.svg, &["sxf:terminator"]);
    let n = &paths.iter().find(|p| p.source == "#203").unwrap().numbers;
    assert!(((n[2] - (n[0] + n[4]) / 2.).abs() * 25.4 / 72. - 0.2).abs() < 1e-3);
}

#[test]
fn sxf_reference_shape_requires_an_unscaled_paper_frame_and_the_right_end_name() {
    let sheet = factor_sheet();
    let view = sheet.replace("#199,#198,1.", "#199,#198,0.5");
    let drawing = convert(&view, "scaled");
    // The general view's 1:2 transform still applies to its legacy 0.2 arrow.
    let paths = svg_paths(&drawing.svg, &["sxf:terminator"]);
    let n = &paths
        .iter()
        .find(|p| p.source == "#103" && near(sheet_mm(p.numbers[2], p.numbers[3]), (60., 125.)))
        .unwrap()
        .numbers;
    assert!(((n[3] - (n[1] + n[5]) / 2.).abs() * 25.4 / 72. - 0.1).abs() < 1e-3);

    // AP202 external mapping: a radius origin takes a single space.
    let radius = sheet.replace("LINEAR_DIMENSION()", "RADIUS_DIMENSION()")
        .replace("#203=DIMENSION_CURVE_TERMINATOR('$$SXF_arw_1',(#36),#204,#201,.ORIGIN.);",
                 "#203=(ANNOTATION_OCCURRENCE()ANNOTATION_SYMBOL_OCCURRENCE()DIMENSION_CURVE_TERMINATOR(.ORIGIN.)DRAUGHTING_ANNOTATION_OCCURRENCE()GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM(' ')STYLED_ITEM((#36),#204)TERMINATOR_SYMBOL(#201));")
        .replace("#201,#203,#207,#213", "#201,#203,#213");
    let drawing = convert(&radius, "radius");
    let paths = svg_paths(&drawing.svg, &["sxf:terminator"]);
    let n = &paths.iter().find(|p| p.source == "#203").unwrap().numbers;
    assert!(((n[2] - (n[0] + n[4]) / 2.).abs() * 25.4 / 72. - 1.5).abs() < 1e-3);
}

/// The axis length of the open arrow drawn for `source` whose tip is at
/// `tip`, and the diameter of the filled dot centred at `centre`, in mm.
fn arrow_and_dot(svg: &str, tip: Mm, centre: Mm) -> (f64, f64, f64) {
    let paths = svg_paths(svg, &["sxf:terminator"]);
    let arrow = paths
        .iter()
        .find(|p| p.numbers.len() == 6 && near(sheet_mm(p.numbers[2], p.numbers[3]), tip))
        .unwrap();
    let n = &arrow.numbers;
    let (first, last) = (sheet_mm(n[0], n[1]), sheet_mm(n[4], n[5]));
    let axis = (tip.0 - (first.0 + last.0) / 2.).hypot(tip.1 - (first.1 + last.1) / 2.);
    let width = (first.0 - last.0).hypot(first.1 - last.1);
    let dot = paths
        .iter()
        .find(|p| {
            let n = &p.numbers;
            n.len() == 16 && near(sheet_mm((n[0] + n[7]) / 2., n[1]), centre)
        })
        .unwrap();
    (axis, width, (dot.numbers[0] - dot.numbers[7]) * 25.4 / 72.)
}

#[test]
fn sxf_factors_reach_diameter_and_arc_length_dimensions_only_with_the_sxf_end_names() {
    let sheet = factor_sheet();
    let linear = convert(&sheet, "linear");
    let legacy = convert(
        &sheet.replace("SCADEC level2 AP202_mode", "generic"),
        "legacy",
    );
    let close = |a: f64, b: f64| (a - b).abs() < 1e-3;
    // Sheet; 1:50; 1:200; 1:100 turned; turned and mirrored.
    let places = [
        ((150., 150.), (180., 150.)),
        ((40., 150.), (80., 150.)),
        ((40., 100.), (50., 100.)),
        ((200., 60.), (200., 80.)),
        ((120., 50.), (120., 30.)),
    ];
    for kind in ["DIAMETER_DIMENSION()", "CURVE_DIMENSION()"] {
        let input = sheet.replace("LINEAR_DIMENSION()", kind);
        assert_ne!(input, sheet);
        let drawing = convert(&input, "kind");
        // Tips, centres, directions, solid 0.25 mm strokes and every other
        // path are those of the linear dimension with the same factors.
        assert_eq!(drawing.svg, linear.svg, "{kind}");
        for (tip, centre) in places {
            // Factor 0.2 on the 7.5 by 2.5 mm open arrow, 0.24 on the
            // 2.5 mm filled dot; the subfigure scales do not enter.
            let (axis, width, dot) = arrow_and_dot(&drawing.svg, tip, centre);
            assert!(
                close(axis, 1.5) && close(width, 0.5) && close(dot, 0.6),
                "{kind} {tip:?}: {axis} {width} {dot}"
            );
            // Before: the factor itself was drawn as a length in mm.
            let (axis, width, dot) = arrow_and_dot(&legacy.svg, tip, centre);
            assert!(close(axis, 0.2) && close(dot, 0.12), "{axis} {width} {dot}");
        }
        for path in svg_paths(&drawing.svg, &["sxf:terminator"]) {
            assert_eq!(path.stroke_width, "0.70866");
        }
        assert!(
            report(&drawing)["notes"]
                .to_string()
                .contains("SXF dimension terminator symbols")
        );
        // The dimension lines and values are untouched.
        assert_eq!(
            report(&drawing)["callouts"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|item| item["kind"] == "dimension")
                .map(|item| (item["texts"].clone(), item["curves"].clone()))
                .collect::<Vec<_>>(),
            report(&linear)["callouts"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|item| item["kind"] == "dimension")
                .map(|item| (item["texts"].clone(), item["curves"].clone()))
                .collect::<Vec<_>>()
        );

        // No SXF end name, the radius form of the name, or ends named
        // the other way round: the earlier approximation, unchanged.
        for unproven in [
            input.replace("$$SXF_arw_", "unknown_"),
            input
                .replace("'$$SXF_arw_1'", "' '")
                .replace("'$$SXF_arw_2'", "' '"),
            input
                .replace("$$SXF_arw_1", "$$SXF_arw_9")
                .replace("$$SXF_arw_2", "$$SXF_arw_1")
                .replace("$$SXF_arw_9", "$$SXF_arw_2"),
            input.replace("test$$3.0", "test"),
        ] {
            assert_ne!(unproven, input);
            let drawing = convert(&unproven, "unproven");
            assert_eq!(drawing.svg, legacy.svg, "{kind}");
            assert!(
                !report(&drawing)["notes"]
                    .to_string()
                    .contains("SXF dimension terminator symbols")
            );
        }
    }
    // An ordinate dimension is not an SXF dimension feature: even with the
    // names it keeps the earlier approximation.
    let ordinate = convert(
        &sheet.replace("LINEAR_DIMENSION()", "ORDINATE_DIMENSION()"),
        "ordinate",
    );
    assert_eq!(ordinate.svg, legacy.svg);
}
