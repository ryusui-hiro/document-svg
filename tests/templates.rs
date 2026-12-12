//! Production templates: bindings by type and locale, missing and long
//! data, per-channel layout, determinism, regeneration by record id,
//! asset dependencies, provenance and the capability split.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine;
use document_svg::templates::{
    CopySet, DataKind, FieldSource, Manifest, NoCopy, OutputEntry, RenderOptions, Status,
    check_records, check_template, fill, instantiate, parse_template, read_data, render_files,
};
use document_svg::visual_spec::{OutputFormat, Severity, has_errors};
use serde_json::Value;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/templates")
}

fn template_path() -> PathBuf {
    fixtures().join("product-card.template.json")
}

fn copy() -> CopySet {
    CopySet::from_json(&std::fs::read_to_string(fixtures().join("copy.json")).unwrap()).unwrap()
}

fn render_svg(output: &Path) -> Manifest {
    render_files(
        &template_path(),
        &fixtures().join("products.csv"),
        output,
        &RenderOptions {
            formats: vec![OutputFormat::Svg],
            ..RenderOptions::default()
        },
        &copy(),
    )
    .unwrap()
}

fn entry<'a>(manifest: &'a Manifest, record: &str, channel: &str) -> &'a OutputEntry {
    manifest
        .outputs
        .iter()
        .find(|entry| entry.record_id == record && entry.channel == channel)
        .unwrap_or_else(|| panic!("no entry for {record} {channel}"))
}

