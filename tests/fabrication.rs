//! The fabrication bridge (RFC #146) on small synthetic outlines in
//! tests/fixtures/fabrication, with fixed operations and no model: units and
//! sizes checked by reading the written files back independently, holes,
//! several contours, scaled and turned input, refusals with reasons,
//! regeneration from the operations, capability flags, proposals, and the
//! JSON schema.

use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::fabrication::{
    self, Capability, ExportFormat, FabricationDocument, HoleSpec, Origin, PlanOptions,
    ProposalStatus, ScaleStatus, Severity, Status, Unit, readback,
};
use serde_json::Value;

const TOLERANCE: f64 = 0.01;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fabrication")
        .join(name)
}

fn options() -> PlanOptions {
    PlanOptions {
        exports: vec![
            ExportFormat::Stl,
            ExportFormat::StlAscii,
            ExportFormat::Obj,
            ExportFormat::Dxf,
            ExportFormat::Svg,
        ],
        ..PlanOptions::default()
    }
}

fn run(input: &str, options: &PlanOptions, output: &Path) -> FabricationDocument {
    fabrication::fabricate(&fixture(input), output, options, None).unwrap()
}

fn result(document: &FabricationDocument) -> &fabrication::FabricationResult {
    document.result.as_ref().unwrap()
}

fn codes(document: &FabricationDocument, severity: Severity) -> Vec<String> {
    result(document)
        .checks
        .iter()
        .filter(|check| check.severity == severity)
        .map(|check| check.code.clone())
        .collect()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= TOLERANCE
}

/// Triangles of a binary STL, read here without the crate.
fn binary_stl(path: &Path) -> Vec<[[f64; 3]; 3]> {
    let bytes = std::fs::read(path).unwrap();
    let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
    assert_eq!(bytes.len(), 84 + count * 50);
    (0..count)
        .map(|t| {
            let base = 84 + t * 50 + 12;
            let f = |k: usize| {
                f64::from(f32::from_le_bytes(
                    bytes[base + 4 * k..base + 4 * k + 4].try_into().unwrap(),
                ))
            };
            [[f(0), f(1), f(2)], [f(3), f(4), f(5)], [f(6), f(7), f(8)]]
        })
        .collect()
}

/// Triangles of an OBJ, read here without the crate.
fn obj(path: &Path) -> Vec<[[f64; 3]; 3]> {
    let text = std::fs::read_to_string(path).unwrap();
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        match fields.first() {
            Some(&"v") => vertices.push([
                fields[1].parse::<f64>().unwrap(),
                fields[2].parse::<f64>().unwrap(),
                fields[3].parse::<f64>().unwrap(),
            ]),
            Some(&"f") => {
                let index = |k: usize| fields[k].parse::<usize>().unwrap() - 1;
                triangles.push([vertices[index(1)], vertices[index(2)], vertices[index(3)]]);
            }
            _ => {}
        }
    }
    triangles
}

fn bounds(triangles: &[[[f64; 3]; 3]]) -> ([f64; 3], [f64; 3]) {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for v in triangles.iter().flatten() {
        for k in 0..3 {
            min[k] = min[k].min(v[k]);
            max[k] = max[k].max(v[k]);
        }
    }
    (min, max)
}

/// The vertices on the bottom face that lie around `center`: a round hole
/// drawn as a polygon has every vertex on its circle.
fn hole_radius(triangles: &[[[f64; 3]; 3]], center: [f64; 2], search: f64) -> (f64, f64) {
    let mut radii: Vec<f64> = triangles
        .iter()
        .flatten()
        .filter(|v| v[2].abs() < 1e-6)
        .map(|v| (v[0] - center[0]).hypot(v[1] - center[1]))
        .filter(|r| *r < search)
        .collect();
    radii.sort_by(f64::total_cmp);
    (radii[0], radii[radii.len() - 1])
}

#[test]
fn a_known_outline_reads_back_at_the_specified_unit_width_and_thickness() {
    let folder = tempfile::tempdir().unwrap();
    let document = run(
        "plate-mm.svg",
        &PlanOptions {
            thickness: 3.0,
            ..options()
        },
        folder.path(),
    );
    let outcome = result(&document);
    assert_eq!(outcome.status, Status::Ok, "{:?}", outcome.reasons);
    assert_eq!(document.frame.unit, Unit::Mm);
    assert_eq!(document.frame.scale_status, ScaleStatus::Declared);
    assert_eq!(document.source.declared_unit.as_deref(), Some("mm"));
    assert_eq!(document.source.declared_millimetres_per_unit, Some(1.0));

    // Every mesh and the DXF passed the built-in read-back.
    for output in &outcome.outputs {
        if let Some(readback) = &output.readback {
            assert!(readback.passed, "{}: {:?}", output.path, readback.problems);
            assert!(readback.comparisons.iter().all(|c| c.within_tolerance));
        }
    }
    let stl = outcome
        .outputs
        .iter()
        .find(|output| output.path == "part.stl")
        .unwrap();
    assert_eq!(stl.readback.as_ref().unwrap().watertight, Some(true));

    // Read the files again here, with readers written for this test.
    for triangles in [
        binary_stl(&folder.path().join("part.stl")),
        obj(&folder.path().join("part.obj")),
    ] {
        let (min, max) = bounds(&triangles);
        assert!(close(max[0] - min[0], 120.0), "{min:?} {max:?}");
        assert!(close(max[1] - min[1], 60.0));
        assert!(close(max[2] - min[2], 3.0));
        assert!(close(min[0], 0.0) && close(min[1], 0.0) && close(min[2], 0.0));
        // The hole: SVG (100, 40) from the top left of a 60 mm tall plate is
        // (100, 20) from the lower left, 8 mm across.
        let (inner, outer) = hole_radius(&triangles, [100.0, 20.0], 6.0);
        assert!(close(inner, 4.0) && close(outer, 4.0), "{inner} {outer}");
    }
    let ascii = std::fs::read_to_string(folder.path().join("part.ascii.stl")).unwrap();
    assert!(ascii.starts_with("solid part"));

    // The DXF says millimetres and has the hole as a circle.
    let dxf = std::fs::read(folder.path().join("profile.dxf")).unwrap();
    let parsed = document_svg::cad::dxf::reader::parse_dxf(dxf.as_slice()).unwrap();
    assert_eq!(parsed.ins_units, 4);
    let circle = parsed
        .entities
        .iter()
        .find_map(|entity| match entity {
            document_svg::cad::dxf::types::Entity::Circle { center, radius, .. } => {
                Some((*center, *radius))
            }
            _ => None,
        })
        .unwrap();
    assert!(close(circle.0.0, 100.0) && close(circle.0.1, 20.0) && close(circle.1, 4.0));
}

