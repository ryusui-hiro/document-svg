use std::collections::BTreeMap;
use std::path::Path;

use super::*;
use crate::sdk::manifest::sha256_hex;
use crate::simtest::{Calibration, KinematicAdapter, Verdict};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/counterexample")
            .join(name),
    )
    .unwrap()
}

fn spec_value() -> serde_json::Value {
    serde_json::from_slice(&fixture("aisle.json")).unwrap()
}

fn spec_of(value: &serde_json::Value) -> Spec {
    parse_spec(&value.to_string()).unwrap()
}

fn inputs() -> Inputs {
    Inputs {
        drawing: fixture("warehouse.svg"),
        contract: fixture("warehouse.json"),
        assets: BTreeMap::new(),
    }
}

fn codes(refusals: &[crate::simtest::Refusal]) -> Vec<&str> {
    refusals.iter().map(|r| r.code.as_str()).collect()
}

fn refused(value: &serde_json::Value, inputs: &Inputs) -> Vec<String> {
    let refusals = check(&spec_of(value), inputs, &KinematicAdapter::new()).unwrap_err();
    codes(&refusals).into_iter().map(str::to_string).collect()
}

#[test]
fn the_same_specification_and_seed_give_the_same_bytes() {
    let spec = spec_of(&spec_value());
    let first = generate(&spec, &inputs(), &KinematicAdapter::new()).unwrap();
    let second = generate(&spec, &inputs(), &KinematicAdapter::new()).unwrap();
    assert_eq!(first.files, second.files);
    // Every file but the manifest is listed in it with its hash.
    assert_eq!(first.manifest.files.len() + 1, first.files.len());
    for entry in &first.manifest.files {
        assert_eq!(sha256_hex(&first.files[&entry.path]), entry.sha256);
    }
    // Another seed is recorded, and changes nothing for a sweep.
    let mut value = spec_value();
    value["generator"]["seed"] = 1.into();
    let reseeded = generate(&spec_of(&value), &inputs(), &KinematicAdapter::new()).unwrap();
    assert_eq!(reseeded.manifest.generator.seed, 1);
    assert_eq!(reseeded.files["cases.jsonl"], first.files["cases.jsonl"]);
}

#[test]
fn the_mvp_sweep_counts_every_case_once() {
    let dataset = generate(&spec_of(&spec_value()), &inputs(), &KinematicAdapter::new()).unwrap();
    let summary = &dataset.manifest.summary;
    assert_eq!(summary.total, 20);
    assert_eq!(summary.generated, 19);
    assert_eq!(summary.proposed, 1);
    assert_eq!(
        summary.pass + summary.fail + summary.invalid + summary.excluded + summary.incomplete,
        summary.total
    );
    assert_eq!((summary.pass, summary.fail, summary.invalid), (9, 9, 2));
    assert_eq!(summary.runs, 18);
    for count in summary.expectations.values() {
        assert_eq!(
            count.pass + count.fail + count.unknown + count.not_run,
            summary.total
        );
        assert_eq!(count.not_run, 2);
    }
    let status = |id: &str| {
        dataset
            .cases
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.status)
            .unwrap()
    };
    assert_eq!(status("case-0000"), CaseStatus::Pass);
    // Shelf spacing 10 mm: the route runs through shelf-b.
    assert_eq!(status("case-0001"), CaseStatus::Fail);
    // 45 mm puts shelf-b outside the floor: invalid, not a failure.
    assert_eq!(status("case-0008"), CaseStatus::Invalid);
    assert_eq!(dataset.cases[8].violations[0].code, "constraint_inside");
    assert!(dataset.cases[8].run.is_none());
    // The pallet pushed into shelf-a.
    assert_eq!(dataset.cases[9].violations[0].code, "constraint_clear");
    // The proposal is kept apart from the adopted values.
    let proposal = &dataset.cases[19];
    assert_eq!(proposal.origin, CaseOrigin::Proposal);
    assert_eq!(
        proposal.proposal.as_ref().unwrap().origin,
        ProposalOrigin::Ai
    );
    assert_eq!(proposal.values[0].proposed, Some(19.0));
    assert_eq!(proposal.values[0].adopted, Some(19.0));
    assert_eq!(proposal.values[2].proposed, None);
    // The optional physical property is listed as omitted, not used.
    assert!(
        dataset
            .manifest
            .environment
            .physics
            .omitted
            .iter()
            .any(|o| o.name == "friction")
    );
    assert!(!dataset.manifest.environment.evaluation.visual_similarity);
}

