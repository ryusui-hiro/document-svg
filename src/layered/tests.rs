use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::adapter::{DecomposeRequest, FakeAdapter, LayerAdapter, RecordedAdapter, propose};
use super::import::ImportSource;
use super::*;

fn fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/layered")
        .join(path)
}

fn open(path: &str) -> LayeredAsset {
    LayeredAsset::open(&fixture(path), &Limits::default()).unwrap()
}

fn pixels(svg: &str, width: u32, height: u32) -> image::RgbaImage {
    let png = render_png(svg, width, height, &Limits::default()).unwrap();
    crate::similarity::decode_reference(&png).unwrap()
}

/// The largest difference of any channel of any pixel.
fn max_difference(a: &image::RgbaImage, b: &image::RgbaImage) -> u8 {
    assert_eq!(a.dimensions(), b.dimensions());
    a.pixels()
        .zip(b.pixels())
        .flat_map(|(p, q)| (0..4).map(move |i| p[i].abs_diff(q[i])))
        .max()
        .unwrap_or(0)
}

fn hide_all_but(asset: &LayeredAsset, keep: &str) -> LayeredAsset {
    let mut out = asset.clone();
    let mut chain = out.document.ancestors(keep).unwrap();
    chain.push(keep.to_string());
    fn walk(layers: &mut [Layer], chain: &[String], depth: usize) {
        for layer in layers {
            if chain.get(depth) == Some(&layer.id) {
                if depth + 1 < chain.len() {
                    walk(&mut layer.children, chain, depth + 1);
                }
            } else {
                layer.visible = false;
            }
        }
    }
    walk(&mut out.document.layers, &chain, 0);
    out
}

fn codes(validation: &Validation) -> Vec<&'static str> {
    validation.issues.iter().map(|i| i.code).collect()
}

#[test]
fn the_fixtures_are_valid() {
    for path in ["icon/icon.layers.json", "promo/promo.layers.json"] {
        let asset = open(path);
        let report = asset.validate(&Limits::default());
        assert!(report.ok(), "{path}: {:?}", report.issues);
        assert!(report.issues.is_empty(), "{path}: {:?}", report.issues);
        assert!(asset.source.is_some());
    }
}

#[test]
fn the_schema_is_json_and_versioned() {
    let schema: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
    assert_eq!(schema["$id"], SCHEMA_ID);
    assert_eq!(schema["properties"]["layerAsset"]["const"], VERSION);
    // The fixtures use only fields the schema names.
    let fields: Vec<&str> = schema["$defs"]["layer"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for field in [
        "id",
        "kind",
        "transform",
        "opacity",
        "clip",
        "mask",
        "text",
        "asset",
    ] {
        assert!(fields.contains(&field), "{field}");
    }
}

#[test]
fn composing_keeps_the_look_of_the_flat_design() {
    // The hand-written reference draws the same icon in one flat SVG:
    // transparency (ring opacity, the spark's alpha), paint order, a group
    // turned and clipped holding a scaled part, and a gradient ring clipped
    // inside its own fragment.
    let asset = open("icon/icon.layers.json");
    let composition = compose(&asset, &Limits::default()).unwrap();
    let reference = std::fs::read_to_string(fixture("icon/icon.reference.svg")).unwrap();
    let drawn = pixels(&composition.svg, 128, 128);
    let expected = pixels(&reference, 128, 128);
    assert!(
        max_difference(&drawn, &expected) <= 2,
        "{}",
        max_difference(&drawn, &expected)
    );
    // Transparent where nothing is drawn, partly transparent at the
    // spark's soft rim outside the plate.
    assert_eq!(drawn.get_pixel(1, 1)[3], 0);
    assert!(drawn.get_pixel(64, 20)[3] == 255);
    // Paint order is array order.
    let order: Vec<usize> = ["\"plate\"", "\"ring\"", "\"mark\"", "\"spark\""]
        .iter()
        .map(|id| composition.svg.find(&format!("id={id}")).unwrap())
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]));
    // Swapping two overlapping layers changes the picture.
    let mut swapped = asset.clone();
    swapped.document.layers.swap(0, 3);
    let other = pixels(
        &compose(&swapped, &Limits::default()).unwrap().svg,
        128,
        128,
    );
    assert!(max_difference(&other, &expected) > 20);
}