#[test]
fn the_read_back_catches_a_file_that_is_off_by_more_than_the_tolerance() {
    let folder = tempfile::tempdir().unwrap();
    let document = run(
        "plate-mm.svg",
        &PlanOptions {
            exports: vec![ExportFormat::Obj],
            ..PlanOptions::default()
        },
        folder.path(),
    );
    let model = fabrication::evaluate(&document).model.unwrap();
    let expected = readback::Expected::from_document(&document, &model);
    let path = folder.path().join("part.obj");
    assert!(readback::check_mesh_file(&path, &expected).passed);
    // Stretch x by 0.1 %: 120 mm becomes 120.12 mm.
    let text = std::fs::read_to_string(&path).unwrap();
    let stretched: String = text
        .lines()
        .map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.first() == Some(&"v") {
                let x: f64 = fields[1].parse().unwrap();
                format!("v {} {} {}\n", x * 1.001, fields[2], fields[3])
            } else {
                format!("{line}\n")
            }
        })
        .collect();
    std::fs::write(&path, stretched).unwrap();
    let failed = readback::check_mesh_file(&path, &expected);
    assert!(!failed.passed);
    assert!(
        failed
            .comparisons
            .iter()
            .any(|c| c.quantity == "width" && !c.within_tolerance)
    );
}

#[test]
fn warn_about_r12_units_once_per_written_profile() {
    for unit in [Unit::In, Unit::Mm, Unit::Cm, Unit::M] {
        let folder = tempfile::tempdir().unwrap();
        let document = run(
            "plate-mm.svg",
            &PlanOptions {
                unit,
                thickness: 3.0 / unit.millimetres(),
                exports: vec![ExportFormat::Dxf, ExportFormat::Dxf],
                ..PlanOptions::default()
            },
            folder.path(),
        );
        assert_eq!(result(&document).status, Status::Ok);
        assert_eq!(codes(&document, Severity::Warning), ["dxf-r12-units"]);
        let warning = result(&document)
            .checks
            .iter()
            .find(|c| c.code == "dxf-r12-units")
            .unwrap();
        assert_eq!(warning.subject.as_deref(), Some("profile.dxf"));
        assert!(warning.message.contains(&format!(
            "Import as {} (fabrication.json frame.unit)",
            unit.name()
        )));
        assert!(fabrication::describe(&document).contains(&warning.message));
    }
    for (input, format, status) in [
        ("plate-mm.svg", ExportFormat::Svg, Status::Ok),
        ("open-contour.svg", ExportFormat::Dxf, Status::Refused),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let document = run(
            input,
            &PlanOptions {
                exports: vec![format],
                ..PlanOptions::default()
            },
            folder.path(),
        );
        assert_eq!(result(&document).status, status);
        assert!(!folder.path().join("profile.dxf").exists());
        assert!(
            !codes(&document, Severity::Warning)
                .iter()
                .any(|code| code == "dxf-r12-units")
        );
    }
}

#[test]
fn other_units_convert_the_declared_size() {
    let folder = tempfile::tempdir().unwrap();
    let document = run(
        "plate-mm.svg",
        &PlanOptions {
            unit: Unit::In,
            thickness: 0.125,
            exports: vec![ExportFormat::Stl, ExportFormat::Dxf],
            ..PlanOptions::default()
        },
        folder.path(),
    );
    assert_eq!(result(&document).status, Status::Ok);
    let model = result(&document).model.as_ref().unwrap();
    assert!((model.width - 120.0 / 25.4).abs() < 1e-9);
    // The default tolerance is 0.01 mm, here in inches.
    assert!((document.frame.tolerance - 0.01 / 25.4).abs() < 1e-12);
    let dxf = std::fs::read(folder.path().join("profile.dxf")).unwrap();
    let parsed = document_svg::cad::dxf::reader::parse_dxf(dxf.as_slice()).unwrap();
    assert_eq!(parsed.ins_units, 1);
}

#[test]
fn holes_and_several_contours_nest_by_depth() {
    let folder = tempfile::tempdir().unwrap();
    let document = run(
        "multiple-contours.svg",
        &PlanOptions {
            thickness: 2.0,
            ..options()
        },
        folder.path(),
    );
    assert_eq!(
        result(&document).status,
        Status::Ok,
        "{:?}",
        result(&document).reasons
    );
    let model = result(&document).model.as_ref().unwrap();
    // Left plate, right plate and the island in the left plate's hole.
    assert_eq!(model.bodies, 3);
    assert_eq!(model.holes.len(), 1);
    assert!((model.area - (40.0 * 30.0 - 20.0 * 20.0 + 10.0 * 10.0 + 40.0 * 30.0)).abs() < 1e-6);
    // Every contour keeps its source element.
    let ids: Vec<_> = document
        .outline
        .contours
        .iter()
        .map(|c| {
            (
                c.source.element_id.clone().unwrap_or_default(),
                c.source.groups.clone(),
                c.source.subpath,
            )
        })
        .collect();
    assert!(ids.contains(&("left-outline".into(), vec!["left".into()], Some(1))));
    assert!(ids.contains(&("island".into(), vec!["left".into()], Some(0))));
    assert!(ids.contains(&("right".into(), vec![], Some(0))));
    let stl = binary_stl(&folder.path().join("part.stl"));
    let (min, max) = bounds(&stl);
    assert!(close(max[0] - min[0], 90.0) && close(max[1] - min[1], 30.0));
}

