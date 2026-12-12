use std::path::{Path, PathBuf};

use super::*;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/simtest")
}

fn svg() -> Vec<u8> {
    std::fs::read(fixtures().join("cell.svg")).unwrap()
}

fn draft(name: &str) -> Contract {
    parse_contract(&std::fs::read_to_string(fixtures().join(name)).unwrap()).unwrap()
}

fn bound(name: &str) -> Contract {
    bind(
        &draft(name),
        &svg(),
        &BindOptions {
            file_name: Some("cell.svg".into()),
            ..BindOptions::default()
        },
    )
    .unwrap()
}

fn verdicts(result: &TestResult) -> Vec<(String, Verdict)> {
    result
        .assertions
        .iter()
        .map(|a| (a.id.clone(), a.verdict))
        .collect()
}

fn codes(refusals: &[Refusal]) -> Vec<&str> {
    refusals.iter().map(|r| r.code.as_str()).collect()
}

#[test]
fn bind_reads_conditions_from_the_drawing_in_millimetres() {
    let contract = bound("normal.json");
    assert_eq!(contract.frame.scale, Some(1.0));
    assert_eq!(contract.frame.scale_status, Some(ScaleStatus::Declared));
    assert_eq!(contract.source.sha256.as_deref().map(str::len), Some(64));
    assert!(
        contract
            .source
            .rendition
            .as_deref()
            .unwrap()
            .starts_with("rend-")
    );
    let goal = contract.condition("goal").unwrap();
    let Some(Geometry::Point { point }) = &goal.geometry else {
        panic!("{goal:?}");
    };
    assert!((point[0] - 180.0).abs() < 1e-6 && (point[1] - 20.0).abs() < 1e-6);
    let route = contract.condition("route").unwrap();
    assert_eq!(
        route.geometry,
        Some(Geometry::Polyline {
            points: vec![[20.0, 60.0], [100.0, 60.0], [100.0, 20.0], [180.0, 20.0]]
        })
    );
    // The SDK reads the selector back.
    let selector =
        crate::sdk::Selector::from_value(route.source.selector.clone().unwrap()).unwrap();
    assert_eq!(selector.type_name(), "PolylineSelector");
    assert!(validate(&contract).is_empty(), "{:?}", validate(&contract));
    assert!(check_source(&contract, &svg()).is_empty());
}

#[test]
fn bind_refuses_unknown_elements_open_regions_and_an_undeclared_size() {
    let mut contract = draft("normal.json");
    contract.conditions[0].source.element_id = "nowhere".into();
    contract.conditions[1].source.element_id = "route".into();
    let refusals = bind(&contract, &svg(), &BindOptions::default()).unwrap_err();
    assert_eq!(codes(&refusals), ["missing_element", "open_region"]);

    let screen = br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120"><rect id="cell" x="5" y="5" width="10" height="10"/></svg>"#;
    let refusals = bind(&draft("normal.json"), screen, &BindOptions::default()).unwrap_err();
    assert_eq!(codes(&refusals), ["scale_required"]);
}

#[test]
fn a_changed_drawing_is_stale() {
    let contract = bound("normal.json");
    let moved = String::from_utf8(svg())
        .unwrap()
        .replace("cx=\"180\"", "cx=\"170\"");
    let refusals = check_source(&contract, moved.as_bytes());
    assert_eq!(codes(&refusals), ["stale_document"]);
    let mut other_display = contract.clone();
    other_display.source.rendition = Some("rend-0000000000000000".into());
    assert_eq!(
        codes(&check_source(&other_display, &svg())),
        ["stale_display"]
    );
    let mut other_geometry = contract.clone();
    other_geometry.conditions[5].geometry = Some(Geometry::Point { point: [1.0, 1.0] });
    assert_eq!(
        codes(&check_source(&other_geometry, &svg())),
        ["stale_geometry"]
    );
    let (_, result) = simulate(&contract, &KinematicAdapter::new(), Some(moved.as_bytes()));
    assert_eq!(result.run.status, RunStatus::Refused);
    assert_eq!(codes(&result.refusals), ["stale_document"]);
}

