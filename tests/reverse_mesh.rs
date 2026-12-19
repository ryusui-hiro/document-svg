//! `docsvg reverse` to STL, OBJ, PLY and 3MF: a closed plate the right way
//! up, holes open, concave outlines intact, the thickness asked for, and a
//! 3MF that declares its unit.

use std::collections::HashMap;
use std::fs;
use std::io::Read;

use document_svg::{ReverseOptions, svg_to_document};
use tempfile::TempDir;
use zip::ZipArchive;

/// An L-shaped bar along the top edge of the page (y down in SVG) and a
/// plate with a rectangular hole: 60 x 40 mm.
const L_AND_HOLE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="60mm" height="40mm" viewBox="0 0 60 40">
<path d="M0 0 H60 V10 H10 V40 H0 Z"/>
<path fill-rule="evenodd" d="M20 20 H50 V35 H20 Z M30 24 H40 V31 H30 Z"/>
<text x="5" y="5">label</text>
</svg>"#;

/// Area of the two outlines without the hole, in mm².
const L_AND_HOLE_AREA: f64 = 60.0 * 10.0 + 10.0 * 30.0 + 30.0 * 15.0 - 10.0 * 7.0;

type Triangle = [[f64; 3]; 3];

fn ascii_stl_triangles(text: &str) -> Vec<Triangle> {
    let vertices: Vec<[f64; 3]> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("vertex "))
        .map(|rest| {
            let v: Vec<f64> = rest
                .split_whitespace()
                .map(|n| n.parse().unwrap())
                .collect();
            [v[0], v[1], v[2]]
        })
        .collect();
    vertices.chunks(3).map(|c| [c[0], c[1], c[2]]).collect()
}

fn key(p: [f64; 3]) -> [i64; 3] {
    p.map(|value| (value * 1e4).round() as i64)
}

/// Directed edges that do not meet exactly one opposite edge.
fn unpaired_edges(triangles: &[Triangle]) -> usize {
    let mut edges: HashMap<([i64; 3], [i64; 3]), usize> = HashMap::new();
    for t in triangles {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *edges.entry((key(a), key(b))).or_default() += 1;
        }
    }
    edges
        .iter()
        .filter(|((a, b), count)| **count != 1 || edges.get(&(*b, *a)) != Some(&1))
        .count()
}

fn volume(triangles: &[Triangle]) -> f64 {
    triangles
        .iter()
        .map(|[a, b, c]| {
            a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0])
        })
        .sum::<f64>()
        / 6.0
}

fn reverse(svg: &str, output_name: &str, options: &ReverseOptions) -> (TempDir, Vec<String>) {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("page.svg");
    fs::write(&input, svg).unwrap();
    let report = svg_to_document(&input, temporary.path().join(output_name), options).unwrap();
    (temporary, report.warnings)
}

#[test]
fn an_stl_is_a_closed_plate_the_right_way_up_with_its_hole_open() {
    let (temporary, warnings) = reverse(L_AND_HOLE, "part.stl", &ReverseOptions::default());
    let triangles =
        ascii_stl_triangles(&fs::read_to_string(temporary.path().join("part.stl")).unwrap());
    assert_eq!(
        unpaired_edges(&triangles),
        0,
        "the mesh is closed and wound one way"
    );
    let expected = L_AND_HOLE_AREA * document_svg::DEFAULT_MESH_THICKNESS_MM;
    assert!(
        (volume(&triangles) - expected).abs() < 1e-3,
        "{} vs {expected}",
        volume(&triangles)
    );
    // The bar along the top of the page stays at the top: y points up.
    let top_right: Vec<&[f64; 3]> = triangles
        .iter()
        .flatten()
        .filter(|p| (p[0] - 60.0).abs() < 1e-6)
        .collect();
    assert!(!top_right.is_empty());
    assert!(
        top_right.iter().all(|p| p[1] >= 30.0 - 1e-6),
        "{top_right:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("1 item(s) were left out")),
        "{warnings:?}"
    );
}

#[test]
fn the_thickness_is_the_one_asked_for_and_only_meshes_take_one() {
    let options = ReverseOptions {
        thickness: Some(7.5),
        ..ReverseOptions::default()
    };
    let (temporary, _) = reverse(L_AND_HOLE, "part.stl", &options);
    let triangles =
        ascii_stl_triangles(&fs::read_to_string(temporary.path().join("part.stl")).unwrap());
    let top = triangles
        .iter()
        .flatten()
        .map(|p| p[2])
        .fold(f64::MIN, f64::max);
    assert!((top - 7.5).abs() < 1e-6);
    assert!((volume(&triangles) - L_AND_HOLE_AREA * 7.5).abs() < 1e-3);

    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("page.svg");
    fs::write(&input, L_AND_HOLE).unwrap();
    for (output, thickness) in [
        ("page.png", Some(2.0)),
        ("part.stl", Some(0.0)),
        ("part.3mf", Some(f64::NAN)),
    ] {
        let options = ReverseOptions {
            thickness,
            ..ReverseOptions::default()
        };
        assert!(matches!(
            svg_to_document(&input, temporary.path().join(output), &options),
            Err(document_svg::Error::InvalidInput(_))
        ));
    }
}

#[test]
fn a_3mf_declares_millimetres_and_reads_back_closed() {
    let (temporary, _) = reverse(L_AND_HOLE, "part.3mf", &ReverseOptions::default());
    let path = temporary.path().join("part.3mf");
    let mut archive = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    let mut model = String::new();
    archive
        .by_name("3D/3dmodel.model")
        .unwrap()
        .read_to_string(&mut model)
        .unwrap();
    assert!(model.contains(r#"unit="millimeter""#));
    assert_eq!(model.matches("<object ").count(), 1);
    // The 3MF preview of it reads it as a closed mesh: no warning about
    // unpaired edges.
    let report = document_svg::convert_path(
        &path,
        temporary.path().join("preview"),
        &document_svg::ConvertOptions::default(),
    )
    .unwrap();
    assert!(
        report.warnings.iter().all(|w| !w.contains("not closed")),
        "{:?}",
        report.warnings
    );
}

#[test]
fn obj_and_ply_carry_the_same_closed_mesh() {
    let (temporary, _) = reverse(L_AND_HOLE, "part.obj", &ReverseOptions::default());
    let obj = fs::read_to_string(temporary.path().join("part.obj")).unwrap();
    let vertices: Vec<[f64; 3]> = obj
        .lines()
        .filter_map(|l| l.strip_prefix("v "))
        .map(|rest| {
            let v: Vec<f64> = rest
                .split_whitespace()
                .map(|n| n.parse().unwrap())
                .collect();
            [v[0], v[1], v[2]]
        })
        .collect();
    let triangles: Vec<Triangle> = obj
        .lines()
        .filter_map(|l| l.strip_prefix("f "))
        .map(|rest| {
            let i: Vec<usize> = rest
                .split_whitespace()
                .map(|n| n.parse::<usize>().unwrap() - 1)
                .collect();
            [vertices[i[0]], vertices[i[1]], vertices[i[2]]]
        })
        .collect();
    assert_eq!(unpaired_edges(&triangles), 0);
    assert!((volume(&triangles) - L_AND_HOLE_AREA * 3.0).abs() < 1e-3);

    let (temporary, _) = reverse(L_AND_HOLE, "part.ply", &ReverseOptions::default());
    let ply = fs::read_to_string(temporary.path().join("part.ply")).unwrap();
    let faces: usize = ply
        .lines()
        .find_map(|l| l.strip_prefix("element face "))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(faces, triangles.len());
}