#[test]
fn scaled_and_turned_input_is_measured_after_its_transforms() {
    let folder = tempfile::tempdir().unwrap();
    // A 60 x 40 rectangle, scaled by 2 and turned 90 degrees, is 80 x 120
    // user units; at 0.5 mm per unit, 40 x 60 mm.
    let document = run(
        "scaled-rotated.svg",
        &PlanOptions {
            scale: Some(0.5),
            thickness: 4.0,
            ..options()
        },
        folder.path(),
    );
    assert_eq!(
        result(&document).status,
        Status::Ok,
        "{:?}",
        result(&document).reasons
    );
    assert_eq!(document.frame.scale_status, ScaleStatus::Specified);
    let model = result(&document).model.as_ref().unwrap();
    assert!(close(model.width, 40.0) && close(model.depth, 60.0));
    let hole = &model.holes[0];
    assert!(
        close(hole.center[0], 20.0) && close(hole.center[1], 15.0),
        "{hole:?}"
    );
    assert!(close(hole.diameter.unwrap(), 10.0));
    let stl = binary_stl(&folder.path().join("part.stl"));
    let (inner, outer) = hole_radius(&stl, [20.0, 15.0], 7.0);
    assert!(close(inner, 5.0) && close(outer, 5.0));

    // Fitted to a width instead.
    let fitted = run(
        "scaled-rotated.svg",
        &PlanOptions {
            width: Some(100.0),
            exports: vec![ExportFormat::Stl],
            ..PlanOptions::default()
        },
        &folder.path().join("fit"),
    );
    let model = result(&fitted).model.as_ref().unwrap();
    assert!(close(model.width, 100.0) && close(model.depth, 150.0));
    assert_eq!(fitted.frame.scale_status, ScaleStatus::FitWidth);
}

#[test]
fn a_placement_turns_the_mesh_and_the_read_back_turns_it_back() {
    let folder = tempfile::tempdir().unwrap();
    let document = run(
        "plate.dxf",
        &PlanOptions {
            thickness: 2.0,
            rotate_deg: Some(30.0),
            ..options()
        },
        folder.path(),
    );
    assert_eq!(
        result(&document).status,
        Status::Ok,
        "{:?}",
        result(&document).reasons
    );
    assert_eq!(document.frame.scale_status, ScaleStatus::Declared);
    assert!(!document.frame.flip_y);
    // Four LINEs joined into one contour, a CIRCLE and a slot polyline with
    // bulges; the TEXT is an annotation.
    let chain = document
        .outline
        .contours
        .iter()
        .find(|c| c.source.kind == "dxf-chain")
        .unwrap();
    assert_eq!(chain.source.entities.len(), 4);
    assert!(
        document
            .outline
            .ignored
            .iter()
            .any(|i| i.accepted && i.source.entity.as_deref() == Some("TEXT"))
    );
    let model = result(&document).model.as_ref().unwrap();
    assert!(close(model.width, 100.0) && close(model.depth, 50.0));
    assert_eq!(model.holes.len(), 2);
    let slot = model.holes.iter().find(|h| h.diameter.is_none()).unwrap();
    assert!(close(slot.center[0], 70.0) && close(slot.center[1], 25.0));
    // The mesh is turned: its box is that of a turned 100 x 50 rectangle.
    let (min, max) = bounds(&binary_stl(&folder.path().join("part.stl")));
    let (sin, cos) = 30f64.to_radians().sin_cos();
    assert!(close(max[0] - min[0], 100.0 * cos + 50.0 * sin));
    assert!(close(max[1] - min[1], 100.0 * sin + 50.0 * cos));
    for output in &result(&document).outputs {
        if let Some(readback) = &output.readback {
            assert!(readback.passed, "{}: {:?}", output.path, readback.problems);
        }
    }
}

#[test]
fn open_and_self_intersecting_outlines_are_refused_with_reasons() {
    for (fixture_name, code, element) in [
        ("open-contour.svg", "open-contour", "three-sides"),
        ("self-intersecting.svg", "self-intersection", "bow-tie"),
        ("thin-wall.svg", "too-thin", "near-edge"),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let document = run(fixture_name, &options(), folder.path());
        let outcome = result(&document);
        assert_eq!(outcome.status, Status::Refused, "{fixture_name}");
        assert!(
            codes(&document, Severity::Error).contains(&code.to_string()),
            "{fixture_name}: {:?}",
            outcome.checks
        );
        assert!(
            outcome.reasons.iter().any(|r| r.contains(element)),
            "{fixture_name}: {:?}",
            outcome.reasons
        );
        // No solid, no profile, no preview: only the record of why.
        assert_eq!(outcome.outputs.len(), 1);
        assert_eq!(outcome.outputs[0].capability, Capability::OperationHistory);
        assert!(outcome.model.is_none());
        for name in ["part.stl", "part.obj", "profile.dxf", "preview.svg"] {
            assert!(!folder.path().join(name).exists(), "{fixture_name}: {name}");
        }
        assert!(folder.path().join("fabrication.json").is_file());
    }
}

