use std::fs;

use document_svg::{ConvertOptions, convert_path};
use lopdf::{Document, Object, Stream, dictionary};

#[test]
fn pdf_link_normal_appearance_renders_without_activation() {
    let mut input = Document::with_version("1.7");
    let pages = input.new_object_id();
    let page = input.new_object_id();
    let paint = input.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 100.into(), 28.into()],
        },
        b"0 0.3 0.8 rg 0 0 100 28 re f".to_vec(),
    ));
    let badge = input.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link",
        "Rect" => vec![30.into(), 60.into(), 130.into(), 88.into()],
        "Dest" => vec![page.into(), Object::Name(b"Fit".to_vec())],
        "AP" => dictionary! { "N" => paint },
        "F" => 4,
    });
    let hidden = input.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link",
        "Rect" => vec![130.into(), 100.into(), 190.into(), 128.into()],
        "AP" => dictionary! { "N" => paint },
        "F" => 2,
    });
    let border_only = input.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link",
        "Rect" => vec![10.into(), 10.into(), 50.into(), 25.into()],
        "Border" => vec![0.into(), 0.into(), 1.into()],
        "C" => vec![1.into(), 0.into(), 0.into()],
        "F" => 4,
    });
    let old_content = input.add_object(Stream::new(dictionary! {}, vec![]));
    input.set_object(
        page,
        dictionary! {
            "Type" => "Page", "Parent" => pages, "Contents" => old_content,
            "Resources" => dictionary! {},
            "Annots" => vec![badge.into(), hidden.into(), border_only.into()],
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 140.into()],
        },
    );
    input.set_object(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 },
    );
    let catalog = input.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    input.trailer.set("Root", catalog);

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("review.pdf");
    let output = tmp.path().join("svg");
    input.save(&path).unwrap();
    let report = convert_path(&path, &output, &ConvertOptions::default()).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let svg = fs::read_to_string(output.join("page-0001.svg")).unwrap();
    assert_eq!(svg.matches("fill=\"#004DCC\"").count(), 1, "{svg}");
    assert!(svg.contains("stroke=\"#FF0000\""), "{svg}");
    assert!(!svg.contains("<a ") && !svg.contains("href="), "{svg}");
}