fn sidecar(output: &Path, record: &str, channel: &str) -> Value {
    let text = std::fs::read_to_string(output.join(record).join(format!("{channel}.sidecar.json")))
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn text_of(sidecar: &Value, id: &str) -> Option<String> {
    sidecar["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|element| element["id"] == id)
        .and_then(|element| element["text"].as_str().map(str::to_owned))
}

#[test]
fn names_prices_and_codes_match_the_input_by_the_formatting_rules() {
    let folder = tempfile::tempdir().unwrap();
    let manifest = render_svg(folder.path());
    assert_eq!(manifest.summary.failed, 0, "{:#?}", manifest.outputs);
    assert_eq!(manifest.summary.written, 12);
    let expected = [
        (
            "A-100",
            "有機緑茶 ティーバッグ 20包",
            "¥1,980",
            "A-100 · 0.04 kg",
            "発売日 2026年4月1日",
        ),
        (
            "B-200",
            "Ceramic Pour-Over Coffee Dripper Set with an Extra-Long Product Name That Has to Wrap",
            "$34.50",
            "B-200 · 1.25 kg",
            "発売日 2026年11月20日",
        ),
        (
            "C-300",
            "シュトーレン Stollen",
            "€1,234.50",
            "C-300 · 0.75 kg",
            "発売日 2026年12月1日",
        ),
    ];
    for (record, name, price, code, release) in expected {
        for channel in ["a4", "square", "slide"] {
            let sidecar = sidecar(folder.path(), record, channel);
            assert_eq!(
                text_of(&sidecar, "name").as_deref(),
                Some(name),
                "{record} {channel}"
            );
            assert_eq!(
                text_of(&sidecar, "price").as_deref(),
                Some(price),
                "{record} {channel}"
            );
            assert_eq!(
                text_of(&sidecar, "sku").as_deref(),
                Some(code),
                "{record} {channel}"
            );
            assert_eq!(text_of(&sidecar, "release").as_deref(), Some(release));
            let svg =
                std::fs::read_to_string(folder.path().join(record).join(format!("{channel}.svg")))
                    .unwrap();
            assert!(svg.contains(price), "{record} {channel}: {price}");
        }
    }
    // The input as read is in the sidecar beside the text drawn from it.
    let card = sidecar(folder.path(), "A-100", "square");
    assert_eq!(card["data"]["record"]["price"], "1980");
    assert_eq!(card["data"]["record"]["currency"], "JPY");
    assert_eq!(card["data"]["fields"]["price"]["text"], "¥1,980");
    assert_eq!(card["data"]["template"]["revision"], "2026.12-1");
    assert_eq!(card["lang"], "ja");
}

#[test]
fn the_same_inputs_give_the_same_files() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let options = RenderOptions {
        records: vec!["A-100".into(), "C-300".into()],
        ..RenderOptions::default()
    };
    for folder in [first.path(), second.path()] {
        render_files(
            &template_path(),
            &fixtures().join("products.csv"),
            folder,
            &options,
            &copy(),
        )
        .unwrap();
    }
    let mut compared = 0;
    for record in ["A-100", "C-300"] {
        for entry in std::fs::read_dir(first.path().join(record)).unwrap() {
            let name = entry.unwrap().file_name();
            let a = std::fs::read(first.path().join(record).join(&name)).unwrap();
            let b = std::fs::read(second.path().join(record).join(&name)).unwrap();
            assert!(a == b, "{record}/{} differs", name.to_string_lossy());
            compared += 1;
        }
    }
    // svg, png, pdf, sidecar, spec and report for three channels, and svg,
    // pptx, sidecar, spec and report for the slide, for two records.
    assert_eq!(compared, 2 * (3 * 6 + 5));
    assert_eq!(
        std::fs::read(first.path().join("manifest.json")).unwrap(),
        std::fs::read(second.path().join("manifest.json")).unwrap()
    );
}

#[test]
fn long_text_missing_data_line_breaks_odd_characters_and_missing_pictures_are_reported() {
    let folder = tempfile::tempdir().unwrap();
    let manifest = render_svg(folder.path());
    // A long name: reported as longer than the field allows, cut (and
    // listed) where the banner's rule says so, and drawn in full elsewhere.
    let banner = entry(&manifest, "B-200", "banner");
    assert_eq!(banner.truncated.len(), 1);
    assert_eq!(banner.truncated[0].element, "name");
    assert_eq!(banner.truncated[0].kept, 27);
    assert!(
        text_of(&sidecar(folder.path(), "B-200", "banner"), "name")
            .unwrap()
            .ends_with('…')
    );
    assert!(
        banner
            .diagnostics
            .iter()
            .any(|d| d.code == "field-too-long")
    );
    assert!(banner.has_findings());
    // Four features where three fit: the fourth is listed as dropped.
    let a4 = entry(&manifest, "B-200", "a4");
    let beyond: Vec<_> = a4
        .dropped
        .iter()
        .filter(|d| d.kind == "beyond-max")
        .collect();
    assert_eq!(beyond.len(), 1, "{:?}", a4.dropped);
    assert!(beyond[0].reason.contains("item 4"));
    let drawn = sidecar(folder.path(), "B-200", "a4");
    assert_eq!(
        text_of(&drawn, "feature-3").as_deref(),
        Some("• Includes 40 paper filters")
    );
    assert!(text_of(&drawn, "feature-4").is_none());
    // The picture is missing: a placeholder is drawn and the entry says so.
    assert_eq!(a4.unresolved_assets, ["photo"]);
    assert!(
        a4.assets
            .iter()
            .any(|asset| asset.id == "photo" && !asset.resolved)
    );
    // A line break in the data is a line break in the drawing.
    let note = drawn["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|element| element["id"] == "note")
        .unwrap();
    assert_eq!(
        note["lines"],
        serde_json::json!(["Handle with care.", "Not for stovetop use."])
    );
    // A character no font has is kept in the text and listed.
    let stollen = entry(&manifest, "C-300", "square");
    let svg = std::fs::read_to_string(folder.path().join("C-300/square.svg")).unwrap();
    assert!(svg.contains('\u{378}'));
    assert!(
        stollen
            .missing_glyphs
            .iter()
            .any(|missing| missing.codepoints.contains(&"U+0378".to_owned())),
        "{:?}",
        stollen.missing_glyphs
    );
    // A record without features has no feature list, and says why.
    assert!(
        stollen
            .dropped
            .iter()
            .any(|dropped| dropped.element == "features" && dropped.kind == "condition")
    );
}

#[test]
fn records_with_missing_or_unreadable_values_are_not_drawn_and_say_why() {
    let folder = tempfile::tempdir().unwrap();
    let manifest = render_files(
        &template_path(),
        &fixtures().join("products-broken.csv"),
        folder.path(),
        &RenderOptions {
            channels: vec!["square".into()],
            formats: vec![OutputFormat::Svg],
            ..RenderOptions::default()
        },
        &NoCopy,
    )
    .unwrap();
    let codes = |record: &str| -> Vec<String> {
        entry(&manifest, record, "square")
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| d.code.clone())
            .collect()
    };
    assert_eq!(codes("X-1"), ["missing-field"]);
    assert_eq!(codes("X-2"), ["invalid-value"]);
    assert!(
        entry(&manifest, "X-2", "square").diagnostics[0]
            .message
            .contains("thousands separators")
    );
    assert_eq!(codes("X-3"), ["duplicate-record"]);
    assert_eq!(codes("x-3"), ["duplicate-record"]);
    assert_eq!(codes("X 5"), ["invalid-record-id"]);
    for failed in ["X-1", "X-2", "X-3", "x-3", "X 5"] {
        let entry = entry(&manifest, failed, "square");
        assert_eq!(entry.status, Status::Failed);
        assert!(entry.files.is_empty());
    }
    assert!(!folder.path().join("X-3").exists() && !folder.path().join("x-3").exists());
    let fine = entry(&manifest, "X-4", "square");
    assert_eq!(fine.status, Status::Written);
    // Optional fields the channel draws but the record lacks.
    assert!(
        fine.missing_fields.contains(&"weight".to_owned()),
        "{:?}",
        fine.missing_fields
    );
    assert!(fine.defaulted_fields.is_empty());
    assert_eq!(manifest.summary.failed, 5);
}

#[test]
fn every_channel_has_its_own_size_layout_and_left_out_elements() {
    let folder = tempfile::tempdir().unwrap();
    let manifest = render_svg(folder.path());
    let sizes: BTreeMap<&str, ([f64; 2], &str)> = manifest
        .channels
        .iter()
        .map(|channel| {
            (
                channel.id.as_str(),
                (channel.canvas, channel.units.as_str()),
            )
        })
        .collect();
    assert_eq!(sizes["a4"], ([210.0, 297.0], "mm"));
    assert_eq!(sizes["banner"], ([1200.0, 400.0], "px"));
    assert_eq!(sizes["square"], ([1080.0, 1080.0], "px"));
    assert_eq!(sizes["slide"], ([1280.0, 720.0], "px"));
    let a4 = sidecar(folder.path(), "A-100", "a4");
    assert_eq!(a4["units"], "mm");
    assert!((a4["canvas"]["width_pt"].as_f64().unwrap() - 595.28).abs() < 0.01);
    let banner = entry(&manifest, "A-100", "banner");
    let hidden: Vec<&str> = banner
        .dropped
        .iter()
        .filter(|dropped| dropped.kind == "hidden")
        .map(|dropped| dropped.element.as_str())
        .collect();
    assert_eq!(hidden, ["release", "features", "note"]);
    assert!(text_of(&sidecar(folder.path(), "A-100", "banner"), "release").is_none());
    // The square lays the features out in a row, the A4 in a column.
    let frame = |sidecar: &Value, id: &str| -> Value {
        sidecar["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|element| element["id"] == id)
            .unwrap()["frame"]
            .clone()
    };
    let square = sidecar(folder.path(), "A-100", "square");
    assert_eq!(
        frame(&square, "feature-1")["y"],
        frame(&square, "feature-2")["y"]
    );
    assert_eq!(frame(&a4, "feature-1")["x"], frame(&a4, "feature-2")["x"]);
    assert!(frame(&a4, "feature-2")["y"].as_f64() > frame(&a4, "feature-1")["y"].as_f64());
    // Shown only when the record says so.
    assert!(text_of(&square, "sale").is_some());
    assert!(text_of(&sidecar(folder.path(), "B-200", "square"), "sale").is_none());
}

fn copy_fixtures(to: &Path) {
    for name in ["product-card.template.json", "products.csv", "copy.json"] {
        std::fs::copy(fixtures().join(name), to.join(name)).unwrap();
    }
    for folder in ["images", "assets"] {
        std::fs::create_dir_all(to.join(folder)).unwrap();
        for entry in std::fs::read_dir(fixtures().join(folder)).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), to.join(folder).join(entry.file_name())).unwrap();
        }
    }
}