#[test]
fn the_three_fixtures_give_their_expected_results() {
    let adapter = KinematicAdapter::new();
    let (trace, normal) = simulate(&bound("normal.json"), &adapter, Some(&svg()));
    assert!(trace.is_some());
    assert_eq!(normal.source_check, "checked");
    assert_eq!(normal.run.status, RunStatus::Complete, "{normal:#?}");
    assert!(normal.passed(), "{:#?}", normal.assertions);
    // The observe event fired when the model entered the sensor gap.
    assert_eq!(normal.events.len(), 1);
    assert!((normal.events[0].position[0] - 88.0).abs() < 1.5);

    let (_, dropout) = simulate(&bound("dropout.json"), &adapter, None);
    assert_eq!(dropout.run.status, RunStatus::Complete);
    assert!(
        dropout
            .assertions
            .iter()
            .all(|a| a.verdict == Verdict::Pass),
        "{:#?}",
        dropout.assertions
    );
    let stop = &dropout.assertions[0];
    assert_eq!(stop.evidence.events, ["drop"]);
    assert_eq!(stop.evidence.measured.as_ref().unwrap().value, 0.0);
    assert_eq!(
        dropout
            .events
            .iter()
            .map(|e| e.event.as_str())
            .collect::<Vec<_>>(),
        ["drop", "after-drop"]
    );
    assert!((dropout.events[1].t - dropout.events[0].t - 0.1).abs() < 1e-9);

    let (_, delayed) = simulate(&bound("delayed.json"), &adapter, None);
    assert_eq!(
        verdicts(&delayed),
        [
            ("reaches-goal".to_string(), Verdict::Pass),
            ("clear-of-keep-out".to_string(), Verdict::Pass),
            ("inside-cell".to_string(), Verdict::Pass),
            ("near-route".to_string(), Verdict::Pass),
            ("on-route-tightly".to_string(), Verdict::Fail),
            ("never-stops".to_string(), Verdict::Pass),
        ]
    );
    let fail = &delayed.assertions[4];
    assert_eq!(fail.evidence.sources[0].element_id, "route");
    assert!(fail.evidence.at.is_some());
}

#[test]
fn the_same_contract_and_seed_give_the_same_bytes() {
    let adapter = KinematicAdapter::new();
    let contract = bound("delayed.json");
    let (first_trace, first) = simulate(&contract, &adapter, None);
    let (second_trace, second) = simulate(&contract, &adapter, None);
    assert_eq!(first_trace, second_trace);
    assert_eq!(first.to_json().unwrap(), second.to_json().unwrap());
    // Judging the written trace again gives the same result.
    let again = evaluate(&contract, first_trace.as_deref().unwrap());
    assert_eq!(again.to_json().unwrap(), first.to_json().unwrap());
    // Another seed draws other noise.
    let mut reseeded = contract.clone();
    reseeded.run.seed = 8;
    let (other_trace, _) = simulate(&reseeded, &adapter, None);
    assert_ne!(other_trace, first_trace);
}