#[test]
fn a_case_changes_only_what_its_parameter_names() {
    let dataset = generate(&spec_of(&spec_value()), &inputs(), &KinematicAdapter::new()).unwrap();
    let base = &dataset.cases[0];
    assert!(base.changes.is_empty());
    assert_eq!(
        base.contract_sha256.as_deref(),
        Some(dataset.manifest.scene.contract_sha256.as_str())
    );
    assert_eq!(base.fixed.len(), 4);
    for case in &dataset.cases[1..19] {
        let varied: Vec<&CaseValue> = case.values.iter().filter(|v| v.varied).collect();
        assert_eq!(varied.len(), 1, "{}", case.id);
        assert_eq!(case.fixed.len(), 3, "{}", case.id);
        assert!(!case.fixed.contains(&varied[0].parameter));
        let prefix = match varied[0].parameter.as_str() {
            "aisle-gap" => "/conditions/2/geometry/",
            "pallet-y" => "/conditions/3/geometry/",
            "x-dropout" => "/scenario/events/0",
            "speed" => "/scenario/controller/speed",
            other => panic!("{other}"),
        };
        assert!(!case.changes.is_empty(), "{}", case.id);
        assert!(
            case.changes.iter().all(|c| c.path.starts_with(prefix)),
            "{}: {:?}",
            case.id,
            case.changes
        );
        assert!(
            case.provenance
                .iter()
                .all(|p| p.parameter == varied[0].parameter)
        );
    }
    // The gap moves shelf-b by (10 - 30) mm along y.
    let gap = &dataset.cases[1];
    assert_eq!(gap.changes[0].from, Some(65.0.into()));
    assert_eq!(gap.changes[0].to, Some(45.0.into()));
    assert_eq!(gap.provenance[0].element_id.as_deref(), Some("shelf-b"));
    assert!(gap.provenance[0].selector.is_some());
}

#[test]
fn the_search_shrinks_each_falsified_expectation_to_its_boundary() {
    let dataset = generate(&spec_of(&spec_value()), &inputs(), &KinematicAdapter::new()).unwrap();
    assert_eq!(dataset.manifest.summary.shrunk, 3);
    let minimal = |expectation: &str| {
        let falsification = dataset
            .manifest
            .falsifications
            .iter()
            .find(|f| f.expectation == expectation)
            .unwrap();
        let id = falsification.minimal.clone().unwrap();
        dataset.cases.iter().find(|c| c.id == id).unwrap().clone()
    };
    let shelf = minimal("clear-of-shelf-b");
    assert_eq!(shelf.origin, CaseOrigin::Shrink);
    assert_eq!(shelf.status, CaseStatus::Fail);
    let shrink = shelf.shrink.as_ref().unwrap();
    assert_eq!(shrink.from, "case-0001");
    assert_eq!(shrink.boundaries[0].parameter, "aisle-gap");
    assert_eq!(shrink.boundaries[0].failing, 20.0);
    assert_eq!(shrink.boundaries[0].passing, Some(20.5));
    let dropout = minimal("reaches-goal");
    assert_eq!(dropout.shrink.as_ref().unwrap().boundaries[0].failing, 3.0);
    assert_eq!(
        dropout.shrink.as_ref().unwrap().boundaries[0].passing,
        Some(2.0)
    );
    // never-stops shrinks to the same scene and points at the same case.
    assert_eq!(minimal("never-stops").id, dropout.id);
    let pallet = minimal("clear-of-pallet");
    assert_eq!(pallet.shrink.as_ref().unwrap().boundaries[0].failing, 2.0);
    assert!(dataset.manifest.search.trials <= dataset.manifest.search.max_trials);
    // A failing assertion of the shrunk case points back at the element.
    let failed = shelf
        .assertions
        .iter()
        .find(|a| a.verdict == Verdict::Fail)
        .unwrap();
    assert_eq!(failed.elements, vec!["shelf-b".to_string()]);
}

