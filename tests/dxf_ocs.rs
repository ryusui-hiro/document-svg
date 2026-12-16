use document_svg::cad::dxf::{reader::parse_dxf, types::Entity};
use document_svg::{ConvertOptions, convert_path};
use std::fs;

fn drawing(entities: &str) -> String {
    // LINE endpoints are WCS even if their extrusion points down.
    format!(
        "0\nSECTION\n2\nENTITIES\n0\nLINE\n10\n0\n20\n0\n11\n42\n21\n24\n230\n-1\n{entities}0\nENDSEC\n0\nEOF\n"
    )
}

fn convert(entities: &str) -> (String, Vec<String>) {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("sample.dxf");
    let output = tmp.path().join("svg");
    fs::write(&input, drawing(entities)).unwrap();
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let svg = fs::read_to_string(output.join("page-0001.svg")).unwrap();
    (svg, report.warnings)
}

#[test]
fn negative_z_matches_upright_arc_locus_and_circle_without_reflecting_line() {
    let curves = |x, start, end, normal: &str| {
        format!(
            "0\nARC\n10\n{x}\n20\n7\n40\n3\n50\n{start}\n51\n{end}\n{normal}0\nCIRCLE\n10\n{x}\n20\n18\n40\n2\n{normal}"
        )
    };
    for (start, end, reflected_start, reflected_end) in
        [(20, 110, 70, 160), (315, 40, 140, 225), (70, 320, 220, 110)]
    {
        let minus = curves(12, start, end, "210\n0\n220\n0\n230\n-1\n");
        let twin = curves(-12, reflected_start, reflected_end, "");
        let (svg, warnings) = convert(&minus);
        assert!(warnings.is_empty());
        assert_eq!(svg, convert(&twin).0);
        let default = convert(&curves(12, start, end, ""));
        assert_ne!(svg, default.0);
        assert_eq!(default, convert(&curves(12, start, end, "230\n1\n")));
        let doc = parse_dxf(drawing(&minus).as_bytes()).unwrap();
        assert!(matches!(
            doc.entities[0],
            Entity::Line {
                end: (42.0, 24.0),
                ..
            }
        ));
    }
}

#[test]
fn reflected_text_uses_the_selected_anchor_and_discloses_approximation_once() {
    let labels = "0\nTEXT\n1\nA\n10\n12\n20\n18\n40\n1\n50\n30\n230\n-1\n0\nTEXT\n1\nB\n10\n4\n20\n5\n11\n17\n21\n6\n72\n2\n40\n1\n230\n-1\n0\nMTEXT\n1\nC\n10\n9\n20\n8\n40\n1\n230\n-1\n";
    let doc = parse_dxf(drawing(labels).as_bytes()).unwrap();
    assert!(matches!(
        doc.entities[1],
        Entity::Text {
            insert: (-12.0, 18.0),
            rotation_deg: -30.0,
            h_align: 2,
            ..
        }
    ));
    assert!(matches!(
        doc.entities[2],
        Entity::Text {
            insert: (-17.0, 6.0),
            h_align: 0,
            ..
        }
    ));
    assert!(matches!(
        doc.entities[3],
        Entity::MText {
            insert: (9.0, 8.0),
            ..
        }
    ));
    let (_, warnings) = convert(labels);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("glyphs are not mirrored"));
}

#[test]
fn tilted_normal_is_not_a_planar_reflection() {
    let geometry = "0\nCIRCLE\n10\n12\n20\n18\n40\n2\n210\n0.5\n230\n-1\n";
    let doc = parse_dxf(drawing(geometry).as_bytes()).unwrap();
    assert!(matches!(
        doc.entities[1],
        Entity::Circle {
            center: (12.0, 18.0),
            ..
        }
    ));
    let (_, warnings) = convert(&geometry.repeat(2));
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("CIRCLE: tilted"));
}