#[test]
fn a_changed_record_redraws_only_its_own_outputs() {
    let work = tempfile::tempdir().unwrap();
    copy_fixtures(work.path());
    let output = work.path().join("out");
    let template = work.path().join("product-card.template.json");
    let data = work.path().join("products.csv");
    let options = RenderOptions {
        formats: vec![OutputFormat::Svg],
        incremental: true,
        ..RenderOptions::default()
    };
    let first = render_files(&template, &data, &output, &options, &copy()).unwrap();
    assert_eq!(first.summary.written, 12);
    let before_a = std::fs::read(output.join("A-100/square.svg")).unwrap();
    let modified_a = std::fs::metadata(output.join("A-100/square.svg"))
        .unwrap()
        .modified()
        .unwrap();

    // Change B-200's price and move it to the end of the file.
    let text = std::fs::read_to_string(&data).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    let b_start = lines
        .iter()
        .position(|line| line.starts_with("B-200"))
        .unwrap();
    let b_rows: Vec<String> = lines
        .drain(b_start..b_start + 2)
        .map(str::to_owned)
        .collect();
    let changed = b_rows[0].replace(",34.5,USD,", ",39.95,USD,");
    let mut rows: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
    rows.push(changed);
    rows.push(b_rows[1].clone());
    std::fs::write(&data, rows.join("\n") + "\n").unwrap();

    let second = render_files(&template, &data, &output, &options, &copy()).unwrap();
    for entry in &second.outputs {
        let expected = if entry.record_id == "B-200" {
            Status::Written
        } else {
            Status::Unchanged
        };
        assert_eq!(
            entry.status, expected,
            "{} {}",
            entry.record_id, entry.channel
        );
    }
    assert_eq!(second.summary.written, 4);
    assert_eq!(second.summary.unchanged, 8);
    assert_eq!(
        std::fs::read(output.join("A-100/square.svg")).unwrap(),
        before_a
    );
    assert_eq!(
        std::fs::metadata(output.join("A-100/square.svg"))
            .unwrap()
            .modified()
            .unwrap(),
        modified_a
    );
    let b = std::fs::read_to_string(output.join("B-200/square.svg")).unwrap();
    assert!(b.contains("$39.95") && !b.contains("$34.50"));
    for record in ["A-100", "C-300"] {
        let other = std::fs::read_to_string(output.join(record).join("square.svg")).unwrap();
        assert!(!other.contains("$39.95"), "{record}");
    }
    // A picture that changes on disk redraws the records that show it.
    let picture = work.path().join("images/tea.svg");
    let svg = std::fs::read_to_string(&picture)
        .unwrap()
        .replace("#7cb342", "#558b2f");
    std::fs::write(&picture, svg).unwrap();
    let third = render_files(&template, &data, &output, &options, &copy()).unwrap();
    for entry in &third.outputs {
        let expected = if entry.record_id == "B-200" {
            Status::Unchanged
        } else {
            Status::Written
        };
        assert_eq!(
            entry.status, expected,
            "{} {}",
            entry.record_id, entry.channel
        );
    }
    // Only one record asked for: the others keep their entries, skipped.
    let only = render_files(
        &template,
        &data,
        &output,
        &RenderOptions {
            records: vec!["C-300".into()],
            channels: vec!["square".into()],
            formats: vec![OutputFormat::Svg],
            incremental: false,
        },
        &copy(),
    )
    .unwrap();
    assert_eq!(only.summary.written, 1);
    assert_eq!(only.summary.skipped, 11);
    assert!(
        only.outputs
            .iter()
            .filter(|entry| entry.status == Status::Skipped)
            .all(|entry| entry.up_to_date == Some(true))
    );
    // A record removed from the data is listed as stale, its files kept.
    let text = std::fs::read_to_string(&data).unwrap();
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| !line.starts_with("C-300"))
        .collect();
    std::fs::write(&data, kept.join("\n") + "\n").unwrap();
    let fourth = render_files(&template, &data, &output, &options, &copy()).unwrap();
    assert_eq!(fourth.stale.len(), 4);
    assert!(fourth.stale.iter().all(|entry| entry.record_id == "C-300"));
    assert!(output.join("C-300/square.svg").is_file());
}