#[test]
fn the_promo_composes_like_its_source() {
    let asset = open("promo/promo.layers.json");
    let composition = compose(&asset, &Limits::default()).unwrap();
    let reference = std::fs::read_to_string(fixture("promo/promo.reference.svg")).unwrap();
    let drawn = pixels(&composition.svg, 320, 180);
    let expected = pixels(&reference, 320, 180);
    assert!(max_difference(&drawn, &expected) <= 2);
    let preview = preview(&asset, &Limits::default()).unwrap();
    let similarity = preview.visual_match.unwrap();
    assert!(similarity.pixels > 0.99, "{similarity:?}");
    assert_eq!(preview.width, 320 * 2 + 48);
    assert!(preview.png.starts_with(b"\x89PNG"));
}

#[test]
fn an_extracted_part_draws_alone_as_it_draws_in_place() {
    let limits = Limits::default();
    for (path, size, ids) in [
        (
            "icon/icon.layers.json",
            (128, 128),
            &["ring", "diamond", "mark", "spark", "plate"][..],
        ),
        (
            "promo/promo.layers.json",
            (320, 180),
            &["badge", "button-label", "cta", "product"][..],
        ),
    ] {
        let asset = open(path);
        for id in ids {
            let part = extract(&asset, id, false, &limits).unwrap();
            // Self-contained: it passes the checks for external references,
            // and every picture is embedded.
            crate::reverse::validate_svg_document(part.svg.as_bytes(), 0).unwrap();
            assert!(!part.svg.contains("href=\"ring.svg\""));
            let alone = pixels(&part.svg, size.0, size.1);
            let in_place = pixels(
                &compose(&hide_all_but(&asset, id), &limits).unwrap().svg,
                size.0,
                size.1,
            );
            assert_eq!(max_difference(&alone, &in_place), 0, "{path} {id}");
            assert!(alone.pixels().any(|p| p[3] > 0), "{id} draws nothing");
            // Cropped to its bounds, it draws the same pixels.
            let fitted = extract(&asset, id, true, &limits).unwrap();
            let [x, y, w, h] = fitted.view_box;
            assert!(w < size.0 as f64 || h < size.1 as f64 || *id == "background");
            let cropped = pixels(&fitted.svg, w as u32, h as u32);
            let window = image::imageops::crop_imm(&alone, x as u32, y as u32, w as u32, h as u32)
                .to_image();
            assert!(max_difference(&cropped, &window) <= 1, "{path} {id} fit");
        }
    }
    // A part inside a turned, clipped group carries the group's transform
    // and clip.
    let asset = open("icon/icon.layers.json");
    let part = extract(&asset, "diamond", false, &limits).unwrap();
    assert!(part.svg.contains("docsvg-clip-mark"));
    assert!(part.svg.contains("matrix(0.707107"));
    assert!(part.notes.iter().any(|n| n.contains("mark")));
    // The ring's gradient and clip come with it, renamed for the layer.
    let ring = extract(&asset, "ring", false, &limits).unwrap();
    assert!(ring.svg.contains("id=\"ring--fill\""));
    assert!(ring.svg.contains("url(#ring--cut)"));
}

#[test]
fn recolouring_one_part_leaves_the_rest_and_the_source_alone() {
    let limits = Limits::default();
    let asset = open("icon/icon.layers.json");
    let source_hash = sha256_hex(&std::fs::read(fixture("icon/icon.png")).unwrap());
    let before = pixels(&compose(&asset, &limits).unwrap().svg, 128, 128);
    let coverage = pixels(
        &extract(&asset, "ring", false, &limits).unwrap().svg,
        128,
        128,
    );
    let (edited, notes) = apply(
        &asset,
        &[Edit::Recolor {
            id: "ring".into(),
            from: Some("#ef476f".into()),
            to: "#06d6a0".into(),
        }],
        &limits,
    )
    .unwrap();
    assert!(notes[0].contains("ring"));
    let after = pixels(&compose(&edited, &limits).unwrap().svg, 128, 128);
    let mut changed = 0;
    for (x, y, p) in after.enumerate_pixels() {
        if coverage.get_pixel(x, y)[3] == 0 {
            assert_eq!(p, before.get_pixel(x, y), "({x}, {y}) is outside the ring");
        } else if p != before.get_pixel(x, y) {
            changed += 1;
        }
    }
    assert!(changed > 100);
    // A new asset; the original stays for any other layer that uses it.
    let ring = edited.document.layer("ring").unwrap();
    assert_eq!(ring.asset.as_deref(), Some("ring.edited"));
    assert_eq!(edited.assets["ring"], asset.assets["ring"]);
    assert_eq!(
        edited.document.assets["ring.edited"]
            .derived_from
            .as_deref(),
        Some("ring")
    );
    assert_eq!(edited.document.source, asset.document.source);
    assert_eq!(
        sha256_hex(&std::fs::read(fixture("icon/icon.png")).unwrap()),
        source_hash
    );
    // Pictures change only the pixels of that colour, in a new asset.
    let (tinted, _) = apply(
        &asset,
        &[Edit::Recolor {
            id: "spark".into(),
            from: None,
            to: "#ffffff".into(),
        }],
        &limits,
    )
    .unwrap();
    assert_eq!(
        tinted.document.assets["spark.edited"].role,
        AssetRole::Derived
    );
    assert_eq!(tinted.assets["spark"], asset.assets["spark"]);
    // A colour the layer does not have is an error, and nothing changes.
    assert!(
        apply(
            &asset,
            &[Edit::Recolor {
                id: "plate".into(),
                from: Some("#000000".into()),
                to: "#ffffff".into()
            }],
            &limits
        )
        .is_err()
    );
}