#[test]
fn overlays_draw_each_case_and_the_summary_back_on_the_drawing() {
    let dataset = generate(&spec_of(&spec_value()), &inputs(), &KinematicAdapter::new()).unwrap();
    let overlay = String::from_utf8(dataset.files["cases/case-0001/overlay.svg"].clone()).unwrap();
    assert!(overlay.contains("id=\"docsvg-simtest\""));
    assert!(
        overlay
            .contains("id=\"docsvg-counterexample\" data-case=\"case-0001\" data-status=\"fail\"")
    );
    assert!(overlay.contains(
        "data-base-of=\"shelf-b\" data-element-id=\"shelf-b\" data-parameter=\"aisle-gap\""
    ));
    assert!(overlay.contains("data-stop="));
    let invalid = String::from_utf8(dataset.files["cases/case-0008/overlay.svg"].clone()).unwrap();
    assert!(invalid.contains("data-status=\"invalid\""));
    assert!(invalid.contains("constraint_inside"));
    assert!(!dataset.files.contains_key("cases/case-0008/trace.jsonl"));
    let summary = String::from_utf8(dataset.files["overlay.svg"].clone()).unwrap();
    assert!(summary.contains("id=\"docsvg-counterexample-summary\""));
    assert_eq!(
        summary.matches("data-status=\"fail\" data-origin").count(),
        9 + 3
    );
    assert!(summary.contains("20 cases: 9 pass, 9 fail, 2 invalid"));
    for svg in [&overlay, &invalid, &summary] {
        crate::reverse::validate_svg_document(svg.as_bytes(), 0).unwrap();
    }
}

#[test]
fn mismatched_frames_units_calibrations_and_revisions_are_refused() {
    let mut value = spec_value();
    value["scene"]["frame"]["unit"] = "cm".into();
    assert_eq!(refused(&value, &inputs()), ["unit_mismatch"]);

    let mut value = spec_value();
    value["scene"]["frame"]["id"] = "other".into();
    assert_eq!(refused(&value, &inputs()), ["frame_mismatch"]);

    let mut value = spec_value();
    value["scene"]["frame"]["calibration"] = serde_json::json!({"id": "aisle", "version": "2"});
    assert_eq!(refused(&value, &inputs()), ["calibration_mismatch"]);

    // The adapter's calibration must be the contract's (simtest preflight).
    let mut contract: serde_json::Value =
        serde_json::from_slice(&fixture("warehouse.json")).unwrap();
    contract["frame"]["calibration"] = serde_json::json!({"id": "aisle", "version": "2"});
    let calibrated = Inputs {
        contract: contract.to_string().into_bytes(),
        ..inputs()
    };
    let mut value = spec_value();
    value["scene"]["frame"]["calibration"] = serde_json::json!({"id": "aisle", "version": "2"});
    let adapter = KinematicAdapter::with_calibration(Calibration {
        id: "aisle".into(),
        version: "1".into(),
    });
    let refusals = check(&spec_of(&value), &calibrated, &adapter).unwrap_err();
    assert_eq!(codes(&refusals), ["calibration_mismatch"]);
    let adapter = KinematicAdapter::with_calibration(Calibration {
        id: "aisle".into(),
        version: "2".into(),
    });
    assert!(check(&spec_of(&value), &calibrated, &adapter).is_ok());

    let mut value = spec_value();
    value["parameters"][0]["unit"] = "cm".into();
    assert_eq!(refused(&value, &inputs()), ["unit_mismatch"]);
    let mut value = spec_value();
    value["parameters"][3]["unit"] = "mm".into();
    assert_eq!(refused(&value, &inputs()), ["unit_mismatch"]);

    // A pinned drawing revision that is not the drawing's.
    let mut value = spec_value();
    value["scene"]["drawing"]["sha256"] = "0".repeat(64).into();
    assert_eq!(refused(&value, &inputs()), ["stale_document"]);
    let mut value = spec_value();
    value["scene"]["contract"]["sha256"] = "0".repeat(64).into();
    assert_eq!(refused(&value, &inputs()), ["stale_contract"]);

    // A contract bound to an earlier drawing.
    let draft =
        crate::simtest::parse_contract(std::str::from_utf8(&fixture("warehouse.json")).unwrap())
            .unwrap();
    let bound = crate::simtest::bind(
        &draft,
        &fixture("warehouse.svg"),
        &crate::simtest::BindOptions::default(),
    )
    .unwrap();
    let moved = String::from_utf8(fixture("warehouse.svg"))
        .unwrap()
        .replace("y=\"65\"", "y=\"66\"");
    let stale = Inputs {
        drawing: moved.into_bytes(),
        contract: bound.to_json().unwrap().into_bytes(),
        assets: BTreeMap::new(),
    };
    assert_eq!(refused(&spec_value(), &stale), ["stale_document"]);
    // The same bound contract with its own drawing is accepted.
    let fresh = Inputs {
        contract: bound.to_json().unwrap().into_bytes(),
        ..inputs()
    };
    assert!(check(&spec_of(&spec_value()), &fresh, &KinematicAdapter::new()).is_ok());
}