#[test]
fn holes_off_the_material_or_over_an_edge_are_refused() {
    for (hole, code) in [
        (
            HoleSpec {
                x: 200.0,
                y: 10.0,
                diameter: 4.0,
            },
            "hole-outside-material",
        ),
        (
            HoleSpec {
                x: 119.0,
                y: 30.0,
                diameter: 4.0,
            },
            "contours-cross",
        ),
        (
            HoleSpec {
                x: 100.0,
                y: 20.0,
                diameter: 6.0,
            },
            "hole-outside-material",
        ),
        (
            HoleSpec {
                x: 105.0,
                y: 20.0,
                diameter: 20.0,
            },
            "hole-overlaps",
        ),
        (
            HoleSpec {
                x: 50.0,
                y: 30.0,
                diameter: 0.2,
            },
            "feature-too-small",
        ),
        (
            HoleSpec {
                x: 117.7,
                y: 30.0,
                diameter: 4.0,
            },
            "too-thin",
        ),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let document = run(
            "plate-mm.svg",
            &PlanOptions {
                holes: vec![hole],
                ..options()
            },
            folder.path(),
        );
        assert_eq!(result(&document).status, Status::Refused, "{hole:?}");
        assert!(
            codes(&document, Severity::Error).contains(&code.to_string()),
            "{hole:?}: {:?}",
            result(&document).checks
        );
    }
}

#[test]
fn a_repeated_outline_is_used_once_and_said_so() {
    let folder = tempfile::tempdir().unwrap();
    let document = run("duplicate.svg", &options(), folder.path());
    assert_eq!(result(&document).status, Status::Ok);
    assert!(codes(&document, Severity::Repaired).contains(&"duplicate-contour".to_string()));
    assert_eq!(result(&document).model.as_ref().unwrap().bodies, 1);
}

#[test]
fn an_unknown_size_is_required_or_estimated_never_assumed() {
    let folder = tempfile::tempdir().unwrap();
    let document = run("scaled-rotated.svg", &options(), &folder.path().join("a"));
    assert_eq!(document.frame.scale_status, ScaleStatus::Required);
    assert_eq!(document.source.declared_unit, None);
    assert_eq!(result(&document).status, Status::Refused);
    assert!(codes(&document, Severity::Error).contains(&"scale-required".to_string()));

    // Giving the scale later makes the same plan work, without the source.
    let mut plan = fabrication::load(&folder.path().join("a/fabrication.json")).unwrap();
    fabrication::set_parameter(&mut plan, "scale", 0.5).unwrap();
    let made = fabrication::execute(&plan, &folder.path().join("b")).unwrap();
    assert_eq!(result(&made).status, Status::Ok);
    assert_eq!(made.frame.scale_status, ScaleStatus::Specified);

    let estimated = run(
        "scaled-rotated.svg",
        &PlanOptions {
            assume_css_units: true,
            ..options()
        },
        &folder.path().join("c"),
    );
    assert_eq!(estimated.frame.scale_status, ScaleStatus::Estimated);
    assert!(codes(&estimated, Severity::Warning).contains(&"scale-estimated".to_string()));
    let model = result(&estimated).model.as_ref().unwrap();
    assert!((model.width - 80.0 * 25.4 / 96.0).abs() < 1e-6);
}

#[test]
fn changing_a_parameter_regenerates_from_the_operations_without_the_source() {
    let folder = tempfile::tempdir().unwrap();
    // Work on a copy so the source can be removed afterwards.
    let source = folder.path().join("plate.svg");
    std::fs::copy(fixture("plate-mm.svg"), &source).unwrap();
    let before = std::fs::read(&source).unwrap();
    let modified = std::fs::metadata(&source).unwrap().modified().unwrap();
    let first = fabrication::fabricate(
        &source,
        &folder.path().join("first"),
        &PlanOptions {
            thickness: 3.0,
            holes: vec![HoleSpec {
                x: 10.0,
                y: 10.0,
                diameter: 4.0,
            }],
            ..options()
        },
        None,
    )
    .unwrap();
    assert_eq!(result(&first).status, Status::Ok);
    assert_eq!(std::fs::read(&source).unwrap(), before);
    assert_eq!(
        std::fs::metadata(&source).unwrap().modified().unwrap(),
        modified
    );
    std::fs::remove_file(&source).unwrap();

    let mut plan = fabrication::load(&folder.path().join("first/fabrication.json")).unwrap();
    fabrication::set_parameter(&mut plan, "thickness", 5.0).unwrap();
    fabrication::set_parameter(&mut plan, "hole1.diameter", 6.0).unwrap();
    let second = fabrication::execute(&plan, &folder.path().join("second")).unwrap();
    assert_eq!(
        result(&second).status,
        Status::Ok,
        "{:?}",
        result(&second).reasons
    );
    // Same outline and operations; only the parameters changed.
    assert_eq!(second.outline, first.outline);
    assert_eq!(second.operations, first.operations);
    assert_eq!(second.source, first.source);
    let model = result(&second).model.as_ref().unwrap();
    assert_eq!(model.thickness, 5.0);
    let (min, max) = bounds(&binary_stl(&folder.path().join("second/part.stl")));
    assert!(close(max[2] - min[2], 5.0));
    let stl = binary_stl(&folder.path().join("second/part.stl"));
    let (inner, outer) = hole_radius(&stl, [10.0, 10.0], 4.5);
    assert!(close(inner, 3.0) && close(outer, 3.0));
    // The first run's files are untouched.
    let (min, max) = bounds(&binary_stl(&folder.path().join("first/part.stl")));
    assert!(close(max[2] - min[2], 3.0));
}