#[test]
fn pictures_keep_their_transform_clip_and_gradient() {
    let folder = tempfile::tempdir().unwrap();
    render_files(
        &template_path(),
        &fixtures().join("products.csv"),
        folder.path(),
        &RenderOptions {
            records: vec!["A-100".into()],
            channels: vec!["square".into()],
            formats: vec![OutputFormat::Svg, OutputFormat::Png],
            ..RenderOptions::default()
        },
        &copy(),
    )
    .unwrap();
    let original = std::fs::read(fixtures().join("images/tea.svg")).unwrap();
    let svg = std::fs::read_to_string(folder.path().join("A-100/square.svg")).unwrap();
    let embedded: Vec<Vec<u8>> = svg
        .split("data:image/svg+xml;base64,")
        .skip(1)
        .map(|rest| {
            let end = rest.find('"').unwrap();
            base64::engine::general_purpose::STANDARD
                .decode(&rest[..end])
                .unwrap()
        })
        .collect();
    assert!(
        embedded.contains(&original),
        "the photo is embedded byte for byte, with its gradients, clip path and transforms"
    );
    let text = String::from_utf8(original).unwrap();
    for dependency in [
        "<linearGradient",
        "<radialGradient",
        "<clipPath",
        "clip-path=\"url(#cup-clip)\"",
        "transform=",
    ] {
        assert!(text.contains(dependency), "{dependency}");
    }
    // Drawn, the gradient runs from light at the top to dark at the bottom
    // of the photo frame (40, 120, 1000 × 520 px).
    let png = image::open(folder.path().join("A-100/square.png"))
        .unwrap()
        .to_rgb8();
    let brightness = |x: u32, y: u32| -> u32 {
        let pixel = png.get_pixel(x, y);
        u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2])
    };
    assert!(brightness(60, 130) > brightness(60, 630) + 100);
    // The manifest names the picture, the field it came from and its hash.
    let manifest: Manifest = serde_json::from_str(
        &std::fs::read_to_string(folder.path().join("manifest.json")).unwrap(),
    )
    .unwrap();
    let photo = entry(&manifest, "A-100", "square")
        .assets
        .iter()
        .find(|asset| asset.id == "photo")
        .unwrap()
        .clone();
    assert_eq!(photo.field.as_deref(), Some("image"));
    assert_eq!(
        photo.sha256.as_deref(),
        Some(document_svg::templates::sha256_hex(text.as_bytes()).as_str())
    );
}