#[test]
fn missing_assets_unsupported_physics_and_bad_parameters_are_refused() {
    let mut value = spec_value();
    value["scene"]["assets"] = serde_json::json!([{"id": "robot", "path": "robot.json", "sha256": sha256_hex(b"profile")}]);
    assert_eq!(refused(&value, &inputs()), ["missing_asset"]);
    let mut with = inputs();
    with.assets
        .insert("robot".into(), b"another profile".to_vec());
    assert_eq!(refused(&value, &with), ["stale_asset"]);
    with.assets.insert("robot".into(), b"profile".to_vec());
    let prepared = check(&spec_of(&value), &with, &KinematicAdapter::new()).unwrap();
    assert!(prepared.assets.iter().any(|a| a.id == "robot"));

    let mut value = spec_value();
    value["physics"][0]["required"] = true.into();
    assert_eq!(refused(&value, &inputs()), ["unsupported_property"]);

    let mut value = spec_value();
    value["parameters"][1]["kind"] = "friction".into();
    assert_eq!(refused(&value, &inputs()), ["unsupported_parameter"]);

    let mut value = spec_value();
    value["parameters"][1]["condition"] = "route".into();
    assert!(refused(&value, &inputs()).contains(&"unsupported_parameter".to_string()));

    let mut value = spec_value();
    value["parameters"][1]["condition"] = "nowhere".into();
    assert!(refused(&value, &inputs()).contains(&"missing_condition".to_string()));

    let mut value = spec_value();
    value["parameters"][2]["channel"] = "z-encoder".into();
    assert_eq!(refused(&value, &inputs()), ["missing_channel"]);

    let mut value = spec_value();
    value["parameters"][0]["levels"] = serde_json::json!([5, 50]);
    assert!(
        refused(&value, &inputs())
            .iter()
            .all(|c| c == "invalid_spec")
    );

    let mut value = spec_value();
    value["generator"] = serde_json::json!({"strategy": "grid", "seed": 1, "max_cases": 10});
    assert_eq!(refused(&value, &inputs()), ["too_many_cases"]);

    let mut value = spec_value();
    value["proposals"][0]["values"]["nothing"] = 1.into();
    assert_eq!(refused(&value, &inputs()), ["invalid_spec"]);

    let mut value = spec_value();
    value["parameters"][0]["id"] = "../escape".into();
    assert!(refused(&value, &inputs()).contains(&"invalid_spec".to_string()));
}

#[test]
fn proposals_outside_the_range_are_kept_but_not_adopted() {
    let mut value = spec_value();
    value["proposals"] = serde_json::json!([
        {"id": "too-wide", "origin": "ai", "values": {"aisle-gap": 60, "speed": 45}},
        {"id": "half-sample", "origin": "person", "values": {"x-dropout": 2.5}}
    ]);
    value["search"]["shrink"] = false.into();
    let dataset = generate(&spec_of(&value), &inputs(), &KinematicAdapter::new()).unwrap();
    let wide = &dataset.cases[19];
    assert_eq!(wide.status, CaseStatus::Invalid);
    assert_eq!(codes(&wide.violations), ["outside_range"]);
    assert_eq!(wide.values[0].proposed, Some(60.0));
    assert_eq!(wide.values[0].adopted, None);
    assert_eq!(wide.values[3].adopted, Some(45.0));
    assert!(wide.contract_sha256.is_none());
    assert!(wide.files.contract.is_none());
    let half = &dataset.cases[20];
    assert_eq!(codes(&half.violations), ["not_integer"]);
    assert_eq!(dataset.manifest.summary.total, 21);
    assert_eq!(dataset.manifest.summary.invalid, 4);
    assert_eq!(dataset.manifest.summary.shrunk, 0);
}