#[test]
fn mismatches_are_refused_before_running() {
    let adapter = KinematicAdapter::new();
    let contract = bound("normal.json");

    let mut inches = contract.clone();
    inches.channels[0].unit = "in".into();
    assert_eq!(
        codes(&run(&inches, &adapter).unwrap_err()),
        ["unit_mismatch"]
    );

    let mut calibrated = contract.clone();
    calibrated.frame.calibration = Some(Calibration {
        id: "cell-a".into(),
        version: "2".into(),
    });
    assert_eq!(
        codes(&run(&calibrated, &adapter).unwrap_err()),
        ["calibration_mismatch"]
    );
    let old = KinematicAdapter::with_calibration(Calibration {
        id: "cell-a".into(),
        version: "1".into(),
    });
    assert_eq!(
        codes(&run(&calibrated, &old).unwrap_err()),
        ["calibration_mismatch"]
    );
    let current = KinematicAdapter::with_calibration(Calibration {
        id: "cell-a".into(),
        version: "2".into(),
    });
    assert!(run(&calibrated, &current).is_ok());

    let mut can = contract.clone();
    can.channels[1].interface = "can0".into();
    assert_eq!(
        codes(&run(&can, &adapter).unwrap_err()),
        ["unsupported_channel"]
    );
    let mut motor = contract.clone();
    motor.channels.push(Channel {
        id: "motor".into(),
        quantity: "torque".into(),
        unit: "N*m".into(),
        range: [-1.0, 1.0],
        interface: "pwm0".into(),
        direction: Direction::Actuator,
        noise: None,
    });
    assert_eq!(
        codes(&run(&motor, &adapter).unwrap_err()),
        ["unsupported_channel"]
    );

    let mut renode = contract.clone();
    renode.simulator.adapter = "renode".into();
    assert_eq!(
        codes(&run(&renode, &adapter).unwrap_err()),
        ["unsupported_adapter"]
    );

    let mut host = contract.clone();
    host.run.clock.kind = "host".into();
    assert_eq!(
        codes(&run(&host, &adapter).unwrap_err()),
        ["unsupported_clock"]
    );

    let mut zero = bound("dropout.json");
    if let Action::SetSensor { reading, .. } = &mut zero.scenario.events[0].actions[0] {
        *reading = Reading::Value {
            value: 500.0,
            unit: "mm".into(),
        };
    }
    assert_eq!(codes(&run(&zero, &adapter).unwrap_err()), ["out_of_range"]);

    let unbound = draft("normal.json");
    assert!(
        codes(&run(&unbound, &adapter).unwrap_err())
            .iter()
            .all(|code| *code == "unbound")
    );
}

#[test]
fn a_trace_from_another_frame_or_contract_revision_is_refused() {
    let adapter = KinematicAdapter::new();
    let contract = bound("normal.json");
    let trace = run(&contract, &adapter).unwrap().trace;
    let mut changed = contract.clone();
    changed.run.tolerance = 0.25;
    assert_eq!(
        codes(&evaluate(&changed, &trace).refusals),
        ["trace_mismatch"]
    );
    let other_unit = trace.replacen("\"unit\":\"mm\"", "\"unit\":\"cm\"", 1);
    let refused = evaluate(&contract, &other_unit);
    assert_eq!(refused.run.status, RunStatus::Refused);
    assert_eq!(codes(&refused.refusals), ["unit_mismatch"]);
    let host = trace.replacen(
        "\"record\":\"sample\",",
        "\"record\":\"sample\",\"host_time\":12.5,",
        1,
    );
    assert_eq!(
        codes(&evaluate(&contract, &host).refusals),
        ["invalid_trace"]
    );
}