#[test]
fn outputs_say_which_is_operation_history_mesh_profile_or_picture() {
    let folder = tempfile::tempdir().unwrap();
    let document = run("plate-mm.svg", &options(), folder.path());
    let outcome = result(&document);
    let by_path = |path: &str| outcome.outputs.iter().find(|o| o.path == path).unwrap();
    let history = by_path("fabrication.json");
    assert_eq!(history.capability, Capability::OperationHistory);
    assert!(history.editable && history.readback.is_none());
    for mesh in ["part.stl", "part.ascii.stl", "part.obj"] {
        let output = by_path(mesh);
        assert_eq!(output.capability, Capability::Mesh);
        assert!(!output.editable && output.dimensional && output.readback.is_some());
    }
    assert_eq!(by_path("profile.dxf").capability, Capability::Profile2d);
    let preview = by_path("preview.svg");
    assert_eq!(preview.capability, Capability::VisualPreview);
    assert!(!preview.dimensional && preview.readback.is_none());
    let svg = std::fs::read_to_string(folder.path().join("preview.svg")).unwrap();
    assert!(
        svg.contains("data-capability=\"visual-preview\"")
            && svg.contains("not a manufacturing file")
    );
    let flags = &outcome.capabilities;
    assert!(flags.operation_history && flags.mesh && flags.profile_2d && flags.visual_preview);
    assert!(!flags.brep);
}

#[test]
fn a_proposal_is_recorded_apart_and_applied_only_on_request() {
    let folder = tempfile::tempdir().unwrap();
    let proposal: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("proposal-plate.json")).unwrap())
            .unwrap();

    let recorded = fabrication::fabricate(
        &fixture("plate-mm.svg"),
        &folder.path().join("recorded"),
        &options(),
        Some((&proposal, false)),
    )
    .unwrap();
    let kept = recorded.proposal.as_ref().unwrap();
    assert_eq!(kept.status, ProposalStatus::Recorded);
    assert_eq!(kept.operations.len(), 3);
    assert_eq!(recorded.parameters["thickness"], 3.0);
    assert_eq!(result(&recorded).model.as_ref().unwrap().thickness, 3.0);

    let applied = fabrication::fabricate(
        &fixture("plate-mm.svg"),
        &folder.path().join("applied"),
        &options(),
        Some((&proposal, true)),
    )
    .unwrap();
    assert_eq!(
        applied.proposal.as_ref().unwrap().status,
        ProposalStatus::Applied
    );
    assert_eq!(
        result(&applied).status,
        Status::Ok,
        "{:?}",
        result(&applied).reasons
    );
    let model = result(&applied).model.as_ref().unwrap();
    assert_eq!(model.thickness, 5.0);
    let mount = model.holes.iter().find(|h| h.from == "mount").unwrap();
    assert_eq!(mount.diameter, Some(4.0));
    let stl = result(&applied)
        .outputs
        .iter()
        .find(|o| o.path == "part.stl")
        .unwrap();
    assert!(
        stl.readback
            .as_ref()
            .unwrap()
            .comparisons
            .iter()
            .any(|c| c.quantity == "hole mount diameter" && c.within_tolerance)
    );
}

#[test]
fn a_proposal_with_code_is_rejected_and_never_run() {
    let folder = tempfile::tempdir().unwrap();
    let proposal: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("proposal-code.json")).unwrap())
            .unwrap();
    let recorded = fabrication::fabricate(
        &fixture("plate-mm.svg"),
        folder.path(),
        &options(),
        Some((&proposal, false)),
    )
    .unwrap();
    let kept = recorded.proposal.as_ref().unwrap();
    assert_eq!(kept.status, ProposalStatus::Rejected);
    assert!(
        kept.reasons
            .iter()
            .any(|r| r.contains("\"cadquery\"") && r.contains("never runs"))
    );
    assert!(kept.reasons.iter().any(|r| r.contains("operation 0")));
    // The plan's own operations made the part.
    assert_eq!(result(&recorded).status, Status::Ok);
    assert!(
        fabrication::fabricate(
            &fixture("plate-mm.svg"),
            &folder.path().join("applied"),
            &options(),
            Some((&proposal, true)),
        )
        .is_err()
    );
}

// ---------------------------------------------------------------------------
// The JSON schema, with a small validator for the keywords it uses.

fn validate(schema: &Value, root: &Value, value: &Value, at: &str, problems: &mut Vec<String>) {
    if let Some(reference) = schema["$ref"].as_str() {
        let name = reference.trim_start_matches("#/$defs/");
        return validate(&root["$defs"][name], root, value, at, problems);
    }
    if let Some(options) = schema["oneOf"].as_array() {
        let matching = options
            .iter()
            .filter(|option| {
                let mut inner = Vec::new();
                validate(option, root, value, at, &mut inner);
                inner.is_empty()
            })
            .count();
        if matching != 1 {
            problems.push(format!("{at}: matches {matching} of oneOf"));
        }
        return;
    }
    if let Some(constant) = schema.get("const")
        && constant != value
    {
        problems.push(format!("{at}: is not {constant}"));
    }
    if let Some(options) = schema["enum"].as_array()
        && !options.contains(value)
    {
        problems.push(format!("{at}: {value} is not one of {options:?}"));
    }
    if let Some(kind) = schema.get("type") {
        let kinds: Vec<&str> = match kind {
            Value::String(k) => vec![k.as_str()],
            Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        let fits = kinds.iter().any(|k| match *k {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            "number" => value.is_number(),
            "integer" => value.is_u64() || value.is_i64(),
            _ => false,
        });
        if !fits {
            problems.push(format!("{at}: {value} is not {kinds:?}"));
            return;
        }
    }
    if let (Some(minimum), Some(number)) = (schema["minimum"].as_f64(), value.as_f64())
        && number < minimum
    {
        problems.push(format!("{at}: {number} < {minimum}"));
    }
    if let (Some(minimum), Some(number)) = (schema["exclusiveMinimum"].as_f64(), value.as_f64())
        && number <= minimum
    {
        problems.push(format!("{at}: {number} <= {minimum}"));
    }
    if let Some(object) = value.as_object() {
        for key in schema["required"].as_array().into_iter().flatten() {
            if !object.contains_key(key.as_str().unwrap()) {
                problems.push(format!("{at}: {key} is required"));
            }
        }
        for (key, item) in object {
            let path = format!("{at}.{key}");
            if let Some(property) = schema["properties"].get(key) {
                validate(property, root, item, &path, problems);
            } else {
                match schema.get("additionalProperties") {
                    Some(Value::Bool(false)) if schema.get("properties").is_some() => {
                        problems.push(format!("{path}: not allowed"))
                    }
                    Some(extra @ Value::Object(_)) => validate(extra, root, item, &path, problems),
                    _ => {}
                }
            }
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(minimum) = schema["minItems"].as_u64()
            && (items.len() as u64) < minimum
        {
            problems.push(format!("{at}: fewer than {minimum} items"));
        }
        if let Some(maximum) = schema["maxItems"].as_u64()
            && (items.len() as u64) > maximum
        {
            problems.push(format!("{at}: more than {maximum} items"));
        }
        if let Some(item_schema) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                validate(item_schema, root, item, &format!("{at}[{index}]"), problems);
            }
        }
    }
}

