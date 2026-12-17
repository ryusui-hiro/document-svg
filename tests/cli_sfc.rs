//! SXF SFC input: the feature-comment physical file, drawn through the same
//! path as SXF P21. The fixtures are hand-written; see `docs/SXF.md` for the
//! separate checks against public examples and the remaining limits.
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/sxf");

fn run(root: &Path, name: &str, contents: &[u8], output: &str) -> Output {
    fs::write(root.join(name), contents).unwrap();
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args([name, "--output", output, "--json"])
        .current_dir(root)
        .output()
        .unwrap()
}

struct Result {
    manifest: serde_json::Value,
    svg: String,
}

fn converted(root: &Path, name: &str, contents: &[u8], output: &str) -> Result {
    let result = run(root, name, contents, output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Result {
        manifest: serde_json::from_slice(
            &fs::read(root.join(output).join("conversion.json")).unwrap(),
        )
        .unwrap(),
        svg: fs::read_to_string(root.join(output).join("page-0001.svg")).unwrap(),
    }
}

fn refused(root: &Path, name: &str, contents: &[u8], output: &str) -> String {
    let result = run(root, name, contents, output);
    assert!(!result.status.success(), "{name} converted");
    assert!(result.stdout.is_empty());
    assert!(!root.join(output).join("page-0001.svg").exists());
    String::from_utf8_lossy(&result.stderr).into_owned()
}

fn fixture(name: &str) -> Vec<u8> {
    fs::read(Path::new(FIXTURES).join(name)).unwrap()
}

/// Instance ids differ between the two files wherever SFC has no feature
/// id of its own (helper points, styles, mapped items): compare without them.
fn without_ids(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '#' {
            while chars.peek().is_some_and(char::is_ascii_digit) {
                chars.next();
            }
        }
    }
    out
}

fn page(manifest: &serde_json::Value) -> &serde_json::Value {
    &manifest["pages"][0]
}

const SHEET: &str = "/*SXF\n#100 = drawing_sheet_feature('plan','3','1','0','0')\nSXF*/\n";

fn sfc(version: &str, body: &str) -> Vec<u8> {
    format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('SCADEC level2 feature_mode'),'2;1');\nFILE_NAME('t.sfc','2026-12-13T00:00:00',('a'),('o'),'{version}','t','');\nFILE_SCHEMA(('ASSOCIATIVE_DRAUGHTING'));\nENDSEC;\nDATA;\n{body}ENDSEC;\nEND-ISO-10303-21;\n"
    )
    .into_bytes()
}