#[test]
fn pictures_only_and_editable_outputs_are_kept_apart() {
    let folder = tempfile::tempdir().unwrap();
    let manifest = render_files(
        &template_path(),
        &fixtures().join("products.csv"),
        folder.path(),
        &RenderOptions {
            records: vec!["A-100".into()],
            ..RenderOptions::default()
        },
        &copy(),
    )
    .unwrap();
    let keeps: BTreeMap<&str, &str> = manifest
        .capabilities
        .iter()
        .map(|capability| (capability.format.as_str(), capability.keeps.as_str()))
        .collect();
    assert_eq!(keeps["svg"], "editable");
    assert_eq!(keeps["pptx"], "editable");
    assert_eq!(keeps["png"], "appearance");
    assert_eq!(keeps["pdf"], "appearance");
    let slide = entry(&manifest, "A-100", "slide");
    let pptx = slide
        .formats
        .iter()
        .find(|format| format.format == OutputFormat::Pptx)
        .unwrap();
    assert_eq!(pptx.keeps, "editable");
    assert!(pptx.editable.text >= 5, "{:?}", pptx.editable);
    let a4 = entry(&manifest, "A-100", "a4");
    let pdf = a4
        .formats
        .iter()
        .find(|format| format.format == OutputFormat::Pdf)
        .unwrap();
    assert_eq!(pdf.keeps, "appearance");
    assert_eq!(pdf.editable.text, 0);
    assert_eq!(pdf.editable.pictures, 1);
    assert!(folder.path().join("A-100/slide.pptx").is_file());
    assert!(!folder.path().join("A-100/slide.png").exists());
}