#[test]
fn documents_follow_the_schema() {
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/fabrication-1.0.schema.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let folder = tempfile::tempdir().unwrap();
    let proposal: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("proposal-plate.json")).unwrap())
            .unwrap();
    let mut glb = options();
    glb.exports.push(ExportFormat::Glb);
    let runs = [
        (
            "plate-mm.svg",
            None,
            PlanOptions {
                rotate_deg: Some(15.0),
                ..glb
            },
        ),
        ("plate-mm.svg", Some((&proposal, true)), options()),
        (
            "plate.dxf",
            None,
            PlanOptions {
                origin: Origin::BboxCenter,
                ..options()
            },
        ),
        ("open-contour.svg", None, options()),
        ("scaled-rotated.svg", None, options()),
    ];
    for (index, (name, proposal, plan)) in runs.into_iter().enumerate() {
        let output = folder.path().join(index.to_string());
        fabrication::fabricate(&fixture(name), &output, &plan, proposal).unwrap();
        let written: Value = serde_json::from_str(
            &std::fs::read_to_string(output.join("fabrication.json")).unwrap(),
        )
        .unwrap();
        let mut problems = Vec::new();
        validate(&schema, &schema, &written, "$", &mut problems);
        assert!(problems.is_empty(), "{name}: {problems:#?}");
    }
    // The validator does reject what the schema forbids.
    let mut problems = Vec::new();
    let bad = serde_json::json!({"schema": "document-svg/fabrication", "operations": [{"op": "script", "code": "x"}]});
    validate(&schema, &schema, &bad, "$", &mut problems);
    assert!(problems.iter().any(|p| p.contains("oneOf")));
}

// ---------------------------------------------------------------------------
// The command line.

fn docsvg() -> Command {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
}

#[test]
fn the_command_makes_regenerates_and_refuses() {
    let folder = tempfile::tempdir().unwrap();
    let out = folder.path().join("out");
    let made = docsvg()
        .arg("fabricate")
        .arg(fixture("plate-mm.svg"))
        .args([
            "--thickness",
            "3",
            "--hole",
            "10,10,4",
            "--formats",
            "stl,obj,dxf",
            "--json",
        ])
        .arg("--output")
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    let json: Value = serde_json::from_slice(&made.stdout).unwrap();
    assert_eq!(json["result"]["status"], "ok");
    assert_eq!(json["parameters"]["hole1.diameter"], 4.0);

    let again = docsvg()
        .arg("fabricate")
        .arg("--plan")
        .arg(&out)
        .args(["--set", "thickness=6", "--set", "hole1.x=20"])
        .arg("--output")
        .arg(folder.path().join("again"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&again.stdout);
    assert!(
        again.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&again.stderr)
    );
    assert!(text.contains("120.0000 x 60.0000 x 6.0000 mm"), "{text}");
    assert!(text.contains("Status: ok"));

    let refused = docsvg()
        .arg("fabricate")
        .arg(fixture("self-intersecting.svg"))
        .arg("--output")
        .arg(folder.path().join("refused"))
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1));
    let text = String::from_utf8_lossy(&refused.stdout);
    assert!(
        text.contains("self-intersection") && text.contains("bow-tie"),
        "{text}"
    );

    let unknown = docsvg()
        .arg("fabricate")
        .arg(fixture("scaled-rotated.svg"))
        .arg("--output")
        .arg(folder.path().join("unknown"))
        .output()
        .unwrap();
    assert_eq!(unknown.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&unknown.stdout).contains("scale-required"));
}