#[test]
fn records_are_judged_in_simulation_order_not_arrival_order() {
    let adapter = KinematicAdapter::new();
    let contract = bound("normal.json");
    let trace = run(&contract, &adapter).unwrap().trace;
    let expected = evaluate(&contract, &trace);
    let mut lines: Vec<&str> = trace.lines().collect();
    // Swap two records, repeat one, and add a record of an aborted epoch
    // ... which needs every other record to be in the later epoch.
    lines.swap(5, 9);
    let repeated = lines[20];
    lines.insert(30, repeated);
    let shuffled = lines.join("\n") + "\n";
    let result = evaluate(&contract, &shuffled);
    assert_eq!(result.trace_checks.duplicates, 1);
    assert!(result.trace_checks.reordered >= 1);
    assert_eq!(result.assertions, expected.assertions);

    let restarted: String = trace
        .lines()
        .enumerate()
        .map(|(index, line)| {
            if index == 0 {
                line.to_string()
            } else {
                line.replace("\"epoch\":0", "\"epoch\":1")
            }
        })
        .chain(std::iter::once(trace.lines().nth(3).unwrap().to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    let result = evaluate(&contract, &restarted);
    assert_eq!(result.trace_checks.epoch, 1);
    assert_eq!(result.trace_checks.discarded_epochs, 1);
    assert_eq!(result.assertions, expected.assertions);

    let conflicting = trace.replacen("\"state\":\"running\"", "\"state\":\"stopped\"", 1);
    let doubled = format!(
        "{trace}{}\n",
        trace
            .lines()
            .find(|l| l.contains("\"state\":\"running\""))
            .unwrap()
            .replace("running", "stopped")
    );
    assert_ne!(conflicting, trace);
    assert_eq!(
        codes(&evaluate(&contract, &doubled).refusals),
        ["invalid_trace"]
    );
}

#[test]
fn faults_and_limits_end_a_run_as_partial() {
    let adapter = KinematicAdapter::new();
    let contract = bound("normal.json");
    for (fault, kind) in [
        (
            InjectedFault {
                participant: Role::Plant,
                step: 20,
                kind: FaultKind::Stop,
                by: None,
            },
            "stopped",
        ),
        (
            InjectedFault {
                participant: Role::Controller,
                step: 20,
                kind: FaultKind::Timeout,
                by: None,
            },
            "timeout",
        ),
        (
            InjectedFault {
                participant: Role::Plant,
                step: 20,
                kind: FaultKind::Lag,
                by: Some(0.01),
            },
            "sync_lag",
        ),
    ] {
        let mut faulty = contract.clone();
        faulty.simulator.faults = vec![fault];
        let (trace, result) = simulate(&faulty, &adapter, None);
        assert_eq!(result.run.status, RunStatus::Partial, "{kind}");
        assert_eq!(result.run.steps, 20);
        assert!(result.faults[0].contains(kind), "{:?}", result.faults);
        assert!(trace.unwrap().contains("\"record\":\"fault\""));
        // Nothing that the rest of the run could change is passed.
        for assertion in &result.assertions {
            assert_ne!(assertion.verdict, Verdict::Pass, "{}", assertion.id);
        }
        let reach = &result.assertions[0];
        assert_eq!(reach.verdict, Verdict::Unknown);
    }
    let mut stopped_plant = contract.clone();
    stopped_plant.simulator.faults = vec![InjectedFault {
        participant: Role::Plant,
        step: 3,
        kind: FaultKind::Stop,
        by: None,
    }];
    let (_, result) = simulate(&stopped_plant, &adapter, None);
    assert!(
        result
            .run
            .reason
            .as_deref()
            .unwrap()
            .contains("only one side")
    );

    let mut short = contract.clone();
    short.run.limits.max_steps = 50;
    let (_, result) = simulate(&short, &adapter, None);
    assert_eq!(result.run.status, RunStatus::Partial);
    assert!(result.run.reason.as_deref().unwrap().contains("step limit"));

    // A trace cut short, without an end record.
    let trace = run(&contract, &adapter).unwrap().trace;
    let cut: String = trace.lines().take(40).collect::<Vec<_>>().join("\n");
    let result = evaluate(&contract, &cut);
    assert_eq!(result.run.status, RunStatus::Partial);
    assert_eq!(result.assertions[0].verdict, Verdict::Unknown);
}

#[test]
fn simultaneous_events_apply_by_priority_then_listing() {
    let adapter = KinematicAdapter::new();
    let mut contract = bound("normal.json");
    let observe = |label: &str| Action::Observe {
        label: label.into(),
    };
    contract.scenario.events = vec![
        Event {
            id: "second".into(),
            trigger: Trigger::At { time: 1.0 },
            actions: vec![observe("b")],
            priority: 1,
        },
        Event {
            id: "first".into(),
            trigger: Trigger::At { time: 1.0 },
            actions: vec![observe("a")],
            priority: 0,
        },
        Event {
            id: "third".into(),
            trigger: Trigger::After {
                event: "first".into(),
                delay: 0.0,
            },
            actions: vec![observe("c")],
            priority: -5,
        },
        Event {
            id: "between".into(),
            // Not on a boundary: fires at the next one, 1.02 s.
            trigger: Trigger::At { time: 1.01 },
            actions: vec![observe("d")],
            priority: 0,
        },
    ];
    let (_, result) = simulate(&contract, &adapter, None);
    let order: Vec<(&str, f64)> = result
        .events
        .iter()
        .map(|e| (e.event.as_str(), e.t))
        .collect();
    assert_eq!(order.len(), 4);
    assert_eq!(
        order.iter().map(|(e, _)| *e).collect::<Vec<_>>(),
        ["first", "second", "third", "between"]
    );
    assert!((order[0].1 - 1.0).abs() < 1e-9);
    assert!((order[3].1 - 1.02).abs() < 1e-9);
}

#[test]
fn a_differential_drive_follows_the_route_too() {
    let mut contract = bound("normal.json");
    contract.scenario.model.kind = ModelKind::DifferentialDrive;
    contract.channels.push(Channel {
        id: "imu".into(),
        quantity: "heading".into(),
        unit: "rad".into(),
        range: [-4.0, 4.0],
        interface: "imu0".into(),
        direction: Direction::Sensor,
        noise: None,
    });
    contract.scenario.controller.sensors.push("imu".into());
    contract.expectations = vec![
        Expectation::Reach {
            id: "reaches-goal".into(),
            target: "goal".into(),
            within: Some(6.0),
            tolerance: None,
        },
        Expectation::Avoid {
            id: "clear".into(),
            keep_out: "keep-out".into(),
            clearance: Some(5.0),
        },
    ];
    let (_, result) = simulate(&contract, &KinematicAdapter::new(), None);
    assert!(result.passed(), "{:#?}", result.assertions);
    assert!(!result.reproducibility.limits.is_empty());
}

#[test]
fn the_overlay_draws_the_result_over_the_unchanged_drawing() {
    let contract = bound("delayed.json");
    let (trace, result) = simulate(&contract, &KinematicAdapter::new(), Some(&svg()));
    let trace = read_trace(trace.as_deref().unwrap()).unwrap();
    let drawn = overlay(&contract, &result, Some(&trace), &svg()).unwrap();
    assert!(drawn.contains("viewBox=\"0 0 200 120\""));
    assert!(drawn.contains("width=\"200mm\""));
    assert!(
        drawn.contains("data-condition=\"route\" data-element-id=\"route\" data-verdict=\"fail\"")
    );
    assert!(drawn.contains("data-assertion=\"on-route-tightly\" data-verdict=\"fail\""));
    assert!(drawn.contains("data-event=\"lag\""));
    use base64::Engine;
    let embedded = drawn
        .split("base64,")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(embedded)
            .unwrap(),
        svg()
    );
    crate::reverse::validate_svg_document(drawn.as_bytes(), 0).unwrap();
}

#[test]
fn a_frame_with_y_up_mirrors_the_conditions() {
    let mut draft = draft("normal.json");
    draft.frame.y_axis = YAxis::Up;
    // +y up: the drawing's y values become negative, and so do the
    // readings of the y sensor.
    draft.channels[1].range = [-120.0, 0.0];
    let contract = bind(&draft, &svg(), &BindOptions::default()).unwrap();
    let Some(Geometry::Point { point }) = &contract.condition("goal").unwrap().geometry else {
        panic!();
    };
    assert!((point[1] + 20.0).abs() < 1e-6);
    let (_, result) = simulate(&contract, &KinematicAdapter::new(), Some(&svg()));
    assert!(result.passed(), "{:#?}", result.assertions);
}

#[test]
fn the_schema_is_the_one_in_the_repository() {
    let file = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/simtest-1.0.schema.json"),
    )
    .unwrap();
    assert_eq!(file, SCHEMA);
    let schema: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
    assert_eq!(
        schema["$id"],
        "https://ryusui-hiro.github.io/document-svg/schemas/simtest-1.0.schema.json"
    );
}