#[test]
fn excluded_scenes_are_counted_apart_from_invalid_ones() {
    let mut value = spec_value();
    value["constraints"][0]["on_violation"] = "exclude".into();
    let dataset = generate(&spec_of(&value), &inputs(), &KinematicAdapter::new()).unwrap();
    assert_eq!(dataset.cases[8].status, CaseStatus::Excluded);
    let summary = &dataset.manifest.summary;
    assert_eq!((summary.invalid, summary.excluded), (1, 1));
    assert_eq!(summary.total, 20);
}

#[test]
fn random_draws_follow_the_seed() {
    let mut value = spec_value();
    value["generator"] = serde_json::json!({"strategy": "random", "seed": 5, "count": 6});
    value["search"]["shrink"] = false.into();
    let first = generate(&spec_of(&value), &inputs(), &KinematicAdapter::new()).unwrap();
    let again = generate(&spec_of(&value), &inputs(), &KinematicAdapter::new()).unwrap();
    assert_eq!(first.files, again.files);
    assert_eq!(first.manifest.summary.generated, 7);
    value["generator"]["seed"] = 6.into();
    let other = generate(&spec_of(&value), &inputs(), &KinematicAdapter::new()).unwrap();
    assert_ne!(first.files["cases.jsonl"], other.files["cases.jsonl"]);
    // Every draw is on its parameter's grid and inside its range.
    for case in &first.cases {
        for (value, info) in case.values.iter().zip(&first.manifest.parameters) {
            let adopted = value.adopted.unwrap();
            assert!(adopted >= info.range[0] && adopted <= info.range[1]);
            let steps = (adopted - info.range[0]) / info.resolution;
            assert!((steps - steps.round()).abs() < 1e-6, "{adopted}");
        }
    }
}

#[test]
fn other_parameter_kinds_change_the_contract_where_they_say() {
    let mut value = spec_value();
    value["parameters"] = serde_json::json!([
        {"id": "start-y", "kind": "initial_offset", "axis": "y", "range": [-4, 4], "levels": [3]},
        {"id": "x-noise", "kind": "sensor_noise", "channel": "x-encoder", "unit": "mm", "range": [0, 2], "levels": [1]},
        {"id": "x-delay", "kind": "sensor_delay", "channel": "x-encoder", "at": 0.5, "unit": "s", "range": [0, 0.3], "levels": [0.2]},
        {"id": "seed", "kind": "run_seed", "range": [0, 100], "levels": [42]},
        {"id": "goal-x", "kind": "translate", "condition": "goal", "axis": "x", "range": [-10, 0], "levels": [-10]}
    ]);
    value["proposals"] = serde_json::json!([]);
    value["constraints"] = serde_json::json!([]);
    let dataset = generate(&spec_of(&value), &inputs(), &KinematicAdapter::new()).unwrap();
    let paths = |index: usize| -> Vec<String> {
        dataset.cases[index]
            .changes
            .iter()
            .map(|c| c.path.clone())
            .collect()
    };
    assert_eq!(
        paths(1),
        ["/scenario/initial/at", "/scenario/initial/position"]
    );
    assert_eq!(
        dataset.cases[1].changes[1].to,
        Some(serde_json::json!([15.0, 53.0]))
    );
    assert_eq!(paths(2), ["/channels/0/noise"]);
    assert_eq!(paths(3), ["/scenario/events/0"]);
    assert_eq!(
        dataset.cases[3].changes[0].to.as_ref().unwrap()["actions"][0]["type"],
        "delay_response"
    );
    assert_eq!(paths(4), ["/run/seed"]);
    assert_eq!(paths(5), ["/conditions/6/geometry/point/0"]);
    assert_eq!(
        dataset.cases[5].provenance[0].element_id.as_deref(),
        Some("goal")
    );
    assert_eq!(dataset.manifest.parameters[1].unit, "mm");
    assert_eq!(dataset.manifest.parameters[1].base, 0.05);
}