#[test]
fn replacing_text_changes_only_that_text() {
    let limits = Limits::default();
    let asset = open("promo/promo.layers.json");
    let before = pixels(&compose(&asset, &limits).unwrap().svg, 320, 180);
    let (edited, _) = apply(
        &asset,
        &[Edit::ReplaceText {
            id: "price".into(),
            text: "¥2,480".into(),
        }],
        &limits,
    )
    .unwrap();
    let after = pixels(&compose(&edited, &limits).unwrap().svg, 320, 180);
    let old = extract(&asset, "price", true, &limits).unwrap().view_box;
    let new = extract(&edited, "price", true, &limits).unwrap().view_box;
    let inside = |x: u32, y: u32| {
        [old, new].iter().any(|b| {
            let (x, y) = (f64::from(x), f64::from(y));
            x >= b[0] && x < b[0] + b[2] && y >= b[1] && y < b[1] + b[3]
        })
    };
    let mut changed = 0;
    for (x, y, p) in after.enumerate_pixels() {
        if inside(x, y) {
            changed += usize::from(p != before.get_pixel(x, y));
        } else {
            assert_eq!(p, before.get_pixel(x, y), "({x}, {y})");
        }
    }
    assert!(changed > 0);
    let price = edited.document.layer("price").unwrap();
    assert!(price.text.as_ref().unwrap().recognition.is_none());
    assert_eq!(price.provenance.as_ref().unwrap().origin, Origin::Edited);
    // Moving and hiding touch one layer each.
    let (moved, _) = apply(
        &asset,
        &[
            Edit::Move {
                id: "badge".into(),
                dx: -100.0,
                dy: 0.0,
            },
            Edit::Hide { id: "cta".into() },
        ],
        &limits,
    )
    .unwrap();
    let composition = compose(&moved, &limits).unwrap();
    assert_eq!(composition.hidden_layers, ["cta"]);
    assert!(!composition.svg.contains("id=\"button\""));
    let badge = moved.document.layer("badge").unwrap().transform.unwrap();
    let original = asset.document.layer("badge").unwrap().transform.unwrap();
    assert!((badge[4] - (original[4] - 100.0)).abs() < 1e-9);
    assert_eq!(badge[..4], original[..4]);
    assert!(apply(&asset, &[Edit::Hide { id: "nope".into() }], &limits).is_err());
}