#[test]
fn an_sfc_file_and_its_p21_counterpart_draw_the_same_sheet() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let sfc = converted(root, "pair.sfc", &fixture("pair.sfc"), "sfc");
    let p21 = converted(root, "pair.p21", &fixture("pair.p21"), "p21");
    assert_eq!(sfc.manifest["source_format"], "sfc");
    assert_eq!(p21.manifest["source_format"], "sxf");

    // The drawing: every path, text, colour, width, dash and group, the same
    // once instance ids are left out. Only the format named in the header
    // lines differs.
    let body = |svg: &str| {
        without_ids(svg)
            .lines()
            .filter(|line| {
                !line.contains("<svg ") && !line.contains("<title>") && !line.contains("<desc>")
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(body(&sfc.svg), body(&p21.svg));
    assert!(sfc.svg.contains(r#"data-source-format="sfc""#));
    assert!(
        sfc.svg
            .contains("<title>SXF (SFC) sheet plan (partial preview)</title>")
    );
    assert!(
        sfc.svg
            .contains("SXF (SFC) drawing_sheet_feature #100, 420 x 297 mm")
    );

    // Shared drawing results do not imply identical reader coverage.
    let sfc_scope = page(&sfc.manifest)["source_report"]["verified_scope"]
        .as_str()
        .unwrap();
    let p21_scope = page(&p21.manifest)["source_report"]["verified_scope"]
        .as_str()
        .unwrap();
    assert!(
        sfc_scope.contains("SFC") && !sfc_scope.contains("primary"),
        "{sfc_scope}"
    );
    assert!(
        p21_scope.contains("primary linear/angular/radius"),
        "{p21_scope}"
    );

    // The report: coordinates, shapes, texts, numbers and drawing warnings.
    let report = |manifest: &serde_json::Value| {
        let mut report = page(manifest)["source_report"].clone();
        let map = report.as_object_mut().unwrap();
        map.remove("sfc");
        map.remove("verified_scope");
        without_ids(&report.to_string())
    };
    assert_eq!(report(&sfc.manifest), report(&p21.manifest));
    let warnings =
        |manifest: &serde_json::Value| without_ids(&page(manifest)["warnings"].to_string());
    assert_eq!(warnings(&sfc.manifest), warnings(&p21.manifest));
    assert_eq!(sfc.manifest["warnings"], p21.manifest["warnings"]);

    // And what those agree on, stated once.
    let source = &page(&sfc.manifest)["source_report"];
    assert_eq!(source["sheet"]["id"], "#100");
    assert_eq!(source["sheet"]["width_mm"], 420.0);
    assert_eq!(source["sheet"]["height_mm"], 297.0);
    assert_eq!(
        source["drawn"],
        serde_json::json!({"arcs": 2, "circles": 3, "composite_curves": 0, "lines": 3, "polylines": 1, "texts": 2})
    );
    assert_eq!(source["hidden_elements"], 1);
    let layers: Vec<(&str, &str, bool)> = source["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|layer| {
            (
                layer["id"].as_str().unwrap(),
                layer["name"].as_str().unwrap(),
                layer["visible"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        layers,
        [
            ("#10", "outline", true),
            ("#20", "注記", true),
            ("#30", "hidden", false)
        ]
    );
    let texts = source["texts"].as_array().unwrap();
    assert_eq!(texts[0]["text"], "注記 A");
    assert_eq!(texts[0]["x_mm"], 50.0);
    assert_eq!(texts[0]["y_mm"], 250.0);
    assert_eq!(texts[0]["height_mm"], 5.0);
    assert_eq!(texts[1]["text"], "It's centred");
    assert_eq!(texts[1]["rotation_degrees"], 30.0);
    assert_eq!(texts[1]["alignment"], "centre centre");
    let views = source["views"].as_array().unwrap();
    assert_eq!(views.len(), 2);
    assert_eq!(views[1]["subfigure_occurrence"], "#120");
    assert_eq!(views[1]["origin_mm"], serde_json::json!([150.0, 200.0]));
    assert_eq!(views[1]["rotation_degrees"], 45.0);
    assert_eq!(views[1]["scale"], 2.0);
    assert_eq!(
        source["unsupported"],
        serde_json::json!([{"count": 1, "entity": "ELLIPSE", "sheet": "#100"}])
    );
    assert_eq!(source["partial"], true);
    assert!(sfc.svg.contains(r##"data-source-id="#112""##));
    assert!(sfc.svg.contains("#0080FF"), "user-defined colour 17");

    let added = &source["sfc"];
    assert_eq!(added["kind"], "sfc");
    assert_eq!(added["version"], "3.0");
    assert_eq!(added["features"], 21);
    assert_eq!(added["by_feature"]["text_string_feature"], 3);
    assert_eq!(added["problem_count"], 0);
}

#[test]
fn sfc_is_recognised_by_content_as_well_as_by_extension() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    for (index, name) in ["drawing.p21", "drawing.stp", "drawing"]
        .into_iter()
        .enumerate()
    {
        let result = converted(root, name, &fixture("pair.sfc"), &format!("out-{index}"));
        assert_eq!(result.manifest["source_format"], "sfc", "{name}");
    }
    let formats = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["formats", "sfc", "--details"])
        .output()
        .unwrap();
    assert!(formats.status.success());
    let text = String::from_utf8_lossy(&formats.stdout);
    assert!(text.contains(".sfc"), "{text}");
}

fn zipped(name: &str, bytes: &[u8], method: zip::CompressionMethod) -> Vec<u8> {
    use std::io::{Cursor, Write};

    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(
        name,
        zip::write::SimpleFileOptions::default().compression_method(method),
    )
    .unwrap();
    zip.write_all(bytes).unwrap();
    zip.finish().unwrap().into_inner()
}

#[test]
fn compressed_sxf_points_to_the_inner_drawing_without_writing_a_preview() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    for (package, drawing) in [("P2Z", "p21"), ("SFZ", "sfc")] {
        let file = format!("pair.{drawing}");
        let bytes = fixture(&file);
        for (suffix, method) in [
            (package.to_owned(), zip::CompressionMethod::Deflated),
            (package.to_lowercase(), zip::CompressionMethod::Stored),
        ] {
            let name = format!("pair-{method:?}.{suffix}");
            let out = format!("out-{suffix}-{method:?}");
            let error = refused(root, &name, &zipped(&file, &bytes, method), &out);
            assert!(error.contains(&format!("SXF {package}")), "{error}");
            assert!(error.contains(&format!(".{drawing}")), "{error}");
            assert!(error.contains("preview only"), "{error}");
            assert!(!root.join(out).join("conversion.json").exists());
        }
    }
}

#[test]
fn compressed_sxf_hint_requires_both_the_extension_and_zip_header() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let zip = zipped(
        "pair.p21",
        &fixture("pair.p21"),
        zip::CompressionMethod::Deflated,
    );
    let error = refused(root, "ordinary.zip", &zip, "ordinary");
    assert!(error.contains("cannot determine format"), "{error}");
    for name in ["other.p2z", "other.sfz"] {
        let error = refused(root, name, &[0, 1, 2, 3], &format!("out-{name}"));
        assert!(error.contains("cannot determine format"), "{error}");
    }

    let ifc = include_bytes!("fixtures/sample.ifc");
    let model = zipped("model.ifc", ifc, zip::CompressionMethod::Deflated);
    for name in ["model.ifczip", "model.zip"] {
        let result = converted(root, name, &model, &format!("out-{name}"));
        assert_eq!(result.manifest["source_format"], "ifczip");
    }
}

#[test]
fn sfc_conversion_is_deterministic() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let first = converted(root, "pair.sfc", &fixture("pair.sfc"), "one");
    let second = converted(root, "pair.sfc", &fixture("pair.sfc"), "two");
    assert_eq!(first.svg, second.svg);
    assert_eq!(first.manifest["pages"], second.manifest["pages"]);
    assert_eq!(first.manifest["warnings"], second.manifest["warnings"]);
}

#[test]
fn unreadable_sfc_and_unknown_versions_are_not_converted() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let line = "/*SXF\n#110 = line_feature('1','1','1','4','0','0','10','0')\nSXF*/\n";
    let layer = "/*SXF\n#10 = layer_feature('a','1')\nSXF*/\n";
    let good = format!("{layer}{SHEET}{line}");
    // The control converts. A field without `$$` states no API version.
    let control = converted(root, "good.sfc", &sfc("SXF_Ver3.1", &good), "good");
    let stated = &page(&control.manifest)["source_report"]["sfc"];
    assert_eq!(stated["version"], "3.1");
    assert!(stated.get("api_version").is_none(), "{stated}");
    for (index, (contents, expected)) in [
        (sfc("SXF_Ver4.0", &good), "SXF version 4.0"),
        (sfc("SXF_Ver1.0", &good), "SXF version 1.0"),
        (
            sfc("SCADEC_API_Ver3.10", &good),
            "does not state an SXF version",
        ),
        (sfc("hand-written", &good), "does not state an SXF version"),
        (
            sfc(
                "SXF_Ver3.0",
                &format!("{SHEET}/*SXF\n#110 = line_feature('1','1'\nSXF*/\n"),
            ),
            "unterminated argument list",
        ),
        (
            sfc(
                "SXF_Ver3.0",
                &format!("{SHEET}/*SXF\n#110 = line_feature('1') */\n"),
            ),
            "must end with SXF*/",
        ),
        (
            sfc("SXF_Ver3.0", &format!("{layer}{line}")),
            "no drawing_sheet_feature",
        ),
        (
            sfc(
                "SXF_Ver3.0",
                &format!(
                    "{SHEET}/*SXF\n#101 = drawing_sheet_feature('b','3','1','0','0')\nSXF*/\n{line}"
                ),
            ),
            "more than one drawing_sheet_feature",
        ),
        (
            sfc(
                "SXF_Ver3.0",
                "/*SXF\n#100 = drawing_sheet_feature('plan','7','1','0','0')\nSXF*/\n",
            ),
            "sheet type 7",
        ),
        (sfc("SXF_Ver3.0", ""), "no /*SXF ... SXF*/ feature comments"),
        (sfc("SXF_Ver3.0", SHEET), "has nothing this reader draws"),
    ]
    .into_iter()
    .enumerate()
    {
        let error = refused(root, "bad.sfc", &contents, &format!("bad-{index}"));
        assert!(
            error.contains("SXF (SFC) drawing was not converted"),
            "{error}"
        );
        assert!(error.contains(expected), "{expected}: {error}");
    }
    let mut not_draughting = sfc("SXF_Ver3.0", &good);
    let text = String::from_utf8(not_draughting.clone()).unwrap();
    not_draughting = text
        .replace("ASSOCIATIVE_DRAUGHTING", "CONFIG_CONTROL_DESIGN")
        .into_bytes();
    let error = refused(root, "model.sfc", &not_draughting, "model");
    assert!(error.contains("not ASSOCIATIVE_DRAUGHTING"), "{error}");
}

#[test]
fn fractional_sfc_text_codes_are_not_truncated_to_a_valid_anchor_or_direction() {
    let dir = tempfile::tempdir().unwrap();
    let body = r"/*SXF
#1 = layer_feature(\'notes\','1')
#2 = text_font_feature(\'ISO 3098\')
#3 = line_feature('1','1','1','4','10','10','20','10')
#4 = text_string_feature('1','1','1',\'left\','10','20','4','8','0','0','0','1.0','1.0')
#5 = text_string_feature('1','1','1',\'vertical\','10','30','4','8','0','0','0','9','2')
#6 = text_string_feature('1','1','1',\'bad1\','10','40','4','8','0','0','0','1.9','1')
#7 = text_string_feature('1','1','1',\'bad2\','10','50','4','8','0','0','0','9.9','1')
#8 = text_string_feature('1','1','1',\'bad3\','10','60','4','8','0','0','0','2','1.9')
#9 = text_string_feature('1','1','1',\'bad4\','10','70','4','8','0','0','0','2','2.9')
#10 = drawing_sheet_feature(\'paper\','3','1','0','0')
SXF*/
";
    let input = sfc("SXF_Ver3.0", body);
    let output = converted(dir.path(), "codes.sfc", &input, "out");
    let source = &page(&output.manifest)["source_report"];
    assert_eq!(source["partial"], true);
    assert_eq!(source["drawn"]["lines"], 1);
    assert_eq!(source["drawn"]["texts"], 2);
    assert!(output.svg.contains(">left<") && output.svg.contains(">vertical<"));
    assert!(!output.svg.contains(">bad"));
    assert_eq!(source["sfc"]["problem_count"], 4);
    let problems = source["sfc"]["problems"].to_string();
    for expected in [
        "#6: base point 1.9",
        "#7: base point 9.9",
        "#8: direction 1.9",
        "#9: direction 2.9",
    ] {
        assert!(problems.contains(expected), "{problems}");
    }
    let unsupported = &source["unsupported"][0];
    assert!(unsupported["entity"].as_str().unwrap().contains(".DOWN."));
    assert_eq!(unsupported["count"], 1);
}

#[test]
fn sfc_features_that_are_not_drawn_are_reported() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let body = format!(
        "/*SXF\n#10 = layer_feature('a','1')\nSXF*/\n\
         /*SXF\n#20 = sfig_org_feature('survey','2')\nSXF*/\n\
         /*SXF\n#21 = line_feature('1','1','1','4','0','0','1','0')\nSXF*/\n\
         {SHEET}\
         /*SXF\n#110 = line_feature('1','1','1','4','0','0','10','0')\nSXF*/\n\
         /*SXF\n#111 = linear_dim_feature('1','1','1','4')\nSXF*/\n\
         /*SXF\n#112 = mystery_feature('1')\nSXF*/\n\
         /*SXF\n#113 = line_feature('9','99','1','40','0','5','10','5')\nSXF*/\n\
         /*SXF\n#114 = sfig_locate_feature('1','survey','10','10','0','1','1')\nSXF*/\n\
         /*SXF\n#115 = sfig_locate_feature('1','missing','10','10','0','1','1')\nSXF*/\n\
         /*SXF\n#116 = text_string_feature('1','1','1','vertical','10','100','3','3','0','0','0','1','2')\nSXF*/\n\
         /*SXF\n#117 = polyline_feature('1','1','1','4','3',(0,1),(0,1))\nSXF*/\n\
         /*SXF\n#118 = drawing_attribute_feature('name')\nSXF*/\n"
    );
    let result = converted(root, "partial.sfc", &sfc("SXF_Ver3.0", &body), "out");
    let page = page(&result.manifest);
    let source = &page["source_report"];
    assert_eq!(source["partial"], true);
    let added = &source["sfc"];
    let scope = source["verified_scope"].as_str().unwrap();
    assert!(
        scope.contains("dimensions and leaders are not drawn"),
        "{scope}"
    );
    assert!(source.get("callouts").is_none());
    assert_eq!(added["not_drawn"]["linear_dim_feature"], 1);
    assert_eq!(added["not_drawn"]["mystery_feature"], 1);
    assert_eq!(added["not_read"]["drawing_attribute_feature"], 1);
    let problems = added["problems"].to_string();
    for expected in [
        "mystery_feature #112: not a feature this reader knows",
        "line_feature #113: layer 9 is not declared",
        "line_feature #113: colour 99 is not declared",
        "line_feature #113: line width 40 is not declared",
        "sfig_locate_feature #114: subfigure \\\"survey\\\" (sfig_org_feature #20) is in survey coordinates",
        "sfig_locate_feature #115: subfigure \\\"missing\\\" is not defined",
        "polyline_feature #117: 3 points stated, 2 x and 2 y given",
    ] {
        assert!(problems.contains(expected), "{expected}: {problems}");
    }
    assert!(problems.contains("text_string_feature #116: text font 1 is not declared"));
    assert_eq!(added["problem_count"], 8, "{problems}");
    let unsupported = source["unsupported"].to_string();
    assert!(unsupported.contains("LINEAR_DIM_FEATURE"), "{unsupported}");
    assert!(unsupported.contains("MYSTERY_FEATURE"), "{unsupported}");
    let warnings = format!("{} {}", page["warnings"], result.manifest["warnings"]);
    assert!(warnings.contains("text path .DOWN."), "{warnings}");
    assert!(warnings.contains("SFC: mystery_feature #112"), "{warnings}");
    assert!(
        warnings.contains("drawing_attribute_feature(s) (attributes) are not read"),
        "{warnings}"
    );
    assert!(result.svg.contains("(partial preview)</title>"));
    // The drawable lines still draw, the one with bad table numbers black at
    // 0.25 mm without a layer.
    assert_eq!(source["drawn"]["lines"], 2);
}

#[test]
fn sfc_text_and_postfix_definitions_reach_their_own_placements() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Hand-written. 表 ends in the Shift_JIS byte 0x5c, immediately
    // followed by a delimiter in the name and a literal slash in the text.
    let body = r"/*SXF
#1 = layer_feature(\'outline\', '1')
#2 = text_font_feature(\'ISO 3098\')
#3 = line_feature('1','1','1','1','0','0','100','0')
#4 = text_string_feature('1','1','1',\'A,表\\B's\','20','0','8','8','0','0','0','1','1')
#5 = sfig_org_feature(\'表\','1')
#6 = circle_feature('1','1','1','1','0','0','10')
#7 = sfig_org_feature(\'other\','1')
#8 = sfig_locate_feature('1',\'表\','60','30','90','0.5','0.5')
#9 = sfig_locate_feature('1',\'other\','40','20','0','1','1')
#10 = text_string_feature('1','1','1',\'paper\','5','6','3','3','0','0','0','1','1')
SXF*/
/*SXF3 #11 = drawing_attribute_feature(\'\') SXF3*/
/*SXF3.1 #12 = clothoid_feature('1') SXF3.1*/
/*SXF #13 = drawing_sheet_feature(\'A1\','1','1','841','594') SXF*/
";
    let encode = |version: &str| {
        let input = String::from_utf8(sfc(version, body))
            .unwrap()
            .replace("t.sfc", "Ver4.0.sfc");
        let (bytes, _, errors) = encoding_rs::SHIFT_JIS.encode(&input);
        assert!(!errors);
        bytes.into_owned()
    };
    for version in ["3.0", "3.1"] {
        let converted = converted(
            root,
            "quoted.sfc",
            &encode(&format!("SCADEC_API_Ver3.10$${version}")),
            version,
        );
        let source = &page(&converted.manifest)["source_report"];
        assert_eq!(source["sfc"]["version"], version);
        // The library version is reported beside the file version, as written.
        assert_eq!(source["sfc"]["api_version"], "3.10");
        assert_eq!(source["sheet"]["width_mm"], 841.0);
        assert_eq!(source["sheet"]["height_mm"], 594.0);
        assert_eq!(source["drawn"]["lines"], 1);
        assert_eq!(source["drawn"]["circles"], 1);
        assert_eq!(
            source["views"][0]["origin_mm"],
            serde_json::json!([60.0, 30.0])
        );
        assert_eq!(source["views"][0]["scale"], 0.5);
        assert_eq!(source["views"][1]["scale"], 1.0);
        let texts = source["texts"].as_array().unwrap();
        assert_eq!(texts.len(), 2);
        assert_eq!(texts[0]["text"], r"A,表\B's");
        assert_eq!(texts[0]["x_mm"], 60.0);
        assert_eq!(texts[0]["y_mm"], 40.0);
        assert_eq!(texts[0]["height_mm"], 4.0);
        assert_eq!(texts[1]["text"], "paper");
        assert_eq!(texts[1]["x_mm"], 5.0);
        assert_eq!(source["sfc"]["not_read"]["drawing_attribute_feature"], 1);
        assert_eq!(source["sfc"]["not_drawn"]["clothoid_feature"], 1);
        assert_eq!(source["partial"], true);
        assert!(converted.svg.contains("(partial preview)</title>"));
    }
    let bad = refused(
        root,
        "future.sfc",
        &encode("SCADEC_API_Ver3.10$$4.0"),
        "bad",
    );
    assert!(bad.contains("SXF version 4.0"), "{bad}");
}

