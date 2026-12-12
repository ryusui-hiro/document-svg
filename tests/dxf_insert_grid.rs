use std::fs;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;

#[test]
fn expands_dxf_insert_grid_like_individual_references() {
    let temporary = TempDir::new().unwrap();
    let make_drawing = |entities: &str| {
        format!(
            "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nPANEL\n10\n1\n20\n2\n0\nLINE\n10\n1\n20\n2\n11\n5\n21\n2\n0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n{entities}0\nENDSEC\n0\nEOF\n"
        )
    };
    let insert = |x, y| format!("0\nINSERT\n2\nPANEL\n10\n{x}\n20\n{y}\n41\n2\n42\n3\n50\n90\n");
    let convert = |name: &str, entities: &str| {
        let path = temporary.path().join(format!("{name}.dxf"));
        let output = temporary.path().join(name);
        fs::write(&path, make_drawing(entities)).unwrap();
        let report = convert_path(&path, &output, &ConvertOptions::default()).unwrap();
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        fs::read_to_string(output.join("page-0001.svg")).unwrap()
    };
    let mut individual = String::new();
    for x in [20, 8] {
        for y in [30, 48, 66] {
            individual.push_str(&insert(x, y));
        }
    }
    let expected = convert("individual", &individual);
    assert_eq!(expected.matches("<path ").count(), 6);
    let mut grid = insert(20, 30);
    grid.push_str("70\n3\n71\n2\n44\n18\n45\n12\n");
    assert_eq!(convert("grid", &grid), expected);
    let mut coincident_grid = insert(20, 30);
    coincident_grid.push_str("70\n32767\n71\n32767\n44\n0\n45\n0\n");
    let single = convert("single", &insert(20, 30));
    assert_eq!(single.matches("<path ").count(), 1);
    assert_eq!(convert("coincident", &coincident_grid), single);
}
