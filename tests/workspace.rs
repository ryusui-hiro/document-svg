//! The visual workspace: typed operations on a revision, exact geometry
//! with honest exactness, snapshots, forks, conflicts, replay, the fake
//! agent under each observation condition, the schema and the command.

use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::visual_spec::Frame;
use document_svg::workspace::{
    AgentTurn, Answer, ApplyError, ApplyRequest, Exactness, FakeAgent, Measurement, Observe, Query,
    Relation, RenderOptions, RunOptions, Task, Workspace, parse_queries, parse_workspace, render,
    replay, run_agent,
};
use serde_json::{Value, json};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workspace")
}

fn read(name: &str) -> String {
    std::fs::read_to_string(fixtures().join(name)).unwrap()
}

fn sheet() -> Workspace {
    let task: Task = serde_json::from_str(&read("sheet.task.json")).unwrap();
    Workspace::from_scene_json(&read("sheet.scene.json"), Some(task)).unwrap()
}

fn geometry() -> Workspace {
    Workspace::from_scene_json(&read("geometry.scene.json"), None).unwrap()
}

fn request(revision: u64, actor: &str, ops: Value) -> ApplyRequest {
    serde_json::from_value(json!({
        "expected_revision": revision,
        "units": "px",
        "actor": actor,
        "ops": ops,
    }))
    .unwrap()
}

fn apply(workspace: &Workspace, actor: &str, ops: Value) -> Workspace {
    workspace
        .apply(&request(workspace.revision, actor, ops))
        .unwrap_or_else(|error| panic!("{error}"))
        .workspace
}

fn ask(workspace: &Workspace, query: Value) -> Measurement {
    let query: Query = serde_json::from_value(query).unwrap();
    workspace.query(&[query]).unwrap().remove(0)
}