#[test]
fn a_start_or_target_inside_a_keep_out_is_an_invalid_scene() {
    let mut value = spec_value();
    value["parameters"] = serde_json::json!([
        {"id": "pallet-x", "kind": "translate", "condition": "pallet", "axis": "x", "range": [-100, 100], "levels": [-85, 85]},
        {"id": "pallet-down", "kind": "translate", "condition": "pallet", "axis": "y", "range": [0, 10], "levels": [8]}
    ]);
    value["proposals"] = serde_json::json!([
        {"id": "on-start", "origin": "person", "values": {"pallet-x": -85, "pallet-down": 8}},
        {"id": "on-goal", "origin": "person", "values": {"pallet-x": 85, "pallet-down": 8}}
    ]);
    value["constraints"] = serde_json::json!([]);
    value["search"]["shrink"] = false.into();
    let dataset = generate(&spec_of(&value), &inputs(), &KinematicAdapter::new()).unwrap();
    // Across the route: the controller fails to keep clear.
    assert_eq!(dataset.cases[3].status, CaseStatus::Fail);
    // On the start (the dock's centre) or on the goal: the task is
    // impossible by construction, so the scene is invalid and nothing runs.
    assert_eq!(codes(&dataset.cases[4].violations), ["start_in_keep_out"]);
    assert_eq!(codes(&dataset.cases[5].violations), ["target_in_keep_out"]);
    for case in &dataset.cases[4..] {
        assert_eq!(case.status, CaseStatus::Invalid);
        assert!(case.run.is_none());
        assert!(case.contract_sha256.is_some());
    }
}

#[test]
fn a_dataset_reads_back_and_replays_without_running() {
    let dataset = generate(&spec_of(&spec_value()), &inputs(), &KinematicAdapter::new()).unwrap();
    let files = dataset.files.clone();
    let read = |path: &str| files.get(path).cloned();
    let drawing = fixture("warehouse.svg");
    let report = replay(&read, Some(&drawing), None).unwrap();
    assert!(report.consistent(), "{report:?}");
    assert_eq!(report.origin, "replay");
    assert_eq!(report.summary.cases, 23);
    assert_eq!(report.summary.judged, 21);
    assert_eq!(report.summary.same, 21);
    assert_eq!(report.summary.not_run, 2);
    assert!(report.cases.iter().all(|c| c.changes_match));
    assert_eq!(report.cases[8].contract, "same");

    // Another drawing revision is refused.
    let other = String::from_utf8(drawing.clone())
        .unwrap()
        .replace("x=\"95\"", "x=\"96\"");
    let report = replay(&read, Some(other.as_bytes()), None).unwrap();
    assert_eq!(codes(&report.refusals), ["stale_document"]);
    assert!(!report.consistent());

    // A changed file is refused.
    let mut tampered = files.clone();
    tampered.insert(
        "cases/case-0001/trace.jsonl".into(),
        files["cases/case-0002/trace.jsonl"].clone(),
    );
    let read_tampered = |path: &str| tampered.get(path).cloned();
    let report = replay(&read_tampered, None, None).unwrap();
    assert_eq!(codes(&report.refusals), ["stale_file"]);

    // Traces from another runner are judged as external output; here the
    // runner's trace for case-0001 is the base scene's, which belongs to
    // another contract and so cannot be judged against case-0001's.
    let external = |case: &str| {
        let source = if case == "case-0001" {
            "case-0000"
        } else {
            case
        };
        files.get(&format!("cases/{source}/trace.jsonl")).cloned()
    };
    let report = replay(&read, None, Some(&external)).unwrap();
    assert_eq!(report.origin, "external");
    let case = report.cases.iter().find(|c| c.id == "case-0001").unwrap();
    assert_eq!(case.result, "compared_verdicts");
    assert!(!case.verdicts_changed.is_empty());
    assert!(!report.consistent());
    let others = report
        .cases
        .iter()
        .filter(|c| c.id != "case-0001" && c.origin == "external");
    assert!(others.clone().count() > 0);
    assert!(others.into_iter().all(|c| c.verdicts_changed.is_empty()));
}