#[test]
fn composite_members_and_trailing_items_do_not_leak_onto_an_sfc_sheet() {
    let dir = tempfile::tempdir().unwrap();
    let body = r"/*SXF
#1 = layer_feature(\'visible\','1')
#2 = line_feature('1','1','1','1','0','0','200','0')
#3 = composite_curve_org_feature('1','1','1','0')
#4 = line_feature('1','1','1','1','0','0','25','0')
#5 = drawing_sheet_feature(\'paper\','1','1','841','594')
#6 = line_feature('1','1','1','1','0','0','300','0')
SXF*/
";
    let result = converted(
        dir.path(),
        "boundary.sfc",
        &sfc("SCADEC_API_Ver3.10$$3.0", body),
        "out",
    );
    let source = &page(&result.manifest)["source_report"];
    assert_eq!(source["drawn"]["lines"], 1);
    assert!(result.svg.contains(r##"data-source-id="#4""##));
    assert_eq!(source["sfc"]["not_drawn"]["line_feature"], 2);
    assert_eq!(source["partial"], true);
}

#[test]
fn sfc_colour_codes_do_not_depend_on_pre_defined_declarations() {
    let directory = tempfile::tempdir().unwrap();
    let paints = [
        "#000000", "#FF0000", "#00FF00", "#0000FF", "#FFFF00", "#FF00FF", "#00FFFF",
        "#000000", // named white on a white sheet, with a note below
        "#C00080", "#C08040", "#FF8000", "#80C080", "#0080FF", "#8040FF", "#C0C0C0", "#808080",
        "#182262", "#656667", "#FFFFFF", // explicit RGB, including white
    ];
    for (case, names) in [
        "red yellow white",
        "yellow red white",
        "white white red",
        "",
    ]
    .iter()
    .enumerate()
    {
        let mut body = String::from("/*SXF\n");
        for (i, name) in names.split_whitespace().enumerate() {
            let id = i + 1;
            body.push_str(&format!(
                "#{id} = pre_defined_colour_feature(\\'{name}\\')\n"
            ));
        }
        body.push_str(
            r"#40 = user_defined_colour_feature('24','34','98')
#50 = user_defined_colour_feature('101','102','103')
#60 = user_defined_colour_feature('255','255','255')
#70 = layer_feature(\'colours\','1')
#80 = text_font_feature(\'ISO 3098\')
",
        );
        for code in 1..=paints.len() {
            let id = 100 + code;
            body.push_str(&format!(
                "#{id} = line_feature('1','{code}','1','4','10','{code}','20','{code}')\n"
            ));
        }
        body.push_str(
            r"#120 = arc_feature('1','5','1','4','30','30','5','0','0','90')
#121 = text_string_feature('1','2','1',\'red\','10','40','3','7','0','0','0','1','1')
#122 = drawing_sheet_feature(\'paper\','3','1','0','0')
SXF*/
",
        );
        let input = sfc("SXF_Ver3.1", &body);
        let out = format!("case-{case}");
        let result = converted(directory.path(), "codes.sfc", &input, &out);
        let element = |id: usize| {
            let key = format!("data-source-id=\"#{id}\"");
            result.svg.lines().find(|line| line.contains(&key)).unwrap()
        };
        for (i, paint) in paints.iter().enumerate() {
            let line = element(101 + i);
            let expected = format!("stroke=\"{paint}\"");
            assert!(line.contains(&expected), "{names}: {line} expected {paint}");
        }
        assert!(element(120).contains("stroke=\"#FFFF00\""));
        assert!(element(121).contains("fill=\"#FF0000\""));
        let source = &page(&result.manifest)["source_report"];
        assert_eq!(source["sfc"]["problem_count"], 0, "{source}");
        let notes = source["notes"].to_string();
        assert!(notes.contains("pre-defined colour 'white' is drawn black"));
    }
}

#[test]
fn sfc_bad_colour_references_do_not_alias_valid_codes() {
    let directory = tempfile::tempdir().unwrap();
    let body = r"/*SXF
#10 = layer_feature(\'a\','1')
#20 = pre_defined_colour_feature(\'unknown\')
#30 = user_defined_colour_feature('24','34','98')
#40 = user_defined_colour_feature('101','102','103')
#101 = line_feature('1','0','1','4','10','10','20','10')
#102 = line_feature('1','19','1','4','10','20','20','20')
#103 = line_feature('1','2','1','4','10','30','20','30')
#104 = drawing_sheet_feature(\'paper\','3','1','0','0')
SXF*/
";
    let input = sfc("SXF_Ver3.1", body);
    let result = converted(directory.path(), "bad.sfc", &input, "bad");
    let source = &page(&result.manifest)["source_report"];
    let problems = source["sfc"]["problems"].to_string();
    assert_eq!(source["partial"], true);
    for expected in [
        "pre_defined_colour_feature #20",
        "line_feature #101: argument 2 is not a colour number",
        "line_feature #102: colour 19 is not declared",
    ] {
        assert!(problems.contains(expected), "{problems}");
    }
    assert_eq!(result.svg.matches("stroke=\"#000000\"").count(), 2);
    assert_eq!(result.svg.matches("stroke=\"#FF0000\"").count(), 1);
}

#[test]
fn sfc_user_colour_palette_ends_at_256() {
    let directory = tempfile::tempdir().unwrap();
    let mut body = String::from("/*SXF\n#1 = layer_feature(\\'a\\','1')\n");
    for code in 17..=257 {
        let red = code - 17;
        body.push_str(&format!(
            "#{code} = user_defined_colour_feature('{red}','12','34')\n"
        ));
    }
    body.push_str(
        r"#301 = line_feature('1','256','1','4','10','10','20','10')
#302 = line_feature('1','257','1','4','10','20','20','20')
#303 = drawing_sheet_feature(\'paper\','3','1','0','0')
SXF*/
",
    );
    let input = sfc("SXF_Ver3.1", &body);
    let result = converted(directory.path(), "limit.sfc", &input, "limit");
    let problems = page(&result.manifest)["source_report"]["sfc"]["problems"].to_string();
    assert!(problems.contains("user_defined_colour_feature #257"));
    assert!(problems.contains("colour 257 is not declared"));
    assert!(result.svg.contains("stroke=\"#EF0C22\""));
    assert!(result.svg.contains("stroke=\"#000000\""));
}

#[test]
fn only_a_placed_atrf_definition_warns_about_unread_saf_attributes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let body = r"/*SXF
#1 = layer_feature(\'outline\','1')
#2 = line_feature('1','1','1','1','0','0','30','0')
#3 = sfig_org_feature(\'$$ATRF$$42\','3')
#4 = line_feature('1','1','1','1','0','0','15','0')
#5 = sfig_org_feature(\'$$ATRF$$43\','3')
#6 = sfig_locate_feature('1',\'$$ATRF$$42\','60','30','0','1','1')
#7 = line_feature('1','1','1','1','1','1','10','10')
#8 = drawing_sheet_feature(\'plan\','1','1','841','594')
SXF*/";
    let draw = |body: &str, out: &str| converted(root, "ref.sfc", &sfc("SXF_Ver3.0", body), out);
    let base = draw(&body.replace("$$ATRF$$42", "frame"), "base");
    let marked = draw(body, "marked");
    let report = &page(&marked.manifest)["source_report"];
    assert_eq!(report["partial"], true);
    assert_eq!(report["drawn"]["lines"], 2);
    assert_eq!(
        report["drawn"],
        page(&base.manifest)["source_report"]["drawn"]
    );
    assert_eq!(
        report["unsupported"][0]["entity"],
        "ATRF_ATTRIBUTE_REFERENCE"
    );
    assert_eq!(report["unsupported"][0]["count"], 1);
    assert!(
        page(&marked.manifest)["warnings"]
            .to_string()
            .contains("SAF sidecar")
    );
    assert!(
        !page(&base.manifest)["warnings"]
            .to_string()
            .contains("SAF sidecar")
    );
    // Sidecar content is never consulted, even beside the input.
    fs::write(root.join("ref.SAF"), b"not XML").unwrap();
    let beside = draw(body, "beside");
    assert_eq!(marked.svg, beside.svg);
    assert_eq!(page(&marked.manifest), page(&beside.manifest));
}