/// Decode the two tightly packed accessors without using the production reader.
fn glb_plate(bytes: &[u8], height: f64) -> Value {
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!(&bytes[..4], b"glTF");
    assert_eq!(u32_at(4), 2);
    assert_eq!(u32_at(8), bytes.len());
    let end = 20 + u32_at(12);
    assert_eq!(end % 4, 0);
    assert_eq!(&bytes[16..20], b"JSON");
    let root: Value = serde_json::from_slice(&bytes[20..end]).unwrap();
    assert_eq!(&bytes[end + 4..end + 8], b"BIN\0");
    let start = end + 8;
    assert_eq!(start + u32_at(end), bytes.len());
    assert_eq!(root["buffers"][0]["byteLength"], u32_at(end));
    assert!(root["buffers"][0].get("uri").is_none());
    assert!(!root.to_string().contains("plate-mm.svg"));
    let indices = start + root["bufferViews"][1]["byteOffset"].as_u64().unwrap() as usize;
    assert_eq!(
        indices - start,
        12 * root["accessors"][0]["count"].as_u64().unwrap() as usize
    );
    assert_eq!(
        bytes.len() - indices,
        4 * root["accessors"][1]["count"].as_u64().unwrap() as usize
    );
    let triangles: Vec<_> = (indices..bytes.len())
        .step_by(12)
        .map(|i| {
            [i, i + 4, i + 8].map(|j| {
                let pos = start + 12 * u32_at(j);
                assert!(pos + 12 <= indices);
                [pos, pos + 4, pos + 8].map(|k| f32::from_bits(u32_at(k) as u32) as f64)
            })
        })
        .collect();
    let (min, max) = bounds(&triangles);
    for (name, actual, want) in [
        ("min", min, [0., 0., -0.060]),
        ("max", max, [0.120, height / 1000., 0.]),
    ] {
        for k in 0..3 {
            assert!((actual[k] - want[k]).abs() < 1e-8);
            assert_eq!(
                root["accessors"][0][name][k].as_f64().unwrap() as f32,
                actual[k] as f32
            );
        }
    }
    // Inverse rotation, in mm. Reflection or reversed winding negates volume.
    let mm: Vec<_> = triangles
        .iter()
        .map(|t| t.map(|[x, y, z]| [x * 1000., -z * 1000., y * 1000.]))
        .collect();
    let (lo, hi) = hole_radius(&mm, [100., 20.], 5.);
    assert!(close(lo, 4.) && close(hi, 4.));
    let volume = mm
        .iter()
        .map(|[a, b, c]| {
            a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0])
        })
        .sum::<f64>()
        / 6.;
    assert!((volume / height - (7200. - 16. * std::f64::consts::PI)).abs() < 0.3);
    root["nodes"][0]["extras"].clone()
}

#[test]
fn glb_cli_keeps_dimensions_orientation_and_recipe_identity() {
    let dir = tempfile::tempdir().unwrap();
    let source = fixture("plate-mm.svg");
    let original = std::fs::read(&source).unwrap();
    for (unit, thickness) in [("mm", 3.), ("in", 3. / 25.4)] {
        let out = dir.path().join(unit);
        let made = docsvg()
            .arg("fabricate")
            .arg(&source)
            .args([
                "--unit",
                unit,
                "--thickness",
                &thickness.to_string(),
                "--formats",
                "glb",
                "--output",
            ])
            .arg(&out)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let recipe = out.join("fabrication.json");
        let saved = std::fs::read(&recipe).unwrap();
        let document: FabricationDocument = serde_json::from_slice(&saved).unwrap();
        let file = &result(&document).outputs[1];
        assert!(file.readback.as_ref().unwrap().passed && file.dimensional && !file.editable);
        let bytes = std::fs::read(out.join("part.glb")).unwrap();
        let extras = glb_plate(&bytes, 3.);
        assert_eq!(extras["frameUnit"], unit);
        assert_eq!(extras["sourceSha256"], document.source.sha256);
        assert_eq!(
            extras["partId"],
            format!("sha256:{}#part", document.source.sha256)
        );
        if unit == "mm" {
            for h in [3, 6] {
                let next = dir.path().join(h.to_string());
                let again = docsvg()
                    .args(["fabricate", "--plan"])
                    .arg(&recipe)
                    .args(["--set", &format!("thickness={h}"), "--output"])
                    .arg(&next)
                    .output()
                    .unwrap();
                assert!(again.status.success(), "{again:?}");
                let replay = std::fs::read(next.join("part.glb")).unwrap();
                assert_eq!(glb_plate(&replay, h.into()), extras);
                assert_eq!(replay == bytes, h == 3);
                assert_eq!(saved, std::fs::read(&recipe).unwrap());
            }
        }
        let model = fabrication::evaluate(&document).model.unwrap();
        let expected = readback::Expected::from_document(&document, &model);
        let damaged = out.join("damaged.glb");
        let mut corrupt = bytes;
        let n = corrupt.len();
        corrupt[n - 4..].fill(255);
        std::fs::write(&damaged, corrupt).unwrap();
        assert!(!readback::check_mesh_file(&damaged, &expected).passed);
    }
    assert_eq!(original, std::fs::read(&source).unwrap());
}

#[test]
fn glb_is_opt_in_and_refuses_open_or_uncalibrated_outlines() {
    let dir = tempfile::tempdir().unwrap();
    let default = run("plate-mm.svg", &PlanOptions::default(), dir.path());
    assert_eq!(result(&default).status, Status::Ok);
    assert!(!dir.path().join("part.glb").exists());
    for name in ["open-contour.svg", "scaled-rotated.svg"] {
        let out = dir.path().join(name);
        let refused = docsvg()
            .arg("fabricate")
            .arg(fixture(name))
            .args(["--formats", "glb", "--output"])
            .arg(&out)
            .output()
            .unwrap();
        assert_eq!(refused.status.code(), Some(1));
        assert!(!out.join("part.glb").exists());
        let doc: Value =
            serde_json::from_slice(&std::fs::read(out.join("fabrication.json")).unwrap()).unwrap();
        assert_eq!(doc["result"]["status"], "refused");
    }
}

