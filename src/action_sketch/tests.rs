use super::*;
use crate::binding::model::ClockStatus;
use crate::ir::Matrix;

pub(crate) fn sample() -> RobotSketch {
    RobotSketch {
        format: FORMAT.into(),
        schema_version: SCHEMA_VERSION.into(),
        session_id: "demo-01".into(),
        task_id: "place-cup".into(),
        step_id: Some("step-02".into()),
        sketch_id: "sketch-02".into(),
        plan_revision: 4,
        reference_observation_id: "obs-0042".into(),
        source: SourceRef {
            kind: SourceKind::CameraFrame,
            content_hash: format!("sha256:{}", "0".repeat(64)),
            file_name: Some("frame-0042.png".into()),
            document_id: None,
            page_id: None,
            display_revision: None,
        },
        observation: ObservationRef {
            id: "obs-0042".into(),
            camera_id: Some("base-camera".into()),
            frame_id: Some("base_camera_optical".into()),
            captured_at: "2026-12-12T01:02:03.000Z".into(),
            received_at: None,
            clock_domain: "recording-01".into(),
            clock_status: ClockStatus::Synced,
            sequence: Some(42),
            width: 640.0,
            height: 480.0,
            calibration_id: Some("calib-base".into()),
            calibration_revision: Some(RevisionLabel::Number(3)),
        },
        display: DisplayState {
            display_asset_revision: 8,
            viewport_revision: 1,
            image_to_view: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            steps: Vec::new(),
            view_width: None,
            view_height: None,
            viewport: None,
        },
        space: Space {
            kind: SpaceKind::ImagePixel,
            origin: SpaceOrigin::TopLeft,
            unit: None,
        },
        primitives: vec![
            Primitive::boxed("cup-region", [120.0, 180.0, 220.0, 290.0]),
            Primitive::point("grasp-point", [170.0, 230.0]),
            Primitive::point("goal-point", [430.0, 260.0]),
            Primitive::arrow_between("move-cue", "grasp-point", "goal-point"),
        ],
        relations: vec![
            Relation {
                id: "r1".into(),
                kind: RelationKind::PartOf,
                from: "grasp-point".into(),
                to: "cup-region".into(),
            },
            Relation {
                id: "r2".into(),
                kind: RelationKind::MoveTo,
                from: "cup-region".into(),
                to: "goal-point".into(),
            },
        ],
        intent: Some(Intent {
            operation: "pick-and-place".into(),
            target_ref: Some("cup-region".into()),
            destination_ref: Some("goal-point".into()),
            resolution: IntentResolution::ImageOnly,
            instruction: Some("put the cup on the tray".into()),
            rationale: None,
        }),
        provenance: Provenance {
            kind: ProvenanceKind::HumanEdit,
            parent_revision: Some(3),
            actor: None,
            model: None,
            run_id: None,
            patch_id: None,
            at: None,
        },
        review: Review::default(),
        times: Times::default(),
    }
}

#[test]
fn the_sample_is_valid_and_hashes_are_stable() {
    let sketch = sample();
    let report = validate(&sketch, &ValidateOptions::default());
    assert!(report.is_valid(), "{:?}", report.issues);
    assert_eq!(canonical_hash(&sketch), canonical_hash(&sketch.clone()));
    let mut reviewed = sketch.clone();
    reviewed.review.note = Some("seen".into());
    assert_eq!(content_hash(&reviewed), content_hash(&sketch));
    assert_ne!(canonical_hash(&reviewed), canonical_hash(&sketch));
}

fn close(a: Matrix, b: Matrix) -> bool {
    a.iter().zip(b.iter()).all(|(x, y)| (x - y).abs() < 1e-9)
}

#[test]
fn view_steps_compose_and_invert() {
    let steps = vec![
        ViewStep::Crop {
            x: 40.0,
            y: 20.0,
            width: 560.0,
            height: 420.0,
        },
        ViewStep::Mirror {
            axis: MirrorAxis::Horizontal,
        },
        ViewStep::Rotate { quarter_turns: 1 },
        ViewStep::Letterbox {
            width: 800.0,
            height: 800.0,
        },
    ];
    let (matrix, size) = compose_steps(&steps, 640.0, 480.0).unwrap();
    assert_eq!(size, [800.0, 800.0]);
    // The crop's top-left corner, mirrored to the right edge, turned to
    // the bottom-right, then letterboxed.
    let corner = crate::sdk::geometry::apply(matrix, [40.0, 20.0]);
    let scale = (800.0_f64 / 420.0).min(800.0 / 560.0);
    let expected = [420.0 * scale + (800.0 - 420.0 * scale) / 2.0, 560.0 * scale];
    assert!(
        (corner[0] - expected[0]).abs() < 1e-9 && (corner[1] - expected[1]).abs() < 1e-9,
        "{corner:?} {expected:?}"
    );
    let mut sketch = sample();
    sketch.display.image_to_view = matrix;
    sketch.display.steps = steps;
    sketch.display.viewport = Some(ViewportState {
        zoom: 1.75,
        pan: [30.0, -12.0],
        device_pixel_ratio: 2.0,
    });
    assert!(validate(&sketch, &ValidateOptions::default()).is_valid());
    assert!(
        round_trip_error(&sketch, Target::View, None).unwrap() < transform::ROUND_TRIP_TOLERANCE_PX
    );
    assert!(
        round_trip_error(&sketch, Target::Device, None).unwrap()
            < transform::ROUND_TRIP_TOLERANCE_PX
    );
    sketch.display.image_to_view = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let report = validate(&sketch, &ValidateOptions::default());
    assert_eq!(report.codes(), ["transform_mismatch"]);
    assert!(close(
        compose_steps(&[ViewStep::Rotate { quarter_turns: 4 }], 2.0, 3.0)
            .unwrap()
            .0,
        crate::ir::IDENTITY
    ));
}

#[test]
fn page_placement_is_explicit() {
    let sketch = sample();
    assert!(project(&sketch, Target::Page, None).is_err());
    let placement = PagePlacement {
        page_id: "p1".into(),
        rect: [72.0, 72.0, 320.0, 240.0],
    };
    let projection = project(&sketch, Target::Page, Some(&placement)).unwrap();
    assert_eq!(projection.unit, "pt");
    let point = &projection.primitives[1];
    assert_eq!(point.canonical, vec![[170.0, 230.0]]);
    assert_eq!(point.projected, vec![[72.0 + 85.0, 72.0 + 115.0]]);
    let back = unproject(&sketch, Target::Page, Some(&placement), point.projected[0]).unwrap();
    assert!((back[0] - 170.0).abs() < 1e-9 && (back[1] - 230.0).abs() < 1e-9);
}

#[test]
fn extract_answers_finds_the_last_and_partial_blocks() {
    let (answers, partial) =
        extract_answers("<BOR>x<EOR><answer>{}</answer><answer>{\"point\":[1,2]}</answer>");
    assert_eq!(answers.len(), 2);
    assert!(!partial);
    let (_, partial) = extract_answers("<answer>{\"point\":");
    assert!(partial);
    assert_eq!(decode_answer("{\"bbox\": [1, 2, 3, 4]}").unwrap().len(), 1);
    let unknown = decode_answer("{\"lasso\": [1, 2]}").unwrap_err();
    assert_eq!(unknown[0].code, "unknown_symbol");
}
