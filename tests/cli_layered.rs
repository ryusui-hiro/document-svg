//! `docsvg layered`: layered design assets made from one picture.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap()
}

fn fixture(name: &str) -> String {
    Path::new("tests/fixtures/layered")
        .join(name)
        .display()
        .to_string()
}

fn ok(output: &Output) -> String {
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn json(output: &Output) -> Value {
    serde_json::from_str(&ok(output)).unwrap()
}

fn path(folder: &tempfile::TempDir, name: &str) -> PathBuf {
    folder.path().join(name)
}

fn text(path: &Path) -> String {
    path.display().to_string()
}

#[test]
fn validate_passes_the_fixtures_and_fails_a_broken_document() {
    for name in ["icon/icon.layers.json", "promo/promo.layers.json"] {
        let out = ok(&docsvg(&["layered", "validate", &fixture(name)]));
        assert!(out.contains("inferred structure"), "{out}");
        assert!(!out.contains("not valid"), "{out}");
    }
    let broken = docsvg(&[
        "layered",
        "validate",
        &fixture("invalid/broken.layers.json"),
        "--json",
    ]);
    assert_eq!(broken.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&broken.stdout).unwrap();
    assert_eq!(report["ok"], false);
    let codes: Vec<&str> = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["code"].as_str().unwrap())
        .collect();
    for code in [
        "malformed-xml",
        "external-reference",
        "undefined-asset",
        "undefined-reference",
    ] {
        assert!(codes.contains(&code), "{code}: {codes:?}");
    }
}

#[test]
fn preview_puts_the_source_beside_the_layers() {
    let folder = tempfile::tempdir().unwrap();
    let out = path(&folder, "preview");
    let report = json(&docsvg(&[
        "layered",
        "preview",
        &fixture("promo/promo.layers.json"),
        "--output",
        &text(&out),
        "--json",
    ]));
    for name in [
        "preview.svg",
        "preview.png",
        "layers.svg",
        "layers.png",
        "preview.json",
    ] {
        assert!(out.join(name).exists(), "{name}");
    }
    assert!(report["visualMatch"]["pixels"].as_f64().unwrap() > 0.99);
    assert_eq!(report["composition"]["fully_vectorized"], false);
    assert_eq!(
        report["composition"]["picture_layers"],
        serde_json::json!(["background", "product"])
    );
    assert_eq!(report["review"]["low_confidence_text"][0]["layer"], "price");
}

#[test]
fn edit_writes_a_new_document_and_leaves_the_source_alone() {
    let folder = tempfile::tempdir().unwrap();
    let source = std::fs::read(fixture("promo/promo.png")).unwrap();
    let document = std::fs::read(fixture("promo/promo.layers.json")).unwrap();
    let out = path(&folder, "sale/sale.layers.json");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    let report = json(&docsvg(&[
        "layered",
        "edit",
        &fixture("promo/promo.layers.json"),
        "--output",
        &text(&out),
        "--text",
        "price=¥2,480",
        "--recolor",
        "badge=#ef476f=#118ab2",
        "--move",
        "product=-10,0",
        "--hide",
        "cta",
        "--json",
    ]));
    assert_eq!(report["notes"].as_array().unwrap().len(), 4);
    let edited: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    let layers = edited["layers"].as_array().unwrap();
    let layer = |id: &str| layers.iter().find(|l| l["id"] == id).unwrap().clone();
    assert_eq!(layer("price")["text"]["content"], "¥2,480");
    assert_eq!(layer("badge")["asset"], "badge.edited");
    assert_eq!(layer("cta")["visible"], false);
    assert!(out.parent().unwrap().join("badge.edited.svg").exists());
    assert_eq!(edited["assets"]["badge.edited"]["derivedFrom"], "badge");
    // The edited document validates in its new folder, and the inputs are
    // as they were.
    ok(&docsvg(&["layered", "validate", &text(&out)]));
    assert_eq!(std::fs::read(fixture("promo/promo.png")).unwrap(), source);
    assert_eq!(
        std::fs::read(fixture("promo/promo.layers.json")).unwrap(),
        document
    );
}

#[test]
fn extract_writes_a_part_that_stands_alone() {
    let folder = tempfile::tempdir().unwrap();
    let svg = path(&folder, "ring.svg");
    let png = path(&folder, "ring.png");
    let report = json(&docsvg(&[
        "layered",
        "extract",
        &fixture("icon/icon.layers.json"),
        "--id",
        "ring",
        "--fit",
        "--output",
        &text(&svg),
        "--png",
        &text(&png),
        "--json",
    ]));
    let written = std::fs::read_to_string(&svg).unwrap();
    assert!(written.contains("ring--fill") && written.contains("ring--cut"));
    assert!(!written.contains("ring.svg"));
    assert!(report["part"]["view_box"][2].as_f64().unwrap() < 128.0);
    assert!(std::fs::read(&png).unwrap().starts_with(b"\x89PNG"));
    // The extracted file is checked like any other SVG the CLI reads.
    ok(&docsvg(&["check", &text(&svg)]));
}