#[test]
fn generated_copy_is_marked_and_cannot_fill_prices() {
    let folder = tempfile::tempdir().unwrap();
    let manifest = render_svg(folder.path());
    assert_eq!(
        manifest.copy.as_deref(),
        Some("fake-copywriter (fixed answers, no model)")
    );
    let a = entry(&manifest, "A-100", "square");
    assert_eq!(a.generated_fields, ["tagline"]);
    let card = sidecar(folder.path(), "A-100", "square");
    assert_eq!(card["data"]["fields"]["tagline"]["source"], "generated");
    assert_eq!(card["data"]["fields"]["price"]["source"], "data");
    assert!(card["data"]["record"].get("tagline").is_none());
    assert_eq!(
        text_of(&card, "tagline").as_deref(),
        Some("朝の一杯に、すっきりした香り。")
    );
    // The data's own tagline wins over a candidate.
    let b = entry(&manifest, "B-200", "square");
    assert!(b.generated_fields.is_empty());
    assert_eq!(
        text_of(&sidecar(folder.path(), "B-200", "square"), "tagline").as_deref(),
        Some("Slow mornings, better coffee.")
    );
    // A template that would let a model write a price is refused.
    let mut template = parse_template(&std::fs::read_to_string(template_path()).unwrap()).unwrap();
    template.fields.get_mut("price").unwrap().source = FieldSource::Generated;
    let findings = check_template(&template);
    assert!(
        findings
            .iter()
            .any(|f| f.code == "invalid-field" && f.path == "/fields/price")
    );
}

#[test]
fn the_template_is_checked_before_anything_is_drawn() {
    let text = std::fs::read_to_string(template_path()).unwrap();
    let template = parse_template(&text).unwrap();
    let findings = check_template(&template);
    assert!(!has_errors(&findings), "{findings:#?}");

    let mut broken: Value = serde_json::from_str(&text).unwrap();
    broken["spec"]["elements"][3]["text"] = Value::String("{{nmae}}".into());
    broken["rules"]["feature"]["repeat"]["field"] = Value::String("name".into());
    broken["channels"]["banner"]["hide"] = serde_json::json!(["nowhere"]);
    broken["spec"]["elements"][5]["text"] = Value::String("{{item}}".into());
    let broken = parse_template(&broken.to_string()).unwrap();
    let findings = check_template(&broken);
    let has = |code: &str, path: &str| findings.iter().any(|f| f.code == code && f.path == path);
    assert!(
        has("undefined-field", "/spec/elements/3/text"),
        "{findings:#?}"
    );
    assert!(has("invalid-rule", "/rules/feature/repeat"));
    assert!(has("undefined-id", "/channels/banner/hide"));
    assert!(has("invalid-binding", "/spec/elements/5/text"));

    let refused = parse_template(r#"{"template_version": "1.0", "id": "x"}"#).unwrap_err();
    assert_eq!(refused[0].code, "schema");

    // Checking records finds what drawing would, without drawing.
    let rows = read_data(
        &std::fs::read_to_string(fixtures().join("products-broken.csv")).unwrap(),
        DataKind::Csv,
    )
    .unwrap();
    let findings = check_records(&template, &rows, &NoCopy);
    assert!(
        findings
            .iter()
            .any(|f| f.code == "missing-field" && f.severity == Severity::Error)
    );
    assert!(findings.iter().any(|f| f.code == "invalid-value"));
}

#[test]
fn json_records_fill_the_same_template() {
    let text = std::fs::read_to_string(template_path()).unwrap();
    let template = parse_template(&text).unwrap();
    let rows = read_data(
        r#"[{"sku": "J-1", "name": "Matcha 抹茶", "price": 12.5, "currency": "usd",
             "features": ["Stone-ground", "Ceremonial grade"], "on_sale": false,
             "release": "2027-01-15", "weight": 0.1}]"#,
        DataKind::Json,
    )
    .unwrap();
    let (filled, problems) = fill(&template, &rows.records[0], &NoCopy);
    assert!(!has_errors(&problems), "{problems:#?}");
    let instance = instantiate(&template, "slide", &filled).unwrap();
    let text = |id: &str| {
        instance
            .spec
            .find(id)
            .and_then(|element| element.text.clone())
    };
    assert_eq!(text("price").as_deref(), Some("$12.50"));
    assert_eq!(text("feature-2").as_deref(), Some("• Ceremonial grade"));
    assert_eq!(text("sku").as_deref(), Some("J-1 · 0.10 kg"));
    assert_eq!(instance.missing_fields, ["image"]);
    assert!(instance.spec.find("sale").is_none());
    assert!(instance.bound_assets.contains_key("photo"));
}