#[test]
fn embedded_pictures_are_never_reported_as_vectorized() {
    let limits = Limits::default();
    let icon = open("icon/icon.layers.json");
    let composition = compose(&icon, &limits).unwrap();
    assert!(!composition.fully_vectorized);
    assert_eq!(composition.picture_layers, ["spark"]);
    let spark = composition.layers.iter().find(|l| l.id == "spark").unwrap();
    assert_eq!(spark.drawn_as, DrawnAs::Picture);
    assert!(spark.stays_picture);
    assert!(spark.note.contains("not vectorized"));
    assert!(spark.note.contains("RGBA"));
    let plate = composition.layers.iter().find(|l| l.id == "plate").unwrap();
    assert_eq!(plate.drawn_as, DrawnAs::Vector);
    // Hiding the only picture leaves vector art and text.
    let (hidden, _) = apply(&icon, &[Edit::Hide { id: "spark".into() }], &limits).unwrap();
    assert!(compose(&hidden, &limits).unwrap().fully_vectorized);
    // Tracing turns the matte into outlines, labelled as traced.
    let (traced, notes) = apply(&icon, &[Edit::Trace { id: "spark".into() }], &limits).unwrap();
    assert!(notes[0].contains("hard outline"), "{notes:?}");
    let composition = compose(&traced, &limits).unwrap();
    assert!(composition.fully_vectorized);
    let spark = composition.layers.iter().find(|l| l.id == "spark").unwrap();
    assert_eq!(spark.origin, Some(Origin::Traced));
    assert!(spark.note.contains("traced"));
    // A PNG is never vectorized, whatever it holds.
    let folder = tempfile::tempdir().unwrap();
    let report = export(&hidden, &folder.path().join("icon.png"), None, 1.0, &limits).unwrap();
    assert!(!report.fully_vectorized);
    assert!(report.picture_layers.contains(&"plate".to_string()));
    // The promo keeps its background and product as pictures in SVG and in
    // PowerPoint, and its words as text.
    let promo = open("promo/promo.layers.json");
    let report = export(&promo, &folder.path().join("promo.svg"), None, 1.0, &limits).unwrap();
    assert!(!report.fully_vectorized);
    assert_eq!(report.picture_layers, ["background", "product"]);
    let report = export(
        &promo,
        &folder.path().join("promo.pptx"),
        None,
        1.0,
        &limits,
    )
    .unwrap();
    let office = report.office.as_ref().unwrap();
    assert!(office.images >= 2, "{office:?}");
    assert!(office.text_boxes >= 2, "{office:?}");
    assert!(!report.fully_vectorized);
    assert!(report.notes.iter().any(|n| n.contains("rebuilt")));
    // An existing file is never overwritten.
    assert!(export(&promo, &folder.path().join("promo.svg"), None, 1.0, &limits).is_err());
}

#[test]
fn review_returns_what_needs_a_person() {
    let promo = open("promo/promo.layers.json");
    let review = review(&promo, DEFAULT_REVIEW_THRESHOLD);
    assert_eq!(review.structure, Structure::Inferred);
    assert_eq!(review.low_confidence_text.len(), 1);
    assert_eq!(review.low_confidence_text[0].layer, "price");
    assert_eq!(review.low_confidence_text[0].alternatives.len(), 2);
    assert!(
        review
            .unresolved_fonts
            .iter()
            .any(|f| f.layer == "button-label" && f.family == "Nonexistent Display")
    );
    assert_eq!(review.inferred_splits.len(), 2);
    assert!(review.inferred_layers.iter().any(|l| l.layer == "product"));
    assert_eq!(review.generated.len(), 2);
    assert_eq!(review.generated[0].asset, "background");
    assert_eq!(review.generated[0].regions.len(), 3);
}

#[test]
fn bad_documents_are_reported_through_the_shared_checks() {
    let asset = open("invalid/broken.layers.json");
    let report = asset.validate(&Limits::default());
    assert!(!report.ok());
    let found = codes(&report);
    for code in [
        "malformed-xml",
        "external-reference",
        "undefined-reference",
        "svg-refused",
        "fragment-style",
        "undefined-asset",
        "duplicate-id",
    ] {
        assert!(found.contains(&code), "{code} missing from {found:?}");
    }
    let message = |code: &str| {
        report
            .issues
            .iter()
            .filter(|i| i.code == code)
            .map(|i| i.message.clone())
            .collect::<Vec<_>>()
            .join(" | ")
    };
    assert!(message("external-reference").contains("https://example.com/spark.png"));
    assert!(message("external-reference").contains("../icon/spark.png"));
    assert!(message("svg-refused").contains("script"));
    assert!(message("undefined-asset").contains("nowhere"));
    // Nothing is drawn from a document with errors.
    assert!(compose(&asset, &Limits::default()).is_err());
}