#[test]
fn export_reports_what_stays_a_picture() {
    let folder = tempfile::tempdir().unwrap();
    for (name, format) in [
        ("promo.svg", "svg"),
        ("promo.png", "png"),
        ("promo.pptx", "pptx"),
    ] {
        let out = path(&folder, name);
        let report = json(&docsvg(&[
            "layered",
            "export",
            &fixture("promo/promo.layers.json"),
            "--output",
            &text(&out),
            "--json",
        ]));
        assert!(out.exists(), "{name}");
        assert_eq!(report["format"], format);
        assert_eq!(report["fully_vectorized"], false, "{name}");
        let pictures: Vec<&str> = report["picture_layers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(pictures.contains(&"product"), "{name}: {pictures:?}");
        if format == "pptx" {
            assert!(report["office"]["text_boxes"].as_u64().unwrap() >= 2);
            let notes = report["notes"].to_string();
            assert!(notes.contains("picture objects"), "{notes}");
            assert!(!notes.contains("nothing stayed a picture"), "{notes}");
        }
    }
    // Never over an existing file.
    let again = docsvg(&[
        "layered",
        "export",
        &fixture("promo/promo.layers.json"),
        "--output",
        &text(&path(&folder, "promo.svg")),
    ]);
    assert!(!again.status.success());
    // Tracing the only picture leaves vector art.
    let out = path(&folder, "icon.svg");
    let report = json(&docsvg(&[
        "layered",
        "export",
        &fixture("icon/icon.layers.json"),
        "--output",
        &text(&out),
        "--trace",
        "spark",
        "--json",
    ]));
    assert_eq!(report["fully_vectorized"], true);
}

#[test]
fn import_keeps_source_structure_apart_from_inferred_structure() {
    let folder = tempfile::tempdir().unwrap();
    let svg = path(&folder, "svg");
    let report = json(&docsvg(&[
        "layered",
        "import",
        &fixture("icon/icon.reference.svg"),
        "--output",
        &text(&svg),
        "--json",
    ]));
    assert_eq!(report["structure"], "source-derived");
    assert!(svg.join("source.svg").exists());
    ok(&docsvg(&[
        "layered",
        "validate",
        &text(&svg.join("layers.json")),
    ]));

    let png = path(&folder, "png");
    let report = json(&docsvg(&[
        "layered",
        "import",
        &fixture("icon/icon.png"),
        "--output",
        &text(&png),
        "--adapter",
        "fake",
        "--json",
    ]));
    assert_eq!(report["structure"], "inferred");
    assert_eq!(
        std::fs::read(png.join("source.png")).unwrap(),
        std::fs::read(fixture("icon/icon.png")).unwrap()
    );
    let review = json(&docsvg(&[
        "layered",
        "review",
        &text(&png.join("layers.json")),
    ]));
    assert!(!review["inferred_layers"].as_array().unwrap().is_empty());
    let evaluation = json(&docsvg(&[
        "layered",
        "evaluate",
        &text(&png.join("layers.json")),
        "--reference",
        &fixture("icon/icon.layers.json"),
        "--editing-seconds",
        "30",
    ]));
    assert!(evaluation["visual_match"]["pixels"].as_f64().unwrap() > 0.9);
    assert!(evaluation["separation"]["mean_iou"].as_f64().unwrap() > 0.0);
    assert_eq!(evaluation["editing_seconds"], 30.0);

    // A document the converter reads keeps the groups it drew, labelled as
    // a document's.
    let deck = path(&folder, "deck");
    let report = json(&docsvg(&[
        "layered",
        "import",
        "tests/fixtures/sample_strict.pptx",
        "--output",
        &text(&deck),
        "--json",
    ]));
    assert_eq!(report["structure"], "source-derived");
    assert!(report["notes"].to_string().contains("converter"));
    let document: Value =
        serde_json::from_str(&std::fs::read_to_string(deck.join("layers.json")).unwrap()).unwrap();
    assert_eq!(document["source"]["kind"], "document");

    let flat = path(&folder, "flat");
    let report = json(&docsvg(&[
        "layered",
        "import",
        &fixture("icon/icon.png"),
        "--output",
        &text(&flat),
        "--json",
    ]));
    assert_eq!(report["structure"], "flat");
    // A structure adapter does not apply to a source with its own groups.
    assert!(
        !docsvg(&[
            "layered",
            "import",
            &fixture("icon/icon.reference.svg"),
            "--output",
            &text(&path(&folder, "x")),
            "--adapter",
            "fake",
        ])
        .status
        .success()
    );
}

#[test]
fn schema_prints_the_versioned_schema() {
    let schema = json(&docsvg(&["layered", "schema"]));
    assert_eq!(
        schema["$id"],
        "https://ryusui-hiro.github.io/document-svg/schemas/layer-asset-1.0.schema.json"
    );
}