#[test]
fn the_cli_renders_checks_and_prints_the_schema() {
    let folder = tempfile::tempdir().unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["template", "render"])
        .arg(template_path())
        .arg("--data")
        .arg(fixtures().join("products.csv"))
        .arg("--copy")
        .arg(fixtures().join("copy.json"))
        .arg("--output")
        .arg(folder.path())
        .args([
            "--channel",
            "square,banner",
            "--record",
            "A-100",
            "--format",
            "svg",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manifest: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(manifest["summary"]["written"], 2);
    assert!(folder.path().join("A-100/square.svg").is_file());
    assert!(!folder.path().join("A-100/a4.svg").exists());

    // --strict fails when an output lost or could not draw something.
    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["template", "render"])
        .arg(template_path())
        .arg("--data")
        .arg(fixtures().join("products.csv"))
        .arg("--output")
        .arg(folder.path())
        .args([
            "--record",
            "B-200",
            "--channel",
            "banner",
            "--format",
            "svg",
            "--strict",
        ])
        .output()
        .unwrap();
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("B-200 banner") && stderr.contains("--strict"),
        "{stderr}"
    );

    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["template", "check"])
        .arg(template_path())
        .arg("--data")
        .arg(fixtures().join("products-broken.csv"))
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("missing-field"));

    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["template", "schema"])
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        document_svg::templates::SCHEMA
    );
}

/// Every key the fixture uses is in the schema, at the top level and in
/// fields, rules and channels.
#[test]
fn the_schema_names_every_key_the_fixture_uses() {
    let schema: Value = serde_json::from_str(document_svg::templates::SCHEMA).unwrap();
    let fixture: Value =
        serde_json::from_str(&std::fs::read_to_string(template_path()).unwrap()).unwrap();
    let keys = |value: &Value| -> Vec<String> {
        value
            .as_object()
            .map(|object| object.keys().cloned().collect())
            .unwrap_or_default()
    };
    let defined = |pointer: &str| keys(&schema.pointer(pointer).unwrap()["properties"]);
    for key in keys(&fixture) {
        assert!(defined("").contains(&key), "{key}");
    }
    for field in fixture["fields"].as_object().unwrap().values() {
        for key in keys(field) {
            assert!(defined("/$defs/field").contains(&key), "field {key}");
        }
    }
    for channel in fixture["channels"].as_object().unwrap().values() {
        for key in keys(channel) {
            assert!(defined("/$defs/channel").contains(&key), "channel {key}");
        }
    }
    for rule in fixture["rules"].as_object().unwrap().values() {
        for key in keys(rule) {
            assert!(defined("/$defs/rule").contains(&key), "rule {key}");
        }
    }
}