#[test]
fn the_source_is_never_an_edited_asset() {
    let mut document = LayerDocument::from_json(
        &std::fs::read_to_string(fixture("icon/icon.layers.json")).unwrap(),
    )
    .unwrap();
    // An "inpainted" background that is the source file itself.
    document.assets.insert(
        "bg".into(),
        AssetEntry {
            kind: AssetKind::Raster,
            href: "icon.png".into(),
            sha256: None,
            role: AssetRole::Inpainted,
            derived_from: None,
            generated_regions: vec![],
        },
    );
    let asset = LayeredAsset::load(
        document.clone(),
        &Folder(&fixture("icon")),
        &Limits::default(),
    );
    assert!(codes(&asset.validate(&Limits::default())).contains(&"source-modified"));
    // A source that is not the picture the layers were made from.
    document.assets.remove("bg");
    document.source.as_mut().unwrap().href = Some("spark.png".into());
    let asset = LayeredAsset::load(document, &Folder(&fixture("icon")), &Limits::default());
    assert!(codes(&asset.validate(&Limits::default())).contains(&"source-hash"));
}

#[test]
fn layer_fields_must_fit_their_kind() {
    let text = r##"{"layerAsset": "1.0", "canvas": {"width": 10, "height": 10}, "structure": "authored",
        "layers": [
          {"id": "t", "kind": "text"},
          {"id": "p", "kind": "path", "paths": [{"d": "M0 0 L", "fill": "not-a-colour"}]},
          {"id": "1bad", "kind": "group", "asset": "x"},
          {"id": "o", "kind": "path", "opacity": 2, "paths": [{"d": "M0 0H1V1Z"}]}
        ]}"##;
    let asset = LayeredAsset::load(
        LayerDocument::from_json(text).unwrap(),
        &InMemory(&BTreeMap::new()),
        &Limits::default(),
    );
    let found = codes(&asset.validate(&Limits::default()));
    for code in [
        "kind-fields",
        "invalid-path",
        "invalid-color",
        "invalid-id",
        "invalid-number",
    ] {
        assert!(found.contains(&code), "{code} missing from {found:?}");
    }
    assert!(LayerDocument::from_json(r#"{"layerAsset": "1.0", "canvas": {"width": 1, "height": 1}, "structure": "flat", "layers": [], "extra": 1}"#).is_err());
}

#[test]
fn a_source_with_groups_is_imported_as_source_derived() {
    let limits = Limits::default();
    let svg = std::fs::read(fixture("icon/icon.reference.svg")).unwrap();
    let (asset, notes) = import_svg(
        &svg,
        ImportSource {
            href: "icon.reference.svg".into(),
            bytes: &svg,
            media_type: "image/svg+xml".into(),
            kind: SourceKind::Svg,
        },
    )
    .unwrap();
    assert!(
        asset.validate(&limits).ok(),
        "{:?}",
        asset.validate(&limits)
    );
    assert_eq!(asset.document.structure, Structure::SourceDerived);
    assert!(notes.iter().any(|n| n.contains("source-derived")));
    let ids: Vec<&str> = asset
        .document
        .layers
        .iter()
        .map(|l| l.id.as_str())
        .collect();
    assert_eq!(ids, ["plate", "ring", "mark", "spark"]);
    // `ring` only sets opacity, so it is a group of its own content; `mark`
    // is clipped, which its content inherits, so it stays one part.
    assert_eq!(asset.document.layer("ring").unwrap().kind, LayerKind::Group);
    assert_eq!(asset.document.layer("mark").unwrap().kind, LayerKind::Svg);
    for (_, layer) in asset.document.walk() {
        assert_eq!(layer.provenance.as_ref().unwrap().origin, Origin::Source);
    }
    // The ring's circle carries the gradient and clip it uses.
    let mark = &asset.assets["mark.svg"];
    assert!(String::from_utf8_lossy(&mark.bytes).contains("mark-clip"));
    let drawn = pixels(&compose(&asset, &limits).unwrap().svg, 128, 128);
    let expected = pixels(std::str::from_utf8(&svg).unwrap(), 128, 128);
    assert!(max_difference(&drawn, &expected) <= 2);
    // The spark stays a picture after import too.
    assert_eq!(compose(&asset, &limits).unwrap().picture_layers, ["spark"]);
}

#[test]
fn the_fake_adapter_infers_parts_offline_and_is_checked() {
    let limits = Limits::default();
    let source = std::fs::read(fixture("promo/promo.png")).unwrap();
    let request = DecomposeRequest {
        source_href: "promo.png".into(),
        ..DecomposeRequest::default()
    };
    let proposal = propose(&FakeAdapter, &source, &request, &limits);
    assert!(proposal.error.is_none(), "{:?}", proposal.error);
    assert!(proposal.validation.ok(), "{:?}", proposal.validation);
    let asset = proposal.accepted().unwrap();
    assert_eq!(asset.document.structure, Structure::Inferred);
    assert_eq!(
        asset.document.source.as_ref().unwrap().sha256,
        sha256_hex(&source)
    );
    assert!(proposal.metrics.inferred_layers >= 2);
    assert_eq!(proposal.metrics.generated_assets, 1);
    // Same picture, same answer.
    let again = propose(&FakeAdapter, &source, &request, &limits);
    assert_eq!(
        again.asset.unwrap().document.to_json(),
        asset.document.to_json()
    );
    // Its parts are pictures and are reported as such.
    let composition = compose(asset, &limits).unwrap();
    assert!(!composition.fully_vectorized);
    let evaluation = evaluate(
        asset,
        Some(&open("promo/promo.layers.json")),
        Some(42.0),
        &limits,
    )
    .unwrap();
    assert!(evaluation.visual_match.as_ref().unwrap().pixels > 0.9);
    assert!(evaluation.separation.as_ref().unwrap().mean_iou > 0.0);
    assert_eq!(evaluation.text.as_ref().unwrap().layers.len(), 3);
    assert_eq!(evaluation.editing_seconds, Some(42.0));

    // An answer that claims the flat picture's structure as its own, or
    // that records another source, is refused.
    let mut answer = FakeAdapter.decompose(&source, &request).unwrap();
    answer.document = answer.document.replace(
        "\"structure\": \"inferred\"",
        "\"structure\": \"source-derived\"",
    );
    let recorded = RecordedAdapter {
        name: "recorded".into(),
        answer,
    };
    let proposal = propose(&recorded, &source, &request, &limits);
    assert!(codes(&proposal.validation).contains(&"structure"));
    let icon = std::fs::read(fixture("icon/icon.png")).unwrap();
    let proposal = propose(&FakeAdapter, &source, &request, &limits);
    let mut answer = FakeAdapter.decompose(&icon, &request).unwrap();
    answer.document = proposal.asset.unwrap().document.to_json();
    let proposal = propose(
        &RecordedAdapter {
            name: "recorded".into(),
            answer,
        },
        &icon,
        &request,
        &limits,
    );
    assert!(proposal.accepted().is_none());
}

#[test]
fn evaluating_a_document_against_itself_is_perfect() {
    let limits = Limits::default();
    let promo = open("promo/promo.layers.json");
    let evaluation = evaluate(&promo, Some(&promo), None, &limits).unwrap();
    let separation = evaluation.separation.unwrap();
    assert!((separation.mean_iou - 1.0).abs() < 1e-9, "{separation:?}");
    assert_eq!(evaluation.text.unwrap().mean, 1.0);
    assert!(evaluation.notes.iter().any(|n| n.contains("editing time")));
}

#[test]
fn a_flat_picture_imports_as_one_picture_and_saves_without_touching_the_source() {
    let limits = Limits::default();
    let bytes = std::fs::read(fixture("icon/icon.png")).unwrap();
    let asset = import_flat(&bytes, "icon.png").unwrap();
    assert!(asset.validate(&limits).ok());
    assert_eq!(asset.document.structure, Structure::Flat);
    assert!(!compose(&asset, &limits).unwrap().fully_vectorized);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("icon.layers.json");
    let (edited, _) = apply(
        &asset,
        &[Edit::Recolor {
            id: "source".into(),
            from: Some("#118ab2".into()),
            to: "#073b4c".into(),
        }],
        &limits,
    )
    .unwrap();
    edited.save(&path).unwrap();
    assert_eq!(
        std::fs::read(folder.path().join("icon.png")).unwrap(),
        bytes
    );
    assert!(folder.path().join("source.edited.png").exists());
    let reopened = LayeredAsset::open(&path, &limits).unwrap();
    assert!(
        reopened.validate(&limits).ok(),
        "{:?}",
        reopened.validate(&limits)
    );
    // Saving again over the same files is fine; over other bytes it is not.
    edited.save(&path).unwrap();
    std::fs::write(folder.path().join("icon.png"), b"changed").unwrap();
    assert!(edited.save(&path).is_err());
    assert_eq!(
        std::fs::read(folder.path().join("icon.png")).unwrap(),
        b"changed"
    );
}