fn frame(workspace: &Workspace, id: &str) -> Frame {
    match ask(workspace, json!({"query": "bbox", "id": id})).answer {
        Answer::Box { frame } => frame,
        other => panic!("{other:?}"),
    }
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> Frame {
    Frame {
        x,
        y,
        width,
        height,
    }
}

fn relation(workspace: &Workspace, a: &str, b: &str, tolerance: Option<f64>) -> Relation {
    let mut query = json!({"query": "intersect", "a": a, "b": b});
    if let Some(tolerance) = tolerance {
        query["tolerance"] = json!(tolerance);
    }
    match ask(workspace, query).answer {
        Answer::Relation { relation, .. } => relation,
        other => panic!("{other:?}"),
    }
}

#[test]
fn moves_groups_and_snapshots_keep_ids_and_coordinates() {
    let start = Workspace::blank(300.0, 200.0, document_svg::visual_spec::Units::Px);
    let mut workspace = apply(
        &start,
        "manual",
        json!([
            {"op": "add_rect", "id": "a", "x": 10, "y": 10, "width": 40, "height": 20},
            {"op": "add_rect", "id": "b", "x": 60, "y": 30, "width": 20, "height": 20},
            {"op": "add_text", "id": "t", "x": 10, "y": 120, "text": "label"}
        ]),
    );
    assert_eq!(workspace.revision, 1);
    let applied = workspace
        .apply(&request(
            1,
            "ai",
            json!([
                {"op": "group", "id": "g", "children": ["a", "b"]},
                {"op": "move_by", "id": "g", "dx": 100, "dy": 50}
            ]),
        ))
        .unwrap();
    assert_eq!(applied.diff.added, ["g"]);
    let moved: Vec<_> = applied
        .diff
        .changed
        .iter()
        .map(|change| change.id.as_str())
        .collect();
    assert_eq!(moved, ["a", "b"]);
    assert!(applied.diff.changed[0].fields.contains(&"frame"));
    assert!(applied.diff.changed[0].fields.contains(&"parent"));
    workspace = applied.workspace;
    // A group moves everything in it; ids stay.
    assert_eq!(frame(&workspace, "a"), rect(110.0, 60.0, 40.0, 20.0));
    assert_eq!(frame(&workspace, "b"), rect(160.0, 80.0, 20.0, 20.0));
    assert_eq!(frame(&workspace, "g"), rect(110.0, 60.0, 70.0, 40.0));
    assert_eq!(frame(&workspace, "t").x, 10.0);
    // The group is placed relative to the canvas, its children to it.
    assert_eq!(workspace.scene.placement["a"].x, Some(0.0));
    assert_eq!(workspace.scene.placement["b"].y, Some(20.0));

    workspace = apply(
        &workspace,
        "ai",
        json!([
            {"op": "snapshot", "name": "plan-a"},
            {"op": "move_to", "id": "a", "x": 130, "y": 70},
            {"op": "add_line", "id": "guide", "from": [0, 100], "to": [300, 100]}
        ]),
    );
    assert_eq!(frame(&workspace, "a"), rect(130.0, 70.0, 40.0, 20.0));
    assert_eq!(workspace.snapshots["plan-a"].revision, 3);

    // Saved and read again, nothing moves.
    let reloaded = parse_workspace(&workspace.to_json().unwrap()).unwrap();
    assert_eq!(reloaded, workspace);
    assert_eq!(frame(&reloaded, "a"), rect(130.0, 70.0, 40.0, 20.0));
    assert_eq!(frame(&reloaded, "guide"), rect(0.0, 100.0, 300.0, 0.0));

    // Restoring the snapshot brings the earlier coordinates back.
    let restored = reloaded
        .apply(&request(
            3,
            "manual",
            json!([{"op": "restore", "name": "plan-a"}]),
        ))
        .unwrap();
    assert_eq!(restored.diff.restored.as_deref(), Some("plan-a"));
    assert_eq!(restored.diff.removed, ["guide"]);
    let restored = restored.workspace;
    assert_eq!(frame(&restored, "a"), rect(110.0, 60.0, 40.0, 20.0));

    // Ungrouping keeps every child where it is.
    let flat = apply(&restored, "ai", json!([{"op": "ungroup", "id": "g"}]));
    assert_eq!(frame(&flat, "a"), rect(110.0, 60.0, 40.0, 20.0));
    assert_eq!(frame(&flat, "b"), rect(160.0, 80.0, 20.0, 20.0));
    assert!(flat.scene.find("g").is_none());
    assert_eq!(flat.scene.placement["a"].x, Some(110.0));

    // A fork from the snapshot starts its own log and leaves this one alone.
    let fork = flat.fork(Some("plan-a")).unwrap();
    assert_eq!(fork.revision, flat.revision);
    assert!(fork.log.is_empty());
    assert_eq!(fork.scene, flat.snapshots["plan-a"].scene);
    assert_eq!(
        fork.base.forked_from.as_ref().unwrap().snapshot.as_deref(),
        Some("plan-a")
    );
    let branch = apply(
        &fork,
        "ai",
        json!([{"op": "move_by", "id": "g", "dx": -100, "dy": 0}]),
    );
    assert_eq!(frame(&branch, "a").x, 10.0);
    assert_eq!(frame(&flat, "a").x, 110.0);
    assert!(replay(&branch).matches);
    assert!(replay(&flat).matches);
}

#[test]
fn rectangles_touch_overlap_and_keep_margins_within_tolerance() {
    let workspace = geometry();
    // Edges that meet touch; the default tolerance is 0.001 units.
    assert_eq!(
        relation(&workspace, "inner", "edge", None),
        Relation::Touching
    );
    assert_eq!(
        relation(&workspace, "edge", "near", None),
        Relation::Touching
    );
    assert_eq!(
        relation(&workspace, "edge", "near", Some(0.0005)),
        Relation::Disjoint
    );
    assert_eq!(
        relation(&workspace, "near", "apart", None),
        Relation::Disjoint
    );
    match ask(
        &workspace,
        json!({"query": "intersect", "a": "sheet", "b": "over"}),
    )
    .answer
    {
        Answer::Relation {
            relation,
            overlap,
            overlap_area,
            ..
        } => {
            assert_eq!(relation, Relation::Overlapping);
            assert_eq!(overlap, Some(rect(180.0, 140.0, 30.0, 20.0)));
            assert_eq!(overlap_area, Some(600.0));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        relation(&workspace, "sheet", "inner", None),
        Relation::Contains
    );
    assert_eq!(
        relation(&workspace, "inner", "sheet", None),
        Relation::Within
    );

    // Containment with the room on each side, edges that coincide included.
    let contains = ask(
        &workspace,
        json!({"query": "contains", "outer": "sheet", "inner": "inner"}),
    );
    assert_eq!(contains.exactness, Exactness::Exact);
    match contains.answer {
        Answer::Containment { contains, margins } => {
            assert!(contains);
            assert_eq!(
                (margins.left, margins.top, margins.right, margins.bottom),
                (0.0, 0.0, 150.0, 110.0)
            );
        }
        other => panic!("{other:?}"),
    }
    match ask(
        &workspace,
        json!({"query": "contains", "outer": "sheet", "inner": "over"}),
    )
    .answer
    {
        Answer::Containment { contains, margins } => {
            assert!(!contains);
            assert_eq!((margins.right, margins.bottom), (-30.0, -20.0));
        }
        other => panic!("{other:?}"),
    }

    // Distances between boxes are measured between their nearest points.
    match ask(
        &workspace,
        json!({"query": "distance", "a": "near", "b": "apart"}),
    )
    .answer
    {
        Answer::Distance { distance, nearest } => {
            assert_eq!(distance, 0.01);
            assert_eq!(nearest[0][0], 110.001);
        }
        other => panic!("{other:?}"),
    }
    // Every overlapping pair, and touching ones when asked.
    match ask(&workspace, json!({"query": "overlaps"})).answer {
        Answer::Overlaps { pairs, .. } => {
            let names: Vec<_> = pairs
                .iter()
                .map(|pair| (pair.a.as_str(), pair.b.as_str(), pair.relation))
                .collect();
            assert!(names.contains(&("sheet", "over", Relation::Overlapping)));
            assert!(names.contains(&("sheet", "inner", Relation::Contains)));
            assert!(
                !names
                    .iter()
                    .any(|(_, _, relation)| *relation == Relation::Touching)
            );
        }
        other => panic!("{other:?}"),
    }
    match ask(
        &workspace,
        json!({"query": "overlaps", "ids": ["inner", "edge", "near", "apart"], "include_touching": true}),
    )
    .answer
    {
        Answer::Overlaps { pairs, checked, .. } => {
            assert_eq!(checked, 4);
            assert_eq!(pairs.len(), 2, "{pairs:?}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn lines_cross_at_measured_angles_and_connectors_connect() {
    let workspace = apply(
        &geometry(),
        "ai",
        json!([
            {"op": "add_line", "id": "h", "from": [20, 250], "to": [120, 250]},
            {"op": "add_line", "id": "v", "from": [70, 200], "to": [70, 290]},
            {"op": "add_line", "id": "d", "from": [20, 290], "to": [60, 250]},
            {"op": "connect", "id": "link", "from": "inner", "to": "apart"}
        ]),
    );
    match ask(&workspace, json!({"query": "angle", "a": "h", "b": "v"})).answer {
        Answer::Angle {
            degrees,
            acute_degrees,
            intersection,
        } => {
            assert_eq!((degrees, acute_degrees), (90.0, 90.0));
            assert_eq!(intersection, Some([70.0, 250.0]));
        }
        other => panic!("{other:?}"),
    }
    match ask(&workspace, json!({"query": "angle", "a": "h", "b": "d"})).answer {
        Answer::Angle { degrees, .. } => assert_eq!(degrees, 45.0),
        other => panic!("{other:?}"),
    }
    assert_eq!(relation(&workspace, "h", "v", None), Relation::Crossing);
    // d ends on h: they touch at (60, 250) without crossing.
    match ask(
        &workspace,
        json!({"query": "intersect", "a": "h", "b": "d"}),
    )
    .answer
    {
        Answer::Relation {
            relation, points, ..
        } => {
            assert_eq!(relation, Relation::Touching);
            assert_eq!(points, vec![[60.0, 250.0]]);
        }
        other => panic!("{other:?}"),
    }
    match ask(&workspace, json!({"query": "length", "id": "d"})).answer {
        Answer::Length { length } => assert_eq!(length, 56.569),
        other => panic!("{other:?}"),
    }
    match ask(
        &workspace,
        json!({"query": "connected", "a": "apart", "b": "inner"}),
    )
    .answer
    {
        Answer::Connection { connected, path } => {
            assert!(connected);
            assert_eq!(path, ["apart", "inner"]);
        }
        other => panic!("{other:?}"),
    }
    match ask(
        &workspace,
        json!({"query": "connected", "a": "inner", "b": "ell"}),
    )
    .answer
    {
        Answer::Connection { connected, .. } => assert!(!connected),
        other => panic!("{other:?}"),
    }
    // Removing an element takes the connectors that point at it.
    let applied = workspace
        .apply(&request(
            workspace.revision,
            "manual",
            json!([{"op": "remove", "id": "apart"}]),
        ))
        .unwrap();
    assert_eq!(applied.diff.removed, ["apart", "link"]);
}

#[test]
fn curves_ellipses_rounded_corners_and_text_are_not_reported_as_exact() {
    let workspace = geometry();
    for id in ["ell", "round", "curve", "label"] {
        let answer = ask(&workspace, json!({"query": "bbox", "id": id}));
        assert_eq!(answer.exactness, Exactness::Approximate, "{id}");
        assert!(!answer.reasons.is_empty(), "{id}");
    }
    let mixed = ask(
        &workspace,
        json!({"query": "distance", "a": "ell", "b": "inner"}),
    );
    assert_eq!(mixed.exactness, Exactness::Approximate);
    // The ellipse's area comes from its radii, so it is exact.
    let area = ask(&workspace, json!({"query": "area", "id": "ell"}));
    assert_eq!(area.exactness, Exactness::Exact);
    match area.answer {
        Answer::Area { area } => assert_eq!(area, 4712.389),
        other => panic!("{other:?}"),
    }
    // A diamond is a polygon and is exact.
    let diamond = ask(&workspace, json!({"query": "area", "id": "dia"}));
    assert_eq!(diamond.exactness, Exactness::Exact);
    assert!(matches!(diamond.answer, Answer::Area { area } if area == 800.0));
    // A curve is not a line: no angle is made up for it.
    let angle = ask(
        &workspace,
        json!({"query": "angle", "a": "curve", "b": "curve"}),
    );
    assert_eq!(angle.exactness, Exactness::Unknown);
    assert!(matches!(angle.answer, Answer::Error { .. }));
    // An unknown id is answered with an error, not a guess.
    let missing = ask(&workspace, json!({"query": "bbox", "id": "nope"}));
    assert!(matches!(missing.answer, Answer::Error { .. }));
}

#[test]
fn a_call_on_an_old_revision_does_not_overwrite_a_persons_change() {
    let workspace = sheet();
    // The model reads revision 0; meanwhile a person moves b in the browser.
    let person = workspace
        .apply(&request(
            0,
            "manual",
            json!([{"op": "move_to", "id": "b", "x": 60, "y": 200}]),
        ))
        .unwrap()
        .workspace;
    let stale = person.apply(&request(
        0,
        "ai",
        json!([{"op": "move_to", "id": "b", "x": 300, "y": 50}]),
    ));
    match stale {
        Err(ApplyError::Conflict(conflict)) => {
            assert_eq!((conflict.expected_revision, conflict.revision), (0, 1));
            assert_eq!(conflict.since.len(), 1);
            assert_eq!(conflict.since[0].ops, ["move_to"]);
            assert_eq!(conflict.since[0].ids, ["b"]);
            assert_eq!(
                serde_json::to_value(conflict.since[0].actor).unwrap(),
                "manual"
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(frame(&person, "b"), rect(60.0, 200.0, 120.0, 80.0));
    // A call from the future is a conflict too.
    assert!(matches!(
        person.apply(&request(5, "ai", json!([{"op": "remove", "id": "a"}]))),
        Err(ApplyError::Conflict(_))
    ));
    // Read again, the model goes on from the person's revision.
    let resumed = person
        .apply(&request(
            1,
            "ai",
            json!([{"op": "move_to", "id": "c", "x": 300, "y": 50}]),
        ))
        .unwrap()
        .workspace;
    assert_eq!(resumed.revision, 2);
    assert_eq!(frame(&resumed, "b"), rect(60.0, 200.0, 120.0, 80.0));
    assert_eq!(resumed.log[0].author, None);
}

#[test]
fn the_same_calls_give_the_same_state_and_drawing() {
    let turns: Vec<AgentTurn> = serde_json::from_str(&read("solve.turns.json")).unwrap();
    let run = || {
        let mut agent = FakeAgent::new(turns.clone());
        run_agent(sheet(), &mut agent, &RunOptions::default())
    };
    let (first, report) = run();
    let (second, _) = run();
    assert!(report.solved);
    assert_eq!(first.to_json().unwrap(), second.to_json().unwrap());
    let draw = |workspace: &Workspace| {
        render(workspace, &RenderOptions::default())
            .unwrap()
            .svg
            .unwrap()
    };
    assert_eq!(draw(&first), draw(&second));
    let replayed = replay(&first);
    assert!(replayed.matches, "{replayed:?}");
    assert_eq!(replayed.steps, 2);
    assert_eq!(replayed.svg_sha256, replayed.recorded_svg_sha256);
    assert_eq!(replayed.workspace, first);

    // A log that was edited no longer replays to the recorded scene.
    let mut edited = first.clone();
    let text = serde_json::to_string(&edited.log[0].ops)
        .unwrap()
        .replace("60", "61");
    edited.log[0].ops = serde_json::from_str(&text).unwrap();
    let report = replay(&edited);
    assert!(!report.matches);
    assert_eq!(report.divergence.unwrap().revision, 1);
    // A scene edited outside the workspace is refused when read.
    let mut outside = first.clone();
    outside.scene.placement.get_mut("a").unwrap().x = Some(0.0);
    let problems = parse_workspace(&outside.to_json().unwrap()).unwrap_err();
    assert_eq!(problems[0].code, "inconsistent-log");
}

#[test]
fn the_fake_agent_runs_under_each_observation_condition() {
    let turns: Vec<AgentTurn> = serde_json::from_str(&read("solve.turns.json")).unwrap();
    for observe in [
        Observe::Structure,
        Observe::Image,
        Observe::ImageAndStructure,
    ] {
        let mut agent = FakeAgent::new(turns.clone());
        let (workspace, report) = run_agent(
            sheet(),
            &mut agent,
            &RunOptions {
                observe,
                ..RunOptions::default()
            },
        );
        assert!(report.solved, "{observe:?}");
        assert_eq!(report.stopped, "solved");
        assert_eq!((report.turns, report.calls, report.applied), (2, 3, 2));
        assert_eq!(report.final_revision, 2);
        assert_eq!(report.usage.input_tokens, 2700);
        assert_eq!(report.usage.output_tokens, 170);
        assert!((report.usage.cost_usd - 0.0045).abs() < 1e-12);
        assert_eq!(workspace.log[0].author.as_deref(), Some("fake-agent"));
        let first = &agent.observations[0];
        assert_eq!(first.revision, 0);
        let view = &first.view;
        match observe {
            Observe::Structure => {
                assert!(view.svg.is_none());
                assert!(view.task.as_ref().is_some_and(|task| !task.solved));
                assert_eq!(report.queries, 1);
            }
            Observe::Image => {
                assert!(view.svg.is_some());
                assert!(view.elements.is_none() && view.task.is_none());
                assert_eq!((report.queries, report.not_allowed), (0, 1));
            }
            Observe::ImageAndStructure => {
                assert!(view.svg.is_some() && view.elements.is_some());
            }
        }
        // The second turn sees how the first turn's calls went.
        assert_eq!(agent.observations[1].results.len(), 2);
    }
    // An agent that stops early leaves the task unsolved, and the core says so.
    let mut quitter = FakeAgent::new([AgentTurn {
        calls: Vec::new(),
        done: true,
        usage: None,
    }]);
    let (_, report) = run_agent(sheet(), &mut quitter, &RunOptions::default());
    assert!(!report.solved);
    assert_eq!(report.stopped, "agent_done");
    let task = report.task.unwrap();
    assert_eq!(task.outside, 1);
    assert_eq!(task.overlaps.len(), 1);
    assert_eq!(task.overlaps[0].overlap_area, Some(3500.0));
}

#[test]
fn the_sheet_task_reports_overlap_overflow_margin_and_gap() {
    let workspace = sheet();
    let close = apply(
        &workspace,
        "ai",
        json!([
            {"op": "move_to", "id": "a", "x": 45, "y": 35},
            {"op": "move_to", "id": "b", "x": 60, "y": 120},
            {"op": "move_to", "id": "c", "x": 182, "y": 120}
        ]),
    );
    let report =
        document_svg::workspace::evaluate(&close.scene, close.task.as_ref().unwrap()).unwrap();
    assert!(!report.solved);
    assert_eq!(report.outside, 0);
    assert_eq!(report.margin_violations, 1);
    assert_eq!(report.items[0].problems, ["margin"]);
    assert!(report.overlaps.is_empty());
    assert_eq!(report.too_close.len(), 1);
    assert_eq!(
        (report.too_close[0].a.as_str(), report.too_close[0].distance),
        ("b", 2.0)
    );
    // Touching edges are not an overlap, but closer than the gap.
    let touching = apply(
        &close,
        "ai",
        json!([{"op": "move_to", "id": "c", "x": 180, "y": 120}]),
    );
    let report =
        document_svg::workspace::evaluate(&touching.scene, touching.task.as_ref().unwrap())
            .unwrap();
    assert!(report.overlaps.is_empty());
    assert_eq!(report.too_close[0].relation, Relation::Touching);
}

#[test]
fn limits_units_and_unknown_operations_are_refused() {
    let workspace = sheet();
    let many: Vec<Value> = (0..201)
        .map(|index| json!({"op": "move_by", "id": "a", "dx": index, "dy": 0}))
        .collect();
    let refused = |result: Result<_, ApplyError>, code: &str| match result {
        Err(ApplyError::Rejected { diagnostics }) => {
            assert_eq!(diagnostics[0].code, code, "{diagnostics:?}");
        }
        Ok(_) => panic!("{code} was accepted"),
        Err(other) => panic!("{other:?}"),
    };
    refused(
        workspace.apply(&request(0, "ai", Value::Array(many))),
        "limit-exceeded",
    );
    let mut millimetres = request(0, "ai", json!([{"op": "remove", "id": "a"}]));
    millimetres.units = document_svg::visual_spec::Units::Mm;
    refused(workspace.apply(&millimetres), "units-mismatch");
    refused(
        workspace.apply(&request(
            0,
            "ai",
            json!([{"op": "move_to", "id": "a", "x": 1e12, "y": 0}]),
        )),
        "invalid-coordinate",
    );
    refused(
        workspace.apply(&request(
            0,
            "ai",
            json!([{"op": "add_rect", "id": "b", "x": 0, "y": 0, "width": 1, "height": 1}]),
        )),
        "duplicate-id",
    );
    refused(
        workspace.apply(&request(
            0,
            "ai",
            json!([{"op": "move_by", "id": "a", "dx": 1, "dy": 1}, {"op": "remove", "id": "ghost"}]),
        )),
        "unknown-id",
    );
    let lined = apply(
        &workspace,
        "ai",
        json!([{"op": "add_line", "id": "l", "from": [0, 0], "to": [10, 10]},
               {"op": "connect", "id": "k", "from": "a", "to": "b"}]),
    );
    refused(
        lined.apply(&request(
            1,
            "ai",
            json!([{"op": "resize", "id": "l", "width": 5, "height": 5}]),
        )),
        "invalid-op",
    );
    refused(
        lined.apply(&request(
            1,
            "ai",
            json!([{"op": "move_by", "id": "k", "dx": 1, "dy": 1}]),
        )),
        "invalid-op",
    );
    // Nothing but the listed operations exists: no scripts, no free-form code.
    assert!(
        serde_json::from_value::<ApplyRequest>(json!({
            "expected_revision": 0, "units": "px", "actor": "ai",
            "ops": [{"op": "eval", "code": "alert(1)"}]
        }))
        .is_err()
    );
    assert!(parse_queries(r#"[{"query": "eval", "code": "1"}]"#).is_err());
    // Large answers are bounded.
    match ask(&workspace, json!({"query": "elements", "limit": 2})).answer {
        Answer::Elements {
            elements,
            total,
            truncated,
        } => {
            assert_eq!((elements.len(), total, truncated), (2, 4, true));
        }
        other => panic!("{other:?}"),
    }
    let view = render(
        &workspace,
        &RenderOptions {
            region: Some(rect(0.0, 0.0, 100.0, 60.0)),
            max_svg_bytes: 10,
            ..RenderOptions::default()
        },
    )
    .unwrap();
    assert!(view.svg.is_none() && view.svg_omitted.is_some());
    assert_eq!(
        view.elements
            .unwrap()
            .iter()
            .map(|element| element.id.as_str())
            .collect::<Vec<_>>(),
        ["sheet", "a"]
    );
    let cropped = render(
        &workspace,
        &RenderOptions {
            region: Some(rect(0.0, 0.0, 100.0, 60.0)),
            ..RenderOptions::default()
        },
    )
    .unwrap();
    assert!(
        cropped
            .svg
            .unwrap()
            .contains(r#"width="75pt" height="45pt" viewBox="0 0 75 45""#)
    );
}

// --- the schema ---------------------------------------------------------------

struct Roots {
    workspace: Value,
    visual: Value,
}

const VISUAL_ID: &str =
    "https://ryusui-hiro.github.io/document-svg/schemas/visual-spec-1.0.schema.json";

fn resolve<'a>(roots: &'a Roots, root: &'a Value, schema: &'a Value) -> (&'a Value, &'a Value) {
    match schema.get("$ref").and_then(Value::as_str) {
        Some(reference) => {
            let (root, pointer) = match reference.strip_prefix(VISUAL_ID) {
                Some(rest) => (&roots.visual, rest),
                None => (root, reference),
            };
            let target = match pointer.strip_prefix("#/$defs/") {
                Some(name) => &root["$defs"][name],
                None => {
                    assert!(pointer.is_empty(), "{reference}");
                    root
                }
            };
            resolve(roots, root, target)
        }
        None => (root, schema),
    }
}

fn conforms(
    roots: &Roots,
    root: &Value,
    schema: &Value,
    value: &Value,
    path: &str,
    errors: &mut Vec<String>,
) {
    let (root, schema) = resolve(roots, root, schema);
    if let Some(expected) = schema.get("type").and_then(Value::as_str) {
        let ok = match expected {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "number" => value.is_number(),
            "integer" => value.is_i64() || value.is_u64(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            other => panic!("type {other} is not used by the schema"),
        };
        if !ok {
            errors.push(format!("{path}: not {expected}"));
            return;
        }
    }
    if let Some(constant) = schema.get("const")
        && constant != value
    {
        errors.push(format!("{path}: not {constant}"));
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array)
        && !options.contains(value)
    {
        errors.push(format!("{path}: {value} is not one of {options:?}"));
    }
    if let Some(number) = value.as_f64() {
        for (keyword, fails) in [
            ("minimum", (|n: f64, m: f64| n < m) as fn(f64, f64) -> bool),
            ("maximum", |n, m| n > m),
            ("exclusiveMinimum", |n, m| n <= m),
        ] {
            if let Some(limit) = schema.get(keyword).and_then(Value::as_f64)
                && fails(number, limit)
            {
                errors.push(format!("{path}: {number} fails {keyword} {limit}"));
            }
        }
    }
    if let Some(array) = value.as_array() {
        if schema
            .get("minItems")
            .and_then(Value::as_u64)
            .is_some_and(|minimum| (array.len() as u64) < minimum)
            || schema
                .get("maxItems")
                .and_then(Value::as_u64)
                .is_some_and(|maximum| array.len() as u64 > maximum)
        {
            errors.push(format!("{path}: {} items", array.len()));
        }
        if let Some(items) = schema.get("items") {
            for (index, item) in array.iter().enumerate() {
                conforms(roots, root, items, item, &format!("{path}/{index}"), errors);
            }
        }
    }
    if let Some(object) = value.as_object() {
        for name in schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if !object.contains_key(name.as_str().unwrap()) {
                errors.push(format!("{path}: missing {name}"));
            }
        }
        let properties = schema.get("properties").and_then(Value::as_object);
        for (key, item) in object {
            let here = format!("{path}/{key}");
            if let Some(names) = schema.get("propertyNames") {
                conforms(
                    roots,
                    root,
                    names,
                    &Value::String(key.clone()),
                    &here,
                    errors,
                );
            }
            match properties.and_then(|properties| properties.get(key)) {
                Some(property) => conforms(roots, root, property, item, &here, errors),
                None => match schema.get("additionalProperties") {
                    Some(Value::Bool(false)) => errors.push(format!("{here}: not allowed")),
                    Some(Value::Bool(true)) | None => {}
                    Some(additional) => conforms(roots, root, additional, item, &here, errors),
                },
            }
        }
    }
    let passes = |branch: &Value| {
        let mut inner = Vec::new();
        conforms(roots, root, branch, value, path, &mut inner);
        inner.is_empty()
    };
    if let Some(branches) = schema.get("oneOf").and_then(Value::as_array)
        && branches.iter().filter(|branch| passes(branch)).count() != 1
    {
        errors.push(format!("{path}: not exactly one of oneOf"));
    }
    if let Some(branches) = schema.get("anyOf").and_then(Value::as_array)
        && !branches.iter().any(passes)
    {
        errors.push(format!("{path}: none of anyOf"));
    }
    if let (Some(condition), Some(then)) = (schema.get("if"), schema.get("then"))
        && passes(condition)
    {
        conforms(roots, root, then, value, path, errors);
    }
}

fn roots() -> Roots {
    Roots {
        workspace: serde_json::from_str(document_svg::workspace::SCHEMA).unwrap(),
        visual: serde_json::from_str(document_svg::visual_spec::SCHEMA).unwrap(),
    }
}

fn errors_against(roots: &Roots, definition: Option<&str>, value: &Value) -> Vec<String> {
    let root = &roots.workspace;
    let schema = match definition {
        Some(name) => &root["$defs"][name],
        None => root,
    };
    let mut errors = Vec::new();
    conforms(roots, root, schema, value, "", &mut errors);
    errors
}

#[test]
fn the_schema_describes_workspaces_calls_queries_and_turns() {
    let file = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/workspace-1.0.schema.json"),
    )
    .unwrap();
    assert_eq!(file, document_svg::workspace::SCHEMA);
    let roots = roots();
    assert_eq!(roots.visual["$id"], VISUAL_ID);
    let turns: Value = serde_json::from_str(&read("solve.turns.json")).unwrap();
    for turn in turns.as_array().unwrap() {
        assert_eq!(
            errors_against(&roots, Some("turn"), turn),
            Vec::<String>::new()
        );
    }
    let mut agent = FakeAgent::new(serde_json::from_value::<Vec<AgentTurn>>(turns).unwrap());
    let (solved, _) = run_agent(sheet(), &mut agent, &RunOptions::default());
    // A workspace with a log, snapshots, notes, groups, lines and a fork.
    let busy = apply(
        &solved,
        "manual",
        json!([
            {"op": "snapshot", "name": "first"},
            {"op": "group", "id": "pair", "children": ["a", "b"]},
            {"op": "add_line", "id": "aux", "from": [0, 0], "to": [40, 30], "style": {"stroke_dash": [4, 2]}},
            {"op": "add_text", "id": "hint", "x": 300, "y": 300, "text": "余白 10"},
            {"op": "note", "text": "a and b look aligned", "about": ["a", "b"]},
            {"op": "set_task", "task": null}
        ]),
    );
    for workspace in [&solved, &busy, &busy.fork(Some("first")).unwrap()] {
        let value: Value = serde_json::from_str(&workspace.to_json().unwrap()).unwrap();
        assert_eq!(errors_against(&roots, None, &value), Vec::<String>::new());
    }
    for query in [
        json!({"query": "bbox", "id": "a"}),
        json!({"query": "intersect", "a": "a", "b": "b", "tolerance": 0.5}),
        json!({"query": "contains", "outer": "sheet", "inner": "a"}),
        json!({"query": "overlaps", "include_touching": true}),
        json!({"query": "elements", "region": {"x": 0, "y": 0, "width": 10, "height": 10}, "limit": 5}),
        json!({"query": "task"}),
    ] {
        assert_eq!(
            errors_against(&roots, Some("query"), &query),
            Vec::<String>::new()
        );
        serde_json::from_value::<Query>(query).unwrap();
    }
    // What the schema refuses, the reader refuses too.
    for bad in [
        json!({"expected_revision": 0, "units": "px", "actor": "ai", "ops": [{"op": "move_to", "id": "a", "x": 1}]}),
        json!({"expected_revision": 0, "units": "px", "actor": "robot", "ops": []}),
        json!({"expected_revision": -1, "units": "px", "actor": "ai", "ops": []}),
    ] {
        assert!(
            !errors_against(&roots, Some("request"), &bad).is_empty(),
            "{bad}"
        );
        assert!(serde_json::from_value::<ApplyRequest>(bad).is_err());
    }
}

// --- the command --------------------------------------------------------------

fn docsvg(arguments: &[&str], stdin: Option<&str>) -> (i32, String, String) {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(text) = stdin {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

#[test]
fn the_command_applies_queries_renders_replays_forks_and_runs() {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name).to_str().unwrap().to_owned();
    let workspace = path("plan.json");
    let scene = fixtures().join("sheet.scene.json");
    let task = fixtures().join("sheet.task.json");
    let (code, _, stderr) = docsvg(
        &[
            "workspace",
            "init",
            scene.to_str().unwrap(),
            "--task",
            task.to_str().unwrap(),
            "--output",
            &workspace,
        ],
        None,
    );
    assert_eq!(code, 0, "{stderr}");
    let call = |revision: u64, x: u32| {
        format!(
            r#"{{"expected_revision": {revision}, "units": "px", "actor": "ai", "ops": [{{"op": "move_to", "id": "a", "x": {x}, "y": 50}}]}}"#
        )
    };
    let (code, stdout, stderr) =
        docsvg(&["workspace", "apply", &workspace, "-"], Some(&call(0, 60)));
    assert_eq!(code, 0, "{stderr}");
    let applied: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(applied["revision"], 1);
    assert_eq!(applied["diff"]["changed"][0]["id"], "a");
    assert_eq!(applied["task"]["solved"], false);
    // The same call again was made on revision 0: a conflict, exit status 3.
    let (code, stdout, stderr) =
        docsvg(&["workspace", "apply", &workspace, "-"], Some(&call(0, 90)));
    assert_eq!(code, 3, "{stderr}");
    assert!(stderr.contains("revision 1"), "{stderr}");
    assert_eq!(
        serde_json::from_str::<Value>(&stdout).unwrap()["error"],
        "conflict"
    );
    let (code, stdout, _) = docsvg(
        &["workspace", "query", &workspace, "-"],
        Some(r#"[{"query": "contains", "outer": "sheet", "inner": "a"}]"#),
    );
    assert_eq!(code, 0);
    let answers: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(answers[0]["contains"], true);
    assert_eq!(answers[0]["margins"]["left"], 20.0);
    let svg = path("plan.svg");
    let png = path("plan.png");
    let (code, stdout, stderr) = docsvg(
        &[
            "workspace",
            "render",
            &workspace,
            "--output",
            &svg,
            "--png",
            &png,
            "--region",
            "0,0,240,180",
        ],
        None,
    );
    assert_eq!(code, 0, "{stderr}");
    let view: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(view["revision"], 1);
    assert!(
        std::fs::read_to_string(&svg)
            .unwrap()
            .contains(r#"viewBox="0 0 180 135""#)
    );
    assert!(std::fs::read(&png).unwrap().starts_with(b"\x89PNG"));
    let (code, stdout, _) = docsvg(&["workspace", "replay", &workspace], None);
    assert_eq!(code, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&stdout).unwrap()["matches"],
        true
    );
    let fork = path("fork.json");
    let (code, _, stderr) = docsvg(&["workspace", "fork", &workspace, "--output", &fork], None);
    assert_eq!(code, 0, "{stderr}");
    let forked = parse_workspace(&std::fs::read_to_string(&fork).unwrap()).unwrap();
    assert_eq!(forked.revision, 1);
    assert_eq!(forked.base.forked_from.unwrap().revision, 1);
    let turns = path("turns.json");
    std::fs::write(
        &turns,
        r#"[{"calls": [{"tool": "apply", "request": {"expected_revision": 1, "units": "px", "actor": "ai",
            "ops": [{"op": "move_to", "id": "b", "x": 60, "y": 120}, {"op": "move_to", "id": "c", "x": 200, "y": 50}]}}], "done": true}]"#,
    )
    .unwrap();
    let solved = path("solved.json");
    let (code, stdout, stderr) = docsvg(
        &[
            "workspace",
            "run",
            &workspace,
            "--turns",
            &turns,
            "--observe",
            "structure",
            "--output",
            &solved,
        ],
        None,
    );
    assert_eq!(code, 0, "{stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["solved"], true);
    assert_eq!(report["observe"], "structure");
    let (code, stdout, _) = docsvg(&["workspace", "schema"], None);
    assert_eq!(code, 0);
    assert_eq!(stdout, document_svg::workspace::SCHEMA);
}
