//! Mechanical STEP and SXF share the ISO 10303-21 container, not a drawing model.
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const GEOMETRY: &str = "\
ENDSEC;
DATA;
#1=CARTESIAN_POINT('',(0.,0.));
#2=CARTESIAN_POINT('',(10.,0.));
#3=POLYLINE('',(#1,#2));
ENDSEC;
END-ISO-10303-21;
";

fn convert(root: &Path, name: &str, contents: &str, output: &str) -> Output {
    fs::write(root.join(name), contents).unwrap();
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args([name, "--output", output, "--json"])
        .current_dir(root)
        .output()
        .unwrap()
}

#[test]
fn ap202_drawings_do_not_produce_a_misleading_mechanical_preview() {
    let directory = tempfile::tempdir().unwrap();
    for (index, (name, header)) in [
        ("inspection.p21", "ISO-10303-21;\nHEADER;\nFILE_SCHEMA(('ASSOCIATIVE_DRAUGHTING'));\n"),
        ("inspection.stp", "ISO-10303-21; HEADER; file_schema /* comment */ ((\n'associative_draughting { 1 0 10303 202 1 1 1 }'));\n"),
    ]
    .into_iter()
    .enumerate()
    {
        let dest = format!("result-{index}");
        let output = convert(directory.path(), name, &format!("{header}{GEOMETRY}"), &dest);
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("SXF (P21) / STEP AP202"), "{error}");
        assert!(error.contains("ASSOCIATIVE_DRAUGHTING"), "{error}");
        assert!(output.stdout.is_empty());
        assert!(!directory.path().join(&dest).join("page-0001.svg").exists());
    }
}

#[test]
fn mechanical_step_and_legacy_part21_controls_still_convert() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let description = "FILE_DESCRIPTION(('Literal ''FILE_SCHEMA((''ASSOCIATIVE_DRAUGHTING''));'''),'2;1');\n/* FILE_SCHEMA(('ASSOCIATIVE_DRAUGHTING')); */\n";
    for (index, (name, schema)) in [
        ("model.p21", "CONFIG_CONTROL_DESIGN"),
        (
            "model.stp",
            "AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF",
        ),
        ("legacy.p21", "ASSOCIATIVE_DRAUGHTING_VENDOR_EXTENSION"),
    ]
    .into_iter()
    .enumerate()
    {
        let contents =
            format!("ISO-10303-21;\nHEADER;\n{description}FILE_SCHEMA(('{schema}'));\n{GEOMETRY}");
        let dest = format!("result-{index}");
        let output = convert(root, name, &contents, &dest);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(json["source_format"], "step");
        let svg = fs::read_to_string(root.join(&dest).join("page-0001.svg")).unwrap();
        assert!(svg.contains("Isometric Wireframe"));
    }
}

#[test]
fn ifc_still_uses_its_own_reader() {
    let directory = tempfile::tempdir().unwrap();
    let output = convert(
        directory.path(),
        "building.ifc",
        "ISO-10303-21;\nHEADER;\nFILE_SCHEMA(('IFC4'));\nENDSEC;\nDATA;\n#1=IFCCARTESIANPOINTLIST3D(((0.,0.,0.),(1.,0.,0.),(0.,1.,0.)),$);\n#2=IFCTRIANGULATEDFACESET(#1,$,.F.,((1,2,3)),$);\nENDSEC;\nEND-ISO-10303-21;\n",
        "ifc-output",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["source_format"], "ifc");
    assert_eq!(json["page_count"], 1);
}

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/sxf");

fn convert_fixture(root: &Path, fixture: &str, name: &str) -> (Output, serde_json::Value, String) {
    let contents = fs::read(Path::new(FIXTURES).join(fixture)).unwrap();
    fs::write(root.join(name), contents).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args([name, "--output", "out", "--json"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("out/conversion.json")).unwrap()).unwrap();
    let svg = fs::read_to_string(root.join("out/page-0001.svg")).unwrap();
    (output, manifest, svg)
}

fn close(value: &serde_json::Value, expected: f64) -> bool {
    value.as_f64().is_some_and(|v| (v - expected).abs() < 1e-3)
}

fn text<'a>(report: &'a serde_json::Value, label: &str) -> &'a serde_json::Value {
    report["texts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|text| text["text"] == label)
        .unwrap_or_else(|| panic!("no text {label:?} in {}", report["texts"]))
}