fn draw(svg: &[u8]) -> resvg::tiny_skia::Pixmap {
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default()).unwrap();
    let size = tree.size().to_int_size();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height()).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::default(),
        &mut pixmap.as_mut(),
    );
    pixmap
}

#[test]
fn an_element_cut_out_of_a_drawing_keeps_its_transform_clip_and_gradient() {
    let source = std::fs::read(fixtures().join("brand-sheet.svg")).unwrap();
    let asset = document_svg::templates::extract_asset(&source, "badge").unwrap();
    let ids: Vec<&str> = asset.dependencies.iter().map(|d| d.id.as_str()).collect();
    for wanted in ["badge-clip", "badge-fill", "base-stops", "dots"] {
        assert!(ids.contains(&wanted), "{wanted} in {ids:?}");
    }
    assert!(!asset.svg.contains("unused-glow") && !asset.svg.contains("header"));
    assert_eq!(asset.transforms, ["translate(200 100) scale(2)"]);
    assert_eq!(asset.wrapped_in, 1);
    assert_eq!(asset.styles, 1);
    assert!(asset.external.is_empty() && asset.missing.is_empty());
    assert!(asset.svg.contains(r#"opacity="0.9""#) && asset.svg.contains(r##"fill="#333333""##));
    let [x, y, width, height] = asset.view_box;
    assert!(
        x >= 200.0 && y >= 100.0 && x + width <= 360.0 && y + height <= 260.0,
        "{:?}",
        asset.view_box
    );

    // Drawn on its own, it looks as it does in the drawing.
    let whole = draw(&source);
    let alone = draw(asset.svg.as_bytes());
    let (left, top) = (x.round() as u32, y.round() as u32);
    let mut differing = 0;
    for row in 0..alone.height() {
        for column in 0..alone.width() {
            let a = alone.pixel(column, row).unwrap();
            let b = whole.pixel(column + left, row + top).unwrap();
            let gap = [
                a.red().abs_diff(b.red()),
                a.green().abs_diff(b.green()),
                a.blue().abs_diff(b.blue()),
                a.alpha().abs_diff(b.alpha()),
            ];
            differing += usize::from(gap.iter().any(|value| *value > 2));
        }
    }
    let total = (alone.width() * alone.height()) as usize;
    assert!(
        differing * 100 < total,
        "{differing} of {total} pixels differ"
    );
    assert!(alone.pixels().iter().any(|pixel| pixel.alpha() > 0));

    // A template shows the cut-out like any other picture.
    let work = tempfile::tempdir().unwrap();
    copy_fixtures(work.path());
    std::fs::write(work.path().join("images/badge.svg"), &asset.svg).unwrap();
    std::fs::write(
        work.path().join("one.csv"),
        "sku,name,price,currency,image\nZ-1,Badge,500,JPY,images/badge.svg\n",
    )
    .unwrap();
    let manifest = render_files(
        &work.path().join("product-card.template.json"),
        &work.path().join("one.csv"),
        &work.path().join("out"),
        &RenderOptions {
            channels: vec!["square".into()],
            formats: vec![OutputFormat::Svg],
            ..RenderOptions::default()
        },
        &NoCopy,
    )
    .unwrap();
    let entry = entry(&manifest, "Z-1", "square");
    assert!(entry.unresolved_assets.is_empty());
    let svg = std::fs::read_to_string(work.path().join("out/Z-1/square.svg")).unwrap();
    let encoded = base64::engine::general_purpose::STANDARD.encode(asset.svg.as_bytes());
    assert!(svg.contains(&encoded));

    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["template", "extract"])
        .arg(fixtures().join("brand-sheet.svg"))
        .args(["--id", "badge", "--output"])
        .arg(work.path().join("cli-badge.svg"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(work.path().join("cli-badge.svg")).unwrap(),
        asset.svg
    );
}
