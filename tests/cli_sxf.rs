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