#[test]
fn an_sxf_sheet_is_drawn_at_paper_size_with_its_views_layers_and_japanese_labels() {
    let directory = tempfile::tempdir().unwrap();
    // A `.stp` name routes by FILE_SCHEMA too, not by extension.
    for name in ["sheet.p21", "sheet.stp"] {
        let root = directory.path().join(name.replace('.', "-"));
        fs::create_dir(&root).unwrap();
        let (_, manifest, svg) = convert_fixture(&root, "sheet_views.p21", name);
        assert_eq!(manifest["source_format"], "sxf");
        assert_eq!(manifest["page_count"], 1);
        let page = &manifest["pages"][0];
        // A3 landscape: 420 x 297 mm in points.
        assert!(close(&page["width_points"], 420.0 * 72.0 / 25.4));
        assert!(close(&page["height_points"], 297.0 * 72.0 / 25.4));
        let report = &page["source_report"];
        assert_eq!(report["partial"], false);
        assert_eq!(report["sheet"]["width_mm"], 420.0);
        assert_eq!(report["sheet"]["height_mm"], 297.0);
        assert_eq!(report["sheet"]["paper_unit"], "millimetre");
        assert_eq!(report["sheet"]["drawing_number"], "A-101");
        assert_eq!(report["sheet"]["name"], "平面図");

        let plan = &report["views"][0];
        assert_eq!(plan["name"], "平面図");
        assert_eq!(plan["scale_ratio"], "1:100");
        assert_eq!(plan["model_unit"], "millimetre");
        assert!(close(&plan["rotation_degrees"], 0.0));
        assert!(close(&plan["origin_mm"][0], 100.0) && close(&plan["origin_mm"][1], 100.0));
        // Model metres at 0.05: the unit and the scale each apply once.
        let detail = &report["views"][1];
        assert_eq!(detail["name"], "詳細図");
        assert_eq!(detail["model_unit"], "metre");
        assert!(close(&detail["scale"], 0.05));
        assert_eq!(detail["scale_ratio"], "1:20");
        assert!(close(&detail["rotation_degrees"], 30.0));
        assert!(close(&detail["origin_mm"][0], 300.0) && close(&detail["origin_mm"][1], 150.0));

        let x1 = text(report, "X1通り");
        assert!(close(&x1["x_mm"], 100.0) && close(&x1["y_mm"], 95.0));
        assert!(close(&x1["rotation_degrees"], 0.0) && close(&x1["height_mm"], 3.5));
        assert_eq!(x1["layer"], "文字");
        let y1 = text(report, "Y1通り");
        assert!(close(&y1["x_mm"], 95.0) && close(&y1["y_mm"], 100.0));
        assert!(close(&y1["rotation_degrees"], 90.0));
        let detail_label = text(report, "詳細");
        assert!(close(&detail_label["x_mm"], 297.5) && close(&detail_label["y_mm"], 154.3301));
        assert!(close(&detail_label["rotation_degrees"], 30.0));
        assert!(close(&detail_label["height_mm"], 2.5));
        assert!(close(&text(report, "平面図 S=1:100")["height_mm"], 7.0));

        let layers = report["layers"].as_array().unwrap();
        let layer = |name: &str| layers.iter().find(|l| l["name"] == name).unwrap();
        assert_eq!(layer("枠")["elements"], 1);
        assert_eq!(layer("通り芯")["elements"], 5);
        assert_eq!(layer("hidden")["visible"], false);
        assert_eq!(report["hidden_elements"], 1);
        assert_eq!(report["drawn"]["arcs"], 1);
        assert_eq!(report["drawn"]["circles"], 1);
        assert_eq!(report["drawn"]["texts"], 4);
        assert!(report["unsupported"].as_array().unwrap().is_empty());

        // The same facts in the SVG.
        assert!(
            svg.contains(r#"width="1190.55118pt" height="841.88976pt""#),
            "{svg}"
        );
        assert!(svg.contains(r#"data-source-format="sxf""#));
        assert!(
            svg.contains(r#"aria-label="view 平面図 1:100, rotated 0 degrees, origin 100 100 mm""#)
        );
        assert!(
            svg.contains(r#"aria-label="view 詳細図 1:20, rotated 30 degrees, origin 300 150 mm""#)
        );
        assert!(svg.contains(r#"data-semantic-role="cad:layer:通り芯""#));
        // Paper (100, 100)-(200, 100) mm, y turned down on a 297 mm page.
        assert!(
            svg.contains("M283.4646 558.4252L566.9291 558.4252"),
            "{svg}"
        );
        // The detail line ends 50 mm away at 30 degrees: (343.30, 175) mm.
        assert!(svg.contains("L973.1375 345.8268"), "{svg}");
        // A quarter arc, counter-clockwise on paper, is sweep 0 on the page.
        assert!(
            svg.contains("M340.1575 416.6929A56.6929 56.6929 0 0 0 283.4646 360"),
            "{svg}"
        );
        assert!(svg.contains(">X1通り</tspan>"));
        assert!(
            svg.contains(r#"transform="matrix(0 -1 1 0 269.29134 558.4252)""#),
            "{svg}"
        );
        assert!(
            svg.contains(r#"transform="matrix(.8660254 -.5 .5 .8660254 843.30709 404.41854)""#),
            "{svg}"
        );
        assert!(svg.contains(">詳細</tspan>"));
        // The invisible layer's line is not drawn.
        assert!(!svg.contains(r##"data-source-id="#99""##));
        assert!(!svg.contains("partial"));
    }
}

#[test]
fn unsupported_and_unresolved_sxf_items_are_counted_and_the_sheet_is_marked_partial() {
    let directory = tempfile::tempdir().unwrap();
    let (_, manifest, svg) = convert_fixture(directory.path(), "partial.p21", "partial.p21");
    let page = &manifest["pages"][0];
    let report = &page["source_report"];
    assert_eq!(report["partial"], true);
    let unsupported = report["unsupported"].as_array().unwrap();
    for entity in [
        "ELLIPSE",
        "DRAUGHTING_CALLOUT",
        "ANNOTATION_SYMBOL_OCCURRENCE",
    ] {
        let item = unsupported
            .iter()
            .find(|item| item["entity"] == entity)
            .unwrap_or_else(|| panic!("{entity} not reported: {unsupported:?}"));
        assert_eq!(item["count"], 1);
        assert_eq!(item["sheet"], "#150");
    }
    let unresolved = report["unresolved_references"].to_string();
    assert!(unresolved.contains("#999"), "{unresolved}");
    assert!(unresolved.contains("no length unit"), "{unresolved}");
    let warnings = page["warnings"].to_string();
    assert!(warnings.contains("partial preview"), "{warnings}");
    assert!(warnings.contains("ELLIPSE x1"), "{warnings}");
    // Raw Shift_JIS is not Part 21: decoded, and said so.
    assert!(warnings.contains("read as Shift_JIS"), "{warnings}");
    assert!(warnings.contains(r"unknown escape \\Q\\"), "{warnings}");
    assert!(warnings.contains("substitute font"), "{warnings}");
    assert!(text(report, r"配管 \Q\")["rotation_degrees"].is_number());
    assert_eq!(text(report, r"配管 \Q\")["font"], "external MS Gothic");
    assert!(svg.contains("(partial preview)</title>"));
    assert!(svg.contains(">配管 \\Q\\</tspan>"));
}

const SXF_HEAD: &str = "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('','',(''),(''),'','','');\nFILE_SCHEMA(('ASSOCIATIVE_DRAUGHTING'));\nENDSEC;\nDATA;\n#1=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n#2=(GEOMETRIC_REPRESENTATION_CONTEXT(2)GLOBAL_UNIT_ASSIGNED_CONTEXT((#1))REPRESENTATION_CONTEXT('',''));\n#3=(GEOMETRIC_REPRESENTATION_CONTEXT(2)REPRESENTATION_CONTEXT('',''));\n#4=CARTESIAN_POINT('',(0.,0.));\n#5=AXIS2_PLACEMENT_2D('',#4,$);\n#6=CARTESIAN_POINT('',(10.,10.));\n#7=POLYLINE('',(#4,#6));\n#8=ANNOTATION_CURVE_OCCURRENCE('',(),#7);\n#9=ELLIPSE('',#5,20.,10.);\n#10=ANNOTATION_CURVE_OCCURRENCE('',(),#9);\n#11=PLANAR_BOX('',297.,210.,#5);\n";

#[test]
fn sxf_drawings_without_a_page_a_unit_or_anything_drawable_fail_and_write_nothing() {
    let directory = tempfile::tempdir().unwrap();
    for (index, (body, reason)) in [
        // A sheet without a paper size.
        (
            "#20=DRAWING_SHEET_REVISION('',(#8),#2,'');\n",
            "no PRESENTATION_SIZE",
        ),
        // A sheet whose context gives no length unit.
        (
            "#20=DRAWING_SHEET_REVISION('',(#8),#3,'');\n#21=PRESENTATION_SIZE(#20,#11);\n",
            "paper unit",
        ),
        // Only an unsupported curve.
        (
            "#20=DRAWING_SHEET_REVISION('',(#10),#2,'');\n#21=PRESENTATION_SIZE(#20,#11);\n",
            "nothing this reader draws",
        ),
        // Only a reference to a missing view.
        (
            "#20=DRAWING_SHEET_REVISION('',(#77),#2,'');\n#21=PRESENTATION_SIZE(#20,#11);\n",
            "nothing this reader draws",
        ),
        // Not well-formed Part 21.
        (
            "#20=DRAWING_SHEET_REVISION('unterminated,(#8),#2,'');\n",
            "syntax error",
        ),
        // No sheet at all.
        ("", "no drawing sheet"),
    ]
    .into_iter()
    .enumerate()
    {
        let dest = format!("result-{index}");
        let output = convert(
            directory.path(),
            &format!("drawing-{index}.p21"),
            &format!("{SXF_HEAD}{body}ENDSEC;\nEND-ISO-10303-21;\n"),
            &dest,
        );
        assert!(!output.status.success(), "{index}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("SXF (P21) / STEP AP202"), "{error}");
        assert!(error.contains("ASSOCIATIVE_DRAUGHTING"), "{error}");
        assert!(error.contains(reason), "{index}: {error}");
        assert!(output.stdout.is_empty());
        assert!(!directory.path().join(&dest).join("page-0001.svg").exists());
    }
}

#[test]
fn an_sxf_view_that_maps_itself_is_cut_off_and_reported() {
    let directory = tempfile::tempdir().unwrap();
    let body = "#30=DRAUGHTING_MODEL('loop',(#8,#32),#2);\n#31=REPRESENTATION_MAP(#5,#30);\n#32=MAPPED_ITEM('',#31,#5);\n#20=DRAWING_SHEET_REVISION('',(#32),#2,'');\n#21=PRESENTATION_SIZE(#20,#11);\n";
    let output = convert(
        directory.path(),
        "loop.p21",
        &format!("{SXF_HEAD}{body}ENDSEC;\nEND-ISO-10303-21;\n"),
        "out",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.path().join("out/conversion.json")).unwrap())
            .unwrap();
    let report = &manifest["pages"][0]["source_report"];
    assert_eq!(report["partial"], true);
    assert_eq!(report["drawn"]["lines"], 1);
    assert!(
        report["unresolved_references"]
            .to_string()
            .contains("reference cycle through #32")
    );
}

const INVENTORY: &str = include_str!("fixtures/ap202-inventory.p21");

#[test]
fn inspect_is_explicit_and_a_sheet_with_nothing_drawable_is_not_converted() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let output = convert(root, "test.p21", INVENTORY, "out");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("inspect-p21"));
    assert!(!root.join("out/conversion.json").exists());
    assert!(!root.join("out/page-0001.svg").exists());

    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .args(["inspect-p21", "test.p21"])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap()
    };
    let output = run(&["--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let j: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(j["rendering"], "unsupported");
    assert!(j["warnings"][0].as_str().unwrap().contains("no SVG"));
    assert_eq!(j["instances"], 13);
    assert_eq!(j["components"]["SI_UNIT"], 3);
    assert_eq!(j["components"]["POLYLINE"], 1);
    assert_eq!(j["components"]["PRESENTATION_LAYER_ASSIGNMENT"], 1);
    assert!(j["components"].get("LINE").is_none());
    assert_eq!(
        j["sheets"],
        serde_json::json!([{"id":"#42","extent":[210.,297.],"unit":"mm"}])
    );
    assert_eq!(output.stdout, run(&["--json"]).stdout);
    let summary = run(&[]);
    assert!(summary.status.success());
    let text = String::from_utf8(summary.stdout).unwrap();
    assert!(text.contains("Sheet #42: 210 x 297 mm"));
    assert!(text.contains("rendering unsupported"));
    assert!(!root.join("page-0001.svg").exists());
    assert!(!root.join("conversion.json").exists());
}

#[test]
fn unknown_or_ambiguous_units_and_extents_are_not_guessed() {
    use document_svg::cad::sxf::inspect_p21;
    for change in ["#8,#404", "#8,#9,#10", "#8"] {
        let source = INVENTORY.replace("#8,#9", change);
        let report = inspect_p21(source.as_bytes()).unwrap();
        assert_eq!(report.sheets[0].unit, None);
        assert!(report.warnings.iter().any(|w| w.contains("Sheet #42")));
    }
    let metres = INVENTORY.replace("#8,#9", "#8,#10");
    assert_eq!(
        inspect_p21(metres.as_bytes()).unwrap().sheets[0].unit,
        Some("m")
    );
    for source in [
        INVENTORY.replace("#42,#12", "#42,#999"),
        INVENTORY.replace("210.", "-210."),
        INVENTORY.replace("210.", "1E999"),
        INVENTORY.replace("#20=", "#21=PRESENTATION_SIZE(#42,#12);#20="),
    ] {
        assert_eq!(
            inspect_p21(source.as_bytes()).unwrap().sheets[0].extent,
            None
        );
    }
}

#[test]
fn no_inventory_for_another_schema_or_incomplete_part21() {
    use document_svg::cad::sxf::inspect_p21;
    for source in [
        INVENTORY.replace("ASSOCIATIVE_DRAUGHTING", "CONFIG_CONTROL_DESIGN"),
        INVENTORY.replace("ASSOCIATIVE_DRAUGHTING", "IFC4"),
        INVENTORY.replace(
            "FILE_SCHEMA(('ASSOCIATIVE_DRAUGHTING'));",
            "/* FILE_SCHEMA(('ASSOCIATIVE_DRAUGHTING')); */",
        ),
        INVENTORY.replace("#20=", "#42="),
        INVENTORY.replace("END-ISO-10303-21;", ""),
        INVENTORY.replace("END-ISO-10303-21;", "DATA;ENDSEC;END-ISO-10303-21;"),
        INVENTORY.replace("'outline'", "'outline"),
        INVENTORY.replace("END-ISO-10303-21;", "END-ISO-10303-21; /* open"),
        INVENTORY.replace(
            "DATA;",
            &format!("DATA;#90=X({}1{});", "(".repeat(64), ")".repeat(64)),
        ),
    ] {
        assert!(inspect_p21(source.as_bytes()).is_err());
    }
}

#[test]
fn inspect_errors_are_not_json_success_and_ids_are_deterministic() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("other.p21"),
        INVENTORY.replace("ASSOCIATIVE_DRAUGHTING", "IFC4"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["inspect-p21", "other.p21", "--json"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(!output.status.success() && output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("AP202"));
    let drawing = INVENTORY.replace("#20=", "#9007199254740993=DRAWING_SHEET_REVISION('',(#12),#7,'B');#3=DRAWING_SHEET_REVISION('',(#12),#7,'C');#20=");
    let report = document_svg::cad::sxf::inspect_p21(drawing.as_bytes()).unwrap();
    assert_eq!(
        report
            .sheets
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>(),
        ["#3", "#42", "#9007199254740993"]
    );
}

const DIRECT: &str = include_str!("fixtures/ap202-direct.p21");
const DIAGNOSTIC: &str = "p21-limited-polyline-inspection.svg";

fn preview(root: &Path, contents: &str) -> Output {
    fs::write(root.join("test.p21"), contents).unwrap();
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args([
            "inspect-p21",
            "test.p21",
            "--polyline-preview",
            "out",
            "--json",
        ])
        .current_dir(root)
        .output()
        .unwrap()
}

#[test]
fn explicit_diagnostic_is_labelled_distinct_and_does_not_replace_output() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let output = preview(root, DIRECT);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let j: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(j["inspection"], "limited_sheet_polylines");
    assert_eq!(j["rendering"], "unsupported");
    assert_eq!(j["file"], DIAGNOSTIC);
    assert_eq!(j["sheet"]["unit"], "mm");
    assert!(
        j["warnings"][0]
            .as_str()
            .unwrap()
            .contains("Direct sheet polylines only")
    );
    let path = root.join("out").join(DIAGNOSTIC);
    let svg = fs::read_to_string(&path).unwrap();
    assert!(svg.contains("p21-polyline-17"), "{svg}");
    assert!(svg.contains("<title>LIMITED POLYLINE INSPECTION / NOT A DRAWING</title>"));
    assert!(svg.contains("<desc>Direct sheet polylines only."));
    assert!(svg.contains("p21-inspection-label") && svg.contains("p21-stamp-0"));
    // Verify actual pixels, not just a string: headless hosts may have no fonts.
    let png = root.join("check.png");
    let check = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("check")
        .arg(&path)
        .arg("--png")
        .arg(&png)
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stdout)
    );
    let image = image::open(png).unwrap().to_rgb8();
    let mut red = 0;
    for (_, y, pixel) in image.enumerate_pixels() {
        let [r, g, b] = pixel.0;
        if r > 110 && g < 120 && b < 120 && r > g {
            assert!(y >= 480, "stamp must not cover the sheet");
            red += 1;
        }
    }
    assert!(red > 100, "missing rendered warning");
    assert!(!root.join("out/page-0001.svg").exists());
    assert!(!root.join("out/conversion.json").exists());
    fs::write(&path, "existing").unwrap();
    assert!(!preview(root, DIRECT).status.success());
    assert_eq!(fs::read_to_string(path).unwrap(), "existing");
    // Ordinary conversion is the #365 drawing reader, not this diagnostic: it
    // writes its own page into its own folder and must land the polyline on
    // the same paper points the diagnostic checks, (36, 288) to (144, 216).
    let normal = convert(root, "normal.p21", DIRECT, "normal");
    assert!(
        normal.status.success(),
        "{}",
        String::from_utf8_lossy(&normal.stderr)
    );
    let page = fs::read_to_string(root.join("normal/page-0001.svg")).unwrap();
    assert!(page.contains(r##"d="M36 288L144 216""##), "{page}");
    assert!(!page.contains("NOT A DRAWING"));
    assert!(!root.join("out/page-0001.svg").exists());
}

#[test]
fn inspection_resolves_physical_units_origin_and_rotated_paper_before_flipping_y() {
    use document_svg::cad::sxf::inspect_polylines;
    use document_svg::ir::Node;
    let rotated = DIRECT
        .replace("(1.,0.)", "(0.,2.)")
        .replace("(17.7,35.4)", "(-20.4,22.7)")
        .replace("(55.8,60.8)", "(-45.8,60.8)");
    let metres = DIRECT
        .replace(".MILLI.", "$")
        .replace("254.,127.", "0.254,0.127")
        .replace("(5.,10.)", "(0.005,0.010)")
        .replace("(17.7,35.4)", "(0.0177,0.0354)")
        .replace("(55.8,60.8)", "(0.0558,0.0608)");
    for (source, unit, rotation, x, y) in [
        (DIRECT, "mm", 0, 17.7, 35.4),
        (rotated.as_str(), "mm", 90, -20.4, 22.7),
        (metres.as_str(), "m", 0, 0.0177, 0.0354),
    ] {
        let (_, page) = inspect_polylines(source.as_bytes()).unwrap();
        assert!((page.width - 720.).abs() < 1e-8 && page.height > 360.);
        let space = page.source_space.unwrap();
        assert_eq!(space.unit, unit);
        assert_eq!(space.rotation, rotation);
        let [a, b, c, d, e, f] = space.to_page;
        assert!((a * x + c * y + e - 36.).abs() < 1e-8);
        assert!((b * x + d * y + f - 288.).abs() < 1e-8);
        let Node::Path { d, meta, .. } = &page.nodes[0] else {
            panic!("expected a path")
        };
        assert_eq!(d, "M36.000000 288.000000L144.000000 216.000000");
        assert_eq!(meta.source_id, "#17");
    }
}

#[test]
fn no_diagnostic_for_unsupported_presentation_or_ambiguous_geometry() {
    for source in [
        INVENTORY.to_string(), // helper geometry, not a sheet member
        DIRECT.replace("(1.,0.)", "(0.,0.)"),
        DIRECT.replace("#16,#18", "#16,#999"),
        DIRECT.replace("#16,#18", "#16,#16"),
        DIRECT.replace("#12,#17", "#12,#17,#17"),
        DIRECT.replace("17.7,35.4", "-2.,35.4"),
        DIRECT.replace(".MILLI.", ".CENTI."),
        DIRECT.replace("#42=", "#31=INVISIBILITY((#17));#42="),
        DIRECT.replace("#42=", "#31=TRIMMED_CURVE('unsupported');#42="),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let out = preview(root, &source);
        assert!(!out.status.success() && out.stdout.is_empty());
        assert!(!root.join("out").exists());
    }
}

const TEXT_P21: &str = include_str!("fixtures/ap202-text.p21");

#[test]
fn text_is_opt_in_json_only_and_does_not_claim_visible_reading_order() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    fs::write(root.join("test.p21"), TEXT_P21).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .args(["inspect-p21", "test.p21"])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap()
    };
    for options in [&[][..], &["--json"][..]] {
        let default = run(options);
        assert!(default.status.success());
        let s = String::from_utf8(default.stdout).unwrap();
        assert!(
            !s.contains("Valve")
                && !s.contains("未使用")
                && !s.contains("東京")
                && !s.contains("67714EAC")
        );
    }
    for args in [
        &["--text"][..],
        &["--json", "--text", "--polyline-preview", "out"][..],
    ] {
        let rejected = run(args);
        assert!(!rejected.status.success() && rejected.stdout.is_empty());
        assert!(!root.join("out").exists());
    }
    let out = run(&["--text", "--json"]);
    assert!(out.status.success() && out.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("do-not-emit"));
    let j: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(j["inspection"], "source_text_literals");
    assert_eq!(j["rendering"], "unsupported");
    assert_eq!(j["decoded_count"], 5);
    assert_eq!(j["unresolved_count"], 0);
    assert_eq!(j["literals"][0]["id"], "#12");
    assert_eq!(j["literals"][0]["text"], "Valve 'A'; /* literal */");
    assert_eq!(j["literals"][1]["text"], "東京 24 V");
    assert_eq!(j["literals"][2]["text"], "A\\B ± 😀");
    assert_eq!(j["literals"][3]["text"], "");
    assert_eq!(j["literals"][4]["text"], "未使用");
    assert!(
        j["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s.as_str().unwrap().contains("hidden"))
    );
}

#[test]
fn invalid_directives_leave_the_whole_source_literal_unresolved() {
    for (replacement, reason) in [
        (r"prefix\X2\4E\X0\", "invalid_hex_length"),
        (r"\X2\12ZZ\X0\", "invalid_hex"),
        (r"\X2\1234", "missing_terminator"),
        (r"\X2\D800\X0\", "invalid_code_point"),
        (r"\X4\00110000\X0\", "invalid_code_point"),
        (r"\S\A", "unsupported_directive"),
        (r"\X\中", "invalid_hex"),
    ] {
        let source = TEXT_P21.replace("未使用", replacement);
        let report = document_svg::cad::sxf::inspect_text(source.as_bytes()).unwrap();
        assert_eq!(report.decoded_count, 4);
        assert_eq!(report.unresolved_count, 1);
        assert_eq!(report.literals[4].text, None);
        assert_eq!(report.literals[4].issue, Some(reason));
        assert!(
            report
                .inventory
                .warnings
                .last()
                .unwrap()
                .contains("could not be decoded")
        );
    }
}

#[test]
fn text_inspection_has_its_own_record_and_byte_budgets() {
    use document_svg::cad::sxf::inspect_text;
    let edge = TEXT_P21.replace("未使用", &"A".repeat(32767));
    assert!(inspect_text(edge.as_bytes()).is_ok());
    let too_long = TEXT_P21.replace("未使用", &"A".repeat(32768));
    assert!(matches!(
        inspect_text(too_long.as_bytes()),
        Err(document_svg::Error::LimitExceeded(_))
    ));
    for (count, size) in [(16_384, 1), (129, 32766)] {
        let value = "B".repeat(size);
        let records = (100..100 + count)
            .map(|i| format!("#{i}=TEXT_LITERAL('','{value}',#1,'a',.RIGHT.,#2);\n"))
            .collect::<String>();
        let source = TEXT_P21.replace("DATA;", &format!("DATA;{records}"));
        assert!(matches!(
            inspect_text(source.as_bytes()),
            Err(document_svg::Error::LimitExceeded(_))
        ));
    }
}

const SUBFIGURE: &str = include_str!("fixtures/sxf/subfigure.p21");

fn subfigure_result(contents: &str) -> (serde_json::Value, String) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let output = convert(root, "subfigure.p21", contents, "out");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("out/conversion.json")).unwrap()).unwrap();
    let svg = fs::read_to_string(root.join("out/page-0001.svg")).unwrap();
    (manifest["pages"][0]["source_report"].clone(), svg)
}

#[test]
fn external_text_font_reports_the_item_name_without_changing_the_rendered_text() {
    let draw = |parameters: &str, font: &str| {
        subfigure_result(&format!(
            "{SXF_HEAD}
#20=EXTERNALLY_DEFINED_TEXT_FONT({parameters});
#21=EXTERNAL_SOURCE(IDENTIFIER('source only'));
#22=TEXT_LITERAL_WITH_EXTENT('','Label',#5,'baseline left',.RIGHT.,{font},#23);
#23=PLANAR_EXTENT('',20.,4.);
#24=ANNOTATION_TEXT_OCCURRENCE('',(),#22);
#25=DRAWING_SHEET_REVISION('paper',(#24),#2,'');
#26=PRESENTATION_SIZE(#25,#11);
ENDSEC;
END-ISO-10303-21;"
        ))
    };
    let (regular, svg) = draw(r"IDENTIFIER('Demo \X2\660E671D\X0\'),#21", "#20");
    let label = text(&regular, "Label");
    assert_eq!(label["font"], "external Demo 明朝");
    let notes = regular["notes"].to_string();
    assert!(notes.contains("external Demo 明朝") && notes.contains("substitute font"));
    assert!(!notes.contains("source only") && !notes.contains("invalid EXTERNAL_SOURCE"));
    let rendered = svg.lines().find(|line| line.contains("<text ")).unwrap();
    assert!(!rendered.contains("Demo"));
    for (parameters, font, name, problem) in [
        (
            "IDENTIFIER('North'),#999",
            "#20",
            Some("external North"),
            "invalid EXTERNAL_SOURCE",
        ),
        (
            "IDENTIFIER('South'),#6",
            "#20",
            Some("external South"),
            "invalid EXTERNAL_SOURCE",
        ),
        (
            "IDENTIFIER('East'),$",
            "#20",
            Some("external East"),
            "invalid EXTERNAL_SOURCE",
        ),
        ("$,#21", "#20", None, "font name is unknown"),
        ("IDENTIFIER(' '),#21", "#20", None, "font name is unknown"),
        (
            "LABEL('wrong type'),#21",
            "#20",
            None,
            "font name is unknown",
        ),
        (
            "IDENTIFIER('unused'),#21",
            "#999",
            None,
            "font reference is not defined",
        ),
    ] {
        let (report, svg) = draw(parameters, font);
        let mut actual = text(&report, "Label").clone();
        assert_eq!(actual["font"].as_str(), name, "{parameters}");
        actual["font"] = label["font"].clone();
        assert_eq!(&actual, label);
        assert_eq!(report["drawn"], regular["drawn"]);
        let notes = report["notes"].to_string();
        assert!(
            notes.contains(problem) && notes.contains("substitute font"),
            "{notes}"
        );
        assert!(!notes.contains("source only"));
        assert_eq!(
            svg.lines().find(|line| line.contains("<text ")),
            Some(rendered)
        );
    }
}

#[test]
fn sxf_subfigure_reuses_model_geometry_at_two_scales_and_rotations() {
    let (report, svg) = subfigure_result(SUBFIGURE);
    assert_eq!(report["partial"], false, "{report}");
    assert_eq!(report["drawn"]["lines"], 3);
    assert_eq!(report["drawn"]["texts"], 2);
    let views = report["views"].as_array().unwrap();
    assert_eq!(views.len(), 2);
    for (i, occurrence, symbol, ratio, rotation, x, y) in [
        (0, "#41", "#40", "1:20", -90., 10., 20.),
        (1, "#51", "#50", "1:40", 0., 150., 30.),
    ] {
        let v = &views[i];
        assert_eq!(v["id"], "#28");
        assert_eq!(v["entity"], "DRAUGHTING_SUBFIGURE_REPRESENTATION");
        assert_eq!(v["subfigure_occurrence"], occurrence);
        assert_eq!(v["mapped_item"], symbol);
        assert_eq!(v["scale_ratio"], ratio);
        assert_eq!(v["mirrored"], false);
        assert!(close(&v["rotation_degrees"], rotation));
        assert!(close(&v["model_unit_mm"], 1000.));
        assert!(close(&v["origin_mm"][0], x) && close(&v["origin_mm"][1], y));
        assert_eq!(v["elements"], 2);
        let label = &report["texts"][i];
        assert!(close(&label["x_mm"], x) && close(&label["y_mm"], y));
        assert!(close(&label["rotation_degrees"], rotation + 90.));
    }
    // 1 m becomes 50 mm to the right and 25 mm up. Check actual path
    // coordinates in page points after the single y flip, not just metadata.
    assert!(svg.contains("M28.3465 226.7717L170.0787 226.7717"), "{svg}");
    assert!(
        svg.contains("M425.1969 198.4252L425.1969 127.5591"),
        "{svg}"
    );
    assert_eq!(svg.matches(r##"data-source-id="#24""##).count(), 2);
}

#[test]
fn sxf_subfigure_rejects_unknown_or_unequal_targets_without_losing_its_sibling() {
    for (from, to, reason) in [
        ("0.05,0.05", "0.05,0.02", "SYMBOL_TARGET"),
        ("0.05,0.05", "-0.05,0.05", "SYMBOL_TARGET"),
        ("0.05,0.05", "0.,0.", "SYMBOL_TARGET"),
        ("0.05,0.05", "$,$", "SYMBOL_TARGET"),
        ("#32=SYMBOL_TARGET", "#32=OTHER_TARGET", "OTHER_TARGET"),
        ("#31,0.05", "#999,0.05", "#999"),
        ("#30,$", "#30,*", "AXIS2_PLACEMENT_2D"),
    ] {
        let (report, svg) = subfigure_result(&SUBFIGURE.replace(from, to));
        assert_eq!(report["partial"], true, "{to}: {report}");
        assert_eq!(report["views"].as_array().unwrap().len(), 1);
        assert_eq!(report["views"][0]["mapped_item"], "#50");
        let details = &report["subfigure_issues"].as_array().unwrap();
        assert_eq!(details.len(), 1);
        let message = details[0].as_str().unwrap();
        assert!(
            message.contains("#41") && message.contains("#28") && message.contains(reason),
            "{message}"
        );
        assert!(!svg.contains("L170.0787 226.7717"));
        assert!(svg.contains("L425.1969 127.5591") && svg.contains("partial preview"));
    }
}

#[test]
fn sxf_subfigure_scopes_cycle_and_unsupported_child_diagnostics() {
    let input = SUBFIGURE
        .replace("(#11,#41,#51)", "(#11,#41)")
        .replace("(#22,#24,#27)", "(#22,#24,#27,#41,#63,#999)")
        .replace(
            "#50=ANNOTATION_SYMBOL",
            "#63=ELLIPSE('',#22,2.,1.);\n#50=ANNOTATION_SYMBOL",
        );
    let (report, _) = subfigure_result(&input);
    assert_eq!(report["partial"], true);
    assert_eq!(report["drawn"]["lines"], 2);
    let details = report["subfigure_issues"].as_array().unwrap();
    for reason in ["reference cycle", "ELLIPSE", "#999"] {
        assert!(
            details.iter().any(|entry| {
                let message = entry.as_str().unwrap();
                message.contains("#41") && message.contains("#28") && message.contains(reason)
            }),
            "{report}"
        );
    }
}

#[test]
fn sxf_hidden_subfigure_is_not_expanded_and_plain_symbols_are_not_views() {
    let input = SUBFIGURE.replace("#51=ANNOTATION_SUBFIGURE_OCCURRENCE",
        "#60=PRESENTATION_LAYER_ASSIGNMENT('hidden','',(#41));\n#61=INVISIBILITY((#60));\n#51=ANNOTATION_SYMBOL_OCCURRENCE");
    let (report, svg) = subfigure_result(&input);
    assert_eq!(report["hidden_elements"], 1);
    assert!(report["views"].as_array().unwrap().is_empty());
    assert_eq!(report["drawn"]["lines"], 1);
    assert_eq!(
        report["unsupported"][0]["entity"],
        "ANNOTATION_SYMBOL_OCCURRENCE"
    );
    assert!(!svg.contains(r##"data-source-id="#24""##));
}

#[test]
fn sxf_nested_subfigure_inherits_one_mirror_from_a_parent_mapping() {
    let input = SUBFIGURE.replace("(#11,#41,#51)", "(#11,#65)").replace(
        "#50=ANNOTATION_SYMBOL",
        "#60=DRAUGHTING_MODEL('parent',(#41),#3);\n\
         #61=REPRESENTATION_MAP(#7,#60);\n\
         #62=CARTESIAN_POINT('',(0.,100.));\n\
         #63=DIRECTION('',(0.,-1.));\n\
         #64=CARTESIAN_TRANSFORMATION_OPERATOR_2D('','',$,#63,#62,1.);\n\
         #65=MAPPED_ITEM('mirror',#61,#64);\n#50=ANNOTATION_SYMBOL",
    );
    let (report, svg) = subfigure_result(&input);
    assert_eq!(report["partial"], false, "{report}");
    assert_eq!(report["views"][0]["mirrored"], true);
    assert_eq!(report["views"][0]["elements"], 2);
    // The parent mirrors the y=20 mm segment to y=80 mm on paper.
    assert!(svg.contains("M28.3465 56.6929L170.0787 56.6929"), "{svg}");
    assert!(
        report["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s.as_str().unwrap().contains("unmirrored"))
    );
}

#[test]
fn sxf_subfigure_requires_an_unambiguous_context_typed_chain_and_body() {
    for (from, to) in [
        ("(#22,#24,#27)", "(#22)"),
        ("(#22,#24,#27)", "(#22,$,#27)"),
        ("(#22,#24,#27)", "(#24,#27)"),
        (
            "GLOBAL_UNIT_ASSIGNED_CONTEXT((#2))",
            "GLOBAL_UNIT_ASSIGNED_CONTEXT((#1,#2))",
        ),
        (
            "GLOBAL_UNIT_ASSIGNED_CONTEXT((#2))",
            "GLOBAL_UNIT_ASSIGNED_CONTEXT(())",
        ),
        ("#29=SYMBOL_REPRESENTATION_MAP", "#29=REPRESENTATION_MAP"),
        (
            "#28=DRAUGHTING_SUBFIGURE_REPRESENTATION",
            "#28=DRAUGHTING_MODEL",
        ),
        (
            "#29=SYMBOL_REPRESENTATION_MAP(#22,#28)",
            "#29=SYMBOL_REPRESENTATION_MAP(#22,#999)",
        ),
    ] {
        let (report, _) = subfigure_result(&SUBFIGURE.replace(from, to));
        assert_eq!(report["partial"], true, "{to}: {report}");
        assert_eq!(report["drawn"]["lines"], 1);
        assert_eq!(report["drawn"]["texts"], 0);
        assert!(report["views"].as_array().unwrap().is_empty());
        let issues = report["subfigure_issues"].as_array().unwrap();
        assert_eq!(issues.len(), 2);
        assert!(issues[0].as_str().unwrap().contains("#41"));
        assert!(issues[1].as_str().unwrap().contains("#51"));
    }
}

#[test]
fn sxf_nested_subfigures_share_the_mapped_item_depth_budget() {
    let mut chain = String::new();
    let mut item = 41;
    for n in 0..17 {
        let id = 100 + n * 4;
        let (map, symbol, next) = (id + 1, id + 2, id + 3);
        chain.push_str(&format!(
            "#{id}=DRAUGHTING_SUBFIGURE_REPRESENTATION('',(#7,#{item}),#3);\n\
             #{map}=SYMBOL_REPRESENTATION_MAP(#7,#{id});\n\
             #{symbol}=ANNOTATION_SYMBOL('',#{map},#80);\n\
             #{next}=ANNOTATION_SUBFIGURE_OCCURRENCE('',(#12),#{symbol});\n"
        ));
        item = next;
    }
    let input = SUBFIGURE
        .replace("(#11,#41,#51)", &format!("(#11,#{item})"))
        .replace(
            "#50=ANNOTATION_SYMBOL",
            &format!("{chain}#80=SYMBOL_TARGET('',#7,1.,1.);\n#50=ANNOTATION_SYMBOL"),
        );
    let (report, _) = subfigure_result(&input);
    assert_eq!(report["partial"], true);
    assert_eq!(report["drawn"]["lines"], 1);
    assert!(
        report["limits_reached"][0]
            .as_str()
            .unwrap()
            .contains("nested deeper")
    );
    assert!(
        report["subfigure_issues"][0]
            .as_str()
            .unwrap()
            .contains("nested deeper")
    );
}

/// Only references to #71 are shared. #72 is a separate occurrence of the
/// same literal. No geometric meaning can be inferred from the literal.
fn callouts_fixture() -> String {
    SUBFIGURE.replace("(#22,#24,#27)", "(#22,#24,#73,#74,#75)").replace(
        "#50=ANNOTATION_SYMBOL",
        "#70=TEXT_LITERAL('','NOT-A-MEASUREMENT',#22,'baseline left',.RIGHT.,#26);\n\
         #71=(ANNOTATION_OCCURRENCE()ANNOTATION_TEXT_OCCURRENCE()DRAUGHTING_ANNOTATION_OCCURRENCE()GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM('')STYLED_ITEM((#12),#70));\n\
         #72=ANNOTATION_TEXT_OCCURRENCE('',(#12),#70);\n\
         #73=(DRAUGHTING_CALLOUT((#71))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM('')STRUCTURED_DIMENSION_CALLOUT());\n\
         #74=(DIMENSION_CURVE_DIRECTED_CALLOUT()DRAUGHTING_CALLOUT((#71,#24))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()LINEAR_DIMENSION()REPRESENTATION_ITEM(''));\n\
         #75=(DRAUGHTING_CALLOUT((#72))DRAUGHTING_ELEMENTS()GEOMETRIC_REPRESENTATION_ITEM()LEADER_DIRECTED_CALLOUT()REPRESENTATION_ITEM(''));\n\
         #50=ANNOTATION_SYMBOL",
    )
}

#[test]
fn sxf_callout_links_share_an_occurrence_but_not_a_literal_or_placement() {
    let input = callouts_fixture();
    let (report, svg) = subfigure_result(&input);
    assert_eq!(report["partial"], true);
    let links = &report["callout_text_references"];
    assert_eq!(links["truncated"], false);
    let rows = links["references"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    for (pair, placement) in rows.chunks_exact(2).zip(["#41", "#51"]) {
        for row in pair {
            assert_eq!(row["placement"], serde_json::json!([placement]));
            assert_eq!(row["literal"], "#70");
        }
        assert_eq!(pair[0]["occurrence"], "#71");
        assert_eq!(
            pair[0]["callouts"],
            serde_json::json!([
                {"id":"#73","entity":"STRUCTURED_DIMENSION_CALLOUT"},
                {"id":"#74","entity":"LINEAR_DIMENSION"}
            ])
        );
        assert_eq!(pair[1]["occurrence"], "#72");
        assert_eq!(
            pair[1]["callouts"],
            serde_json::json!([
                {"id":"#75","entity":"LEADER_DIRECTED_CALLOUT"}
            ])
        );
    }
    // Links do not change drawn counts, imply visible labels, or expose
    // values that were previously accessible only via explicit inspection.
    assert_eq!(report["drawn"]["lines"], 3);
    assert_eq!(report["drawn"]["texts"], 0);
    assert!(report["texts"].as_array().unwrap().is_empty());
    assert!(!svg.contains("NOT-A-MEASUREMENT"));
    assert!(!report.to_string().contains("NOT-A-MEASUREMENT"));
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("links.p21"), input).unwrap();
    let inspected = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["inspect-p21", "links.p21", "--text", "--json"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(inspected.status.success());
    let inventory: serde_json::Value = serde_json::from_slice(&inspected.stdout).unwrap();
    assert!(
        inventory["literals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == rows[0]["literal"] && item["text"] == "NOT-A-MEASUREMENT")
    );
}

#[test]
fn sxf_callout_links_skip_hidden_or_missing_targets_and_unwrap_sheet_items() {
    let input = callouts_fixture()
        .replace("(#11,#41,#51)", "(#11,#80,#41,#51)")
        .replace(
            "#75=",
            "#80=STYLED_ITEM('',(#12),#75);\n#81=INVISIBILITY((#41,#73));\n#75=",
        )
        .replace("(#71,#24)", "(#71,#24,#999)");
    let (report, _) = subfigure_result(&input);
    let rows = report["callout_text_references"]["references"]
        .as_array()
        .unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["placement"], serde_json::json!([]));
    assert_eq!(rows[0]["occurrence"], "#72");
    assert_eq!(rows[0]["callouts"][0]["id"], "#75");
    assert_eq!(rows[1]["placement"], serde_json::json!(["#51"]));
    assert_eq!(rows[1]["callouts"].as_array().unwrap().len(), 1);
    assert_eq!(rows[1]["callouts"][0]["id"], "#74");
    assert_eq!(rows[2]["occurrence"], "#72");
    let (hidden, _) = subfigure_result(&input.replace("(#41,#73)", "(#41,#73,#70)"));
    assert!(hidden.get("callout_text_references").is_none());
    assert_eq!(hidden["partial"], true);
}

#[test]
fn sxf_callout_link_limit_is_shared_by_placements_but_does_not_cut_off_geometry() {
    let input =
        callouts_fixture().replace("(#71,#24)", &format!("({})", vec!["#71"; 600].join(",")));
    let (report, _) = subfigure_result(&input);
    let links = &report["callout_text_references"];
    assert_eq!(links["truncated"], true);
    let owners: usize = links["references"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["callouts"].as_array().unwrap().len())
        .sum();
    assert_eq!(owners, 1000);
    assert_eq!(report["drawn"]["lines"], 3);
    assert_eq!(report["views"][1]["elements"], 1);
}

#[test]
fn sxf_subfigure_placed_inside_itself_through_another_occurrence_is_drawn_once() {
    // #28 places itself through a second occurrence #70, not the one (#41)
    // that placed it: the cycle is cut at the representation, before #24 is
    // drawn again at a nested position.
    let input = SUBFIGURE
        .replace("(#22,#24,#27)", "(#22,#24,#27,#70)")
        .replace(
            "#50=ANNOTATION_SYMBOL",
            "#70=ANNOTATION_SUBFIGURE_OCCURRENCE('',(#12),#71);\n\
         #71=ANNOTATION_SYMBOL('inner',#29,#44);\n#50=ANNOTATION_SYMBOL",
        );
    let (report, svg) = subfigure_result(&input);
    assert_eq!(report["partial"], true, "{report}");
    assert_eq!(report["drawn"]["lines"], 3);
    assert_eq!(report["drawn"]["texts"], 2);
    assert_eq!(svg.matches(r##"data-source-id="#24""##).count(), 2);
    assert!(svg.contains("M28.3465 226.7717L170.0787 226.7717"), "{svg}");
    let issues = report["subfigure_issues"].as_array().unwrap();
    assert_eq!(issues.len(), 1, "{report}");
    let message = issues[0].as_str().unwrap();
    assert!(
        message.contains("ANNOTATION_SUBFIGURE_OCCURRENCE #70")
            && message.contains("#28 is placed inside itself"),
        "{message}"
    );
}

#[test]
fn a_sheet_whose_only_body_is_an_undrawable_subfigure_is_not_converted() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    for (index, (from, to)) in [
        ("0.05,0.05", "0.05,0.02"),
        (
            "#29=SYMBOL_REPRESENTATION_MAP(#22,#28)",
            "#29=SYMBOL_REPRESENTATION_MAP(#22,#999)",
        ),
        (
            "GLOBAL_UNIT_ASSIGNED_CONTEXT((#2))",
            "GLOBAL_UNIT_ASSIGNED_CONTEXT(())",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let input = SUBFIGURE
            .replace("(#11,#41,#51)", "(#41)")
            .replace(from, to);
        let dest = format!("out-{index}");
        let output = convert(root, &format!("only-{index}.p21"), &input, &dest);
        assert!(!output.status.success(), "{to}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("nothing this reader draws"), "{error}");
        assert!(!root.join(&dest).join("page-0001.svg").exists());
        assert!(!root.join(&dest).join("conversion.json").exists());
    }
}

#[test]
fn sxf_subfigure_inspections_stay_separate_from_conversion() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let output = convert(root, "subfigure.p21", SUBFIGURE, "out");
    assert!(output.status.success());
    assert!(root.join("out/page-0001.svg").exists());
    assert!(!root.join("out").join(DIAGNOSTIC).exists());
    // Source literals: the one TEXT_LITERAL once, however often it is placed.
    let text = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["inspect-p21", "subfigure.p21", "--text", "--json"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(text.status.success());
    let text: serde_json::Value = serde_json::from_slice(&text.stdout).unwrap();
    assert_eq!(text["inspection"], "source_text_literals");
    assert_eq!(text["rendering"], "unsupported");
    assert_eq!(text["literals"].as_array().unwrap().len(), 1);
    assert_eq!(text["literals"][0]["text"], "A");
    // The direct-polyline diagnostic does not expand subfigures: it refuses
    // and writes nothing, beside a conversion that drew them.
    let diagnostic = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args([
            "inspect-p21",
            "subfigure.p21",
            "--polyline-preview",
            "check",
            "--json",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(!diagnostic.status.success() && diagnostic.stdout.is_empty());
    assert!(!root.join("check").exists());
}

#[test]
fn placed_atrf_definitions_report_unread_attributes_without_losing_the_frame() {
    // #40 and #50 have their own names: the marker belongs to #28.
    let input = SUBFIGURE.replace("'detail'", "'$$SXF_G_$$ATRF$$7'");
    let (base, original) = subfigure_result(SUBFIGURE);
    let (report, svg) = subfigure_result(&input);
    assert_eq!(report["partial"], true);
    assert_eq!(report["drawn"], base["drawn"]);
    assert_eq!(
        report["unsupported"][0]["entity"],
        "ATRF_ATTRIBUTE_REFERENCE"
    );
    assert_eq!(report["unsupported"][0]["count"], 2);
    assert_eq!(
        report["notes"].to_string().matches("SAF sidecar").count(),
        1
    );
    assert!(report["notes"].to_string().contains("any images"));
    let geometry = |s: &str| {
        s.lines()
            .filter(|l| l.contains("<path ") || l.contains("<text "))
            .collect::<String>()
    };
    assert_eq!(geometry(&original), geometry(&svg));
    let hidden = input.replace("#51=", "#61=INVISIBILITY((#41));\n#51=");
    assert_eq!(subfigure_result(&hidden).0["unsupported"][0]["count"], 1);

    for plain in [
        input.replace("(#11,#41,#51)", "(#11)"),
        SUBFIGURE.replace("'A'", "'$$ATRF$$7'"),
        SUBFIGURE.replace("'detail'", "'$$ATRU$$7'"),
        SUBFIGURE.replace("'detail'", "'$$ATRF$$7-note'"),
        SUBFIGURE.replace("'detail'", "'work$$ATRF$$7'"),
    ] {
        let (report, _) = subfigure_result(&plain);
        assert!(
            !report["unsupported"]
                .to_string()
                .contains("ATRF_ATTRIBUTE_REFERENCE")
        );
        assert!(!report["notes"].to_string().contains("SAF sidecar"));
    }
}