#[test]
fn glb_readback_detects_a_shift_even_when_every_dimension_is_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("rect.svg");
    std::fs::write(&source, r#"<svg xmlns="http://www.w3.org/2000/svg" width="125mm" height="62.5mm" viewBox="0 0 125 62.5"><rect width="125" height="62.5"/></svg>"#).unwrap();
    let seed = dir.path().join("seed");
    let made = docsvg()
        .arg("fabricate")
        .arg(&source)
        .args([
            "--formats",
            "glb",
            "--rotate",
            "0",
            "--thickness",
            "3.125",
            "--tolerance",
            "0.01",
            "--output",
        ])
        .arg(&seed)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let original = std::fs::read(seed.join("fabrication.json")).unwrap();
    // At 2^17 metres, f32 positions are 15.625 mm apart. Both ends
    // round the same way: the size, volume and topology still match.
    for (name, origin, shift, axis, expected, measured) in [
        (
            "x",
            "bbox-min",
            [131_072_007., 0., 0.],
            "x_min",
            0.0_f64,
            -7.,
        ),
        ("y", "bbox-min", [0., -131_072_069.5, 0.], "y_min", 0., 7.),
        (
            "near",
            "bbox-min",
            [131_072_000.005, 0., 0.],
            "x_min",
            0.,
            -0.005,
        ),
        (
            "center",
            "bbox-center",
            [31.25, -12.5, 0.],
            "y_min",
            -31.25,
            -31.25,
        ),
    ] {
        let mut plan: Value = serde_json::from_slice(&original).unwrap();
        plan["frame"]["origin"] = origin.into();
        let placement = plan["operations"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap();
        assert_eq!(placement["op"], "placement");
        placement["translate"] = serde_json::json!(shift);
        let copy = dir.path().join(format!("{name}.json"));
        std::fs::write(&copy, serde_json::to_vec(&plan).unwrap()).unwrap();
        let out = dir.path().join(name);
        let replay = docsvg()
            .args(["fabricate", "--plan"])
            .arg(copy)
            .args(["--json", "--output"])
            .arg(&out)
            .output()
            .unwrap();
        let pass = (measured - expected).abs() <= TOLERANCE;
        assert_eq!(
            replay.status.code(),
            Some(if pass { 0 } else { 1 }),
            "{name}"
        );
        assert!(out.join("part.glb").is_file());
        let doc: FabricationDocument = serde_json::from_slice(&replay.stdout).unwrap();
        let outcome = result(&doc);
        assert_eq!(
            outcome.status,
            if pass {
                Status::Ok
            } else {
                Status::ReadbackFailed
            }
        );
        let file = outcome.outputs.iter().find(|o| o.format == "glb").unwrap();
        let check = file.readback.as_ref().unwrap();
        assert_eq!(check.passed, pass);
        assert_eq!(check.watertight, Some(true));
        let min = check
            .comparisons
            .iter()
            .find(|c| c.quantity == axis)
            .unwrap();
        assert_eq!(min.expected, expected);
        assert!((min.measured - measured).abs() < 1e-6);
        assert_eq!(min.allowed, TOLERANCE);
        assert_eq!(min.within_tolerance, pass);
        assert!(
            check
                .comparisons
                .iter()
                .all(|c| c.quantity == axis || c.within_tolerance)
        );
    }
}

/// The `unit` attribute of a written 3MF model, read here without the crate.
fn threemf_unit(path: &Path) -> String {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut model = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("3D/3dmodel.model").unwrap(),
        &mut model,
    )
    .unwrap();
    let rest = model.split("<model unit=\"").nth(1).unwrap();
    rest.split('"').next().unwrap().to_string()
}

#[test]
fn threemf_declares_the_frame_unit_and_reads_back() {
    for (unit, thickness, declared) in [
        (Unit::Mm, 3.0, "millimeter"),
        (Unit::Cm, 0.3, "centimeter"),
        (Unit::In, 0.125, "inch"),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let document = run(
            "plate-mm.svg",
            &PlanOptions {
                unit,
                thickness,
                exports: vec![ExportFormat::ThreeMf],
                ..PlanOptions::default()
            },
            folder.path(),
        );
        assert_eq!(
            result(&document).status,
            Status::Ok,
            "{:?}",
            result(&document).reasons
        );
        let path = folder.path().join("part.3mf");
        assert_eq!(threemf_unit(&path), declared);
        let output = result(&document)
            .outputs
            .iter()
            .find(|output| output.format == "3mf")
            .unwrap();
        assert_eq!(output.capability, Capability::Mesh);
        assert!(output.readback.as_ref().unwrap().passed);
    }
}

#[test]
fn threemf_readback_catches_a_mesh_that_is_not_closed() {
    let folder = tempfile::tempdir().unwrap();
    let document = run(
        "plate-mm.svg",
        &PlanOptions {
            exports: vec![ExportFormat::ThreeMf],
            ..PlanOptions::default()
        },
        folder.path(),
    );
    assert_eq!(result(&document).status, Status::Ok);
    let path = folder.path().join("part.3mf");
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let mut model = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("3D/3dmodel.model").unwrap(),
        &mut model,
    )
    .unwrap();
    // Drop the first triangle: the part now has a hole in its skin.
    let start = model.find("<triangle ").unwrap();
    let end = start + model[start..].find("/>").unwrap() + 2;
    model.replace_range(start..end, "");
    let damaged = folder.path().join("damaged.3mf");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&damaged).unwrap());
    for name in ["[Content_Types].xml", "_rels/.rels"] {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut archive.by_name(name).unwrap(), &mut text).unwrap();
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
    }
    zip.start_file("3D/3dmodel.model", zip::write::SimpleFileOptions::default())
        .unwrap();
    std::io::Write::write_all(&mut zip, model.as_bytes()).unwrap();
    zip.finish().unwrap();

    let model = fabrication::evaluate(&document).model.unwrap();
    let expected = readback::Expected::from_document(&document, &model);
    let readback = readback::check_mesh_file(&damaged, &expected);
    assert!(!readback.passed);
    assert!(
        readback.problems.iter().any(|p| p.contains("not closed")),
        "{:?}",
        readback.problems
    );
}
