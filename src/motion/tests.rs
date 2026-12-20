use super::adapter::{FakeAdapter, FixedAdapter, MotionRequest, propose};
use super::*;

const LOGO: &str = include_str!("../../tests/fixtures/motion/logo.svg");
const LOGO_MOTION: &str = include_str!("../../tests/fixtures/motion/logo.motion.json");
const ICON: &str = include_str!("../../tests/fixtures/motion/icon.svg");
const ICON_MOTION: &str = include_str!("../../tests/fixtures/motion/icon.motion.json");
const CAPTION: &str = include_str!("../../tests/fixtures/motion/caption.svg");
const CAPTION_MOTION: &str = include_str!("../../tests/fixtures/motion/caption.motion.json");

fn motion(text: &str) -> Motion {
    Motion::from_json(text).unwrap()
}

fn find<'a>(samples: &'a [Sample], id: &str) -> &'a Sample {
    samples.iter().find(|s| s.target == id).unwrap()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

type Matrix = [f64; 6];

fn multiply(m: Matrix, n: Matrix) -> Matrix {
    [
        m[0] * n[0] + m[2] * n[1],
        m[1] * n[0] + m[3] * n[1],
        m[0] * n[2] + m[2] * n[3],
        m[1] * n[2] + m[3] * n[3],
        m[0] * n[4] + m[2] * n[5] + m[4],
        m[1] * n[4] + m[3] * n[5] + m[5],
    ]
}

fn parse_transform(text: &str) -> Matrix {
    let t: svgtypes::Transform = text.parse().unwrap();
    [t.a, t.b, t.c, t.d, t.e, t.f]
}

/// The matrix a sample gives an element whose own transform is `own` and
/// which turns about `origin`.
fn expected(own: &str, sample: &Sample, origin: [f64; 2]) -> Matrix {
    let own = if own.is_empty() {
        [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
    } else {
        parse_transform(own)
    };
    let (sin, cos) = sample.rotate.to_radians().sin_cos();
    let mut m = multiply(
        own,
        [
            1.0,
            0.0,
            0.0,
            1.0,
            sample.translate[0] + origin[0],
            sample.translate[1] + origin[1],
        ],
    );
    m = multiply(m, [cos, sin, -sin, cos, 0.0, 0.0]);
    m = multiply(m, [sample.scale[0], 0.0, 0.0, sample.scale[1], 0.0, 0.0]);
    multiply(m, [1.0, 0.0, 0.0, 1.0, -origin[0], -origin[1]])
}

/// The `transform` and `style` of element `id` in `svg`.
fn attributes(svg: &str, id: &str) -> (String, String) {
    let mut reader = quick_xml::Reader::from_str(svg);
    loop {
        match reader.read_event().unwrap() {
            quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e) => {
                let get = |name: &[u8]| {
                    e.attributes()
                        .flatten()
                        .find(|a| a.key.as_ref() == name)
                        .map(|a| String::from_utf8_lossy(&a.value).into_owned())
                        .unwrap_or_default()
                };
                if get(b"id") == id {
                    return (get(b"transform"), get(b"style"));
                }
            }
            quick_xml::events::Event::Eof => panic!("no #{id}"),
            _ => {}
        }
    }
}

fn opacity_of(style: &str) -> Option<f64> {
    style.split(';').find_map(|d| {
        let (p, v) = d.split_once(':')?;
        (p.trim() == "opacity").then(|| v.trim().parse().ok())?
    })
}

/// The frame the timeline draws at `seconds` agrees with `sample` for
/// every bound element: the same matrix and opacity.
fn assert_frame_matches(m: &Motion, asset: &str, state: &str, seconds: f64) {
    let export = export_svg(m, asset, Some(state), &Limits::default()).unwrap();
    let scene = crate::timeline::Scene::parse(&export.text).unwrap();
    let frame = scene.frame(seconds).svg;
    let samples = sample(m, Some(state), seconds).unwrap();
    let (_, st) = m.state(Some(state)).unwrap();
    for s in &samples {
        let moved = st.tracks.iter().any(|t| t.target == s.target);
        let (transform, style) = attributes(&frame, &s.target);
        let (own, _) = attributes(asset, &s.target);
        let turns = st.tracks.iter().any(|t| {
            t.target == s.target && matches!(t.property, Property::Rotate | Property::Scale)
        });
        let origin = if turns {
            let mut notes = Vec::new();
            let centers = smil::centers(m, asset, &mut notes);
            smil::origin(m, &centers, &s.target)
        } else {
            [0.0, 0.0]
        };
        let want = expected(&own, s, origin);
        let got = if transform.is_empty() {
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
        } else {
            parse_transform(&transform)
        };
        // Frames write numbers to 4 decimal places.
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            let tolerance = if i < 4 { 1e-3 } else { 1e-2 };
            assert!(
                (g - w).abs() < tolerance,
                "#{} at {seconds} s in {state}: frame {transform:?} = {got:?}, sample {s:?} = {want:?}",
                s.target
            );
        }
        if let Some(o) = s.opacity {
            let shown = opacity_of(&style).unwrap_or(1.0);
            assert!(
                (shown - o).abs() < 1e-3,
                "#{} opacity {shown} vs {o}",
                s.target
            );
        } else if moved {
            assert!(opacity_of(&style).is_none());
        }
    }
}

#[test]
fn fixtures_parse_validate_and_round_trip() {
    for (asset, text) in [
        (LOGO, LOGO_MOTION),
        (ICON, ICON_MOTION),
        (CAPTION, CAPTION_MOTION),
    ] {
        let m = motion(text);
        let report = validate(&m, asset, &Limits::default());
        assert!(report.ok(), "{report:?}");
        assert!(report.unresolved.is_empty());
        assert_eq!(report.resolved.len(), m.bindings.len());
        let again = Motion::from_json(&m.to_json()).unwrap();
        assert_eq!(again, m);
    }
}

#[test]
fn schema_is_json_with_its_id_and_version() {
    let schema: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
    assert_eq!(schema["$id"], SCHEMA_ID);
    assert_eq!(schema["properties"]["motion"]["const"], VERSION);
    let required: Vec<&str> = schema["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    // Every required field is one serde requires too: leaving any out fails.
    let full: serde_json::Value = serde_json::from_str(LOGO_MOTION).unwrap();
    for field in required {
        let mut partial = full.clone();
        partial.as_object_mut().unwrap().remove(field);
        assert!(
            Motion::from_json(&partial.to_string()).is_err(),
            "{field} is required"
        );
    }
    let mut extra = full.clone();
    extra["surprise"] = serde_json::json!(1);
    assert!(Motion::from_json(&extra.to_string()).is_err());
    let mut later = full;
    later["motion"] = serde_json::json!("2.0");
    let error = Motion::from_json(&later.to_string()).unwrap_err();
    assert!(error.to_string().contains("2.0"));
}

#[test]
fn values_at_zero_keyframe_boundaries_and_end() {
    let m = motion(LOGO_MOTION);
    let at = |t: f64| sample(&m, None, t).unwrap();
    // t = 0: first values; the word has not started, so its first key holds.
    let s = at(0.0);
    assert_eq!(find(&s, "mark").scale, [0.0, 0.0]);
    assert!(close(find(&s, "mark").rotate, -90.0));
    assert_eq!(find(&s, "word").translate, [-30.0, 0.0]);
    assert_eq!(find(&s, "word").opacity, Some(0.0));
    // At a keyframe's own time its value shows.
    let s = at(0.5);
    assert_eq!(find(&s, "word").translate, [-30.0, 0.0]);
    let s = at(1.0);
    assert_eq!(find(&s, "mark").scale, [1.0, 1.0]);
    assert!(close(find(&s, "mark").rotate, 0.0));
    assert!(close(find(&s, "word").opacity.unwrap(), 0.5));
    let s = at(1.5);
    assert_eq!(find(&s, "word").translate, [0.0, 0.0]);
    assert_eq!(find(&s, "word").opacity, Some(1.0));
    // The end holds; a state that does not loop stays there.
    for t in [2.0, 7.25] {
        let s = at(t);
        assert_eq!(find(&s, "mark").scale, [1.0, 1.0]);
        assert_eq!(find(&s, "word").opacity, Some(1.0));
    }
    // Easing: ease-out runs ahead of linear halfway.
    assert!(find(&at(0.5), "mark").scale[0] > 0.5);
    assert!(sample(&m, None, -0.1).is_err());
}

#[test]
fn a_loop_starts_over_at_its_duration() {
    let m = motion(LOGO_MOTION);
    let at = |t: f64| find(&sample(&m, Some("idle"), t).unwrap(), "mark").rotate;
    assert!(close(at(0.0), 0.0));
    assert!(close(at(1.0), 10.0));
    assert!(at(1.999) < 0.01);
    assert!(close(at(2.0), 0.0));
    assert!(close(at(3.0), 10.0));
    assert!(close(at(41.0), 10.0));
}

#[test]
fn hold_easing_jumps_at_the_next_keyframe() {
    let m = motion(ICON_MOTION);
    let at = |t: f64| find(&sample(&m, Some("error"), t).unwrap(), "badge").translate;
    assert_eq!(at(0.0), [0.0, 0.0]);
    assert_eq!(at(0.099), [0.0, 0.0]);
    assert_eq!(at(0.1), [-4.0, 0.0]);
    assert_eq!(at(0.15), [-4.0, 0.0]);
    assert_eq!(at(0.2), [4.0, 0.0]);
    assert_eq!(at(0.3), [0.0, 0.0]);
    assert_eq!(at(0.4), [0.0, 0.0]);
}

#[test]
fn drawn_frames_use_the_same_evaluation_as_samples() {
    let logo = motion(LOGO_MOTION);
    for t in [0.0, 0.25, 0.5, 0.75, 1.0, 1.3, 1.5, 2.0, 3.0] {
        assert_frame_matches(&logo, LOGO, "assemble", t);
    }
    for t in [0.0, 0.5, 1.0, 1.999, 2.0, 2.5, 4.0] {
        assert_frame_matches(&logo, LOGO, "idle", t);
    }
    let icon = motion(ICON_MOTION);
    for t in [0.0, 0.05, 0.1, 0.15, 0.2, 0.3, 0.4, 1.0] {
        assert_frame_matches(&icon, ICON, "error", t);
    }
    for t in [0.0, 0.2, 0.4, 0.6] {
        assert_frame_matches(&icon, ICON, "success", t);
    }
    for t in [0.0, 0.5, 1.0, 2.0] {
        assert_frame_matches(&icon, ICON, "idle", t);
    }
    let caption = motion(CAPTION_MOTION);
    for t in [0.0, 0.25, 0.4, 0.5, 0.7, 1.0, 1.2] {
        assert_frame_matches(&caption, CAPTION, "in", t);
    }
}

#[test]
fn the_animated_svg_is_plain_smil_without_scripts() {
    let m = motion(LOGO_MOTION);
    let asset = LOGO.replace(
        r#"<g id="mark">"#,
        r#"<script>alert(1)</script><g id="mark" onclick="alert(2)"><animate attributeName="opacity" values="0;1" dur="1s"/>"#,
    );
    let report = validate(&m, &asset, &Limits::default());
    assert!(report.ok());
    let codes: Vec<&str> = report.issues.iter().map(|i| i.code).collect();
    assert!(codes.contains(&"asset-script"), "{codes:?}");
    assert!(codes.contains(&"asset-animation"));
    let export = export_svg(&m, &asset, None, &Limits::default()).unwrap();
    assert!(!export.text.contains("<script"));
    assert!(!export.text.contains("onclick"));
    assert!(
        !export
            .text
            .contains(r#"<animate attributeName="opacity" values="0;1""#)
    );
    assert!(
        export
            .report
            .dropped
            .iter()
            .any(|d| d.contains("never run"))
    );
    assert!(
        export
            .text
            .contains(r#"type="rotate" additive="sum" calcMode="spline""#)
    );
    assert!(
        export.text.contains(r#"keySplines="0.2 0 0.2 1;0 0 1 1""#),
        "{}",
        export.text
    );
    assert!(export.text.contains(r#"fill="freeze""#));
    assert_eq!(export.report.moved, vec!["mark", "word"]);
    // The checker finds nothing unsafe in it.
    let check = crate::check::check_svg(export.text.as_bytes());
    assert!(
        !check.issues.iter().any(|i| i.kind == "active-content"),
        "{:?}",
        check.issues
    );
    let idle = export_svg(&m, LOGO, Some("idle"), &Limits::default()).unwrap();
    assert!(idle.text.contains(r#"repeatCount="indefinite""#));
}

#[test]
fn speed_and_amplitude_edit_the_motion() {
    let m = motion(LOGO_MOTION);
    let mut fast = m.clone();
    fast.set_speed(2.0).unwrap();
    assert!(close(fast.states["assemble"].duration, 1.0));
    for t in [0.0, 0.3, 0.5, 0.9] {
        assert_eq!(
            sample(&fast, None, t).unwrap(),
            sample(&m, None, t * 2.0).unwrap()
        );
    }
    assert!(fast.set_speed(0.0).is_err());
    let mut big = m.clone();
    big.set_amplitude(2.0, &["word"]).unwrap();
    let s = sample(&big, None, 0.0).unwrap();
    assert_eq!(find(&s, "word").translate, [-60.0, 0.0]);
    assert_eq!(find(&s, "word").opacity, Some(0.0));
    assert!(close(find(&s, "mark").rotate, -90.0));
    let mut calm = m.clone();
    calm.set_amplitude(0.5, &[]).unwrap();
    let s = sample(&calm, None, 0.0).unwrap();
    assert_eq!(find(&s, "mark").scale, [0.5, 0.5]);
    assert!(close(find(&s, "mark").rotate, -45.0));
    assert_frame_matches(&calm, LOGO, "assemble", 0.5);
}

#[test]
fn recolouring_and_new_text_keep_the_bindings() {
    let m = motion(CAPTION_MOTION);
    let (recoloured, count) = recolor(CAPTION, "#14213D", "rgb(200, 30, 60)").unwrap();
    assert_eq!(count, 1);
    assert!(recoloured.contains(r##"fill="#c81e3c""##));
    let renamed = replace_text(&recoloured, "name", "佐藤 太郎 & ゲスト").unwrap();
    assert!(renamed.contains("佐藤 太郎 &amp; ゲスト"));
    assert!(!renamed.contains("山田"));
    let report = validate(&m, &renamed, &Limits::default());
    assert!(report.ok(), "{report:?}");
    assert_eq!(report.resolved, vec!["bar", "label"]);
    for t in [0.0, 0.5, 1.0] {
        assert_frame_matches(&m, &renamed, "in", t);
    }
    let frame = crate::timeline::Scene::parse(
        &export_svg(&m, &renamed, None, &Limits::default())
            .unwrap()
            .text,
    )
    .unwrap()
    .frame(1.0)
    .svg;
    assert!(frame.contains("佐藤 太郎"));
    assert!(frame.contains("#c81e3c"));
    assert!(replace_text(CAPTION, "plate", "x").is_err());
    assert!(replace_text(CAPTION, "missing", "x").is_err());
    assert!(recolor(CAPTION, "not a colour", "#000").is_err());
    // Colours in style attributes and style sheets change too.
    let styled = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>.a{fill:red}</style><rect id="r" style="stroke: #F00;fill:blue"/></svg>"#;
    let (out, n) = recolor(styled, "red", "#00ff00").unwrap();
    assert_eq!(n, 2, "{out}");
    assert!(out.contains(".a{fill:#00ff00}"));
    assert!(out.contains("stroke:#00ff00;fill:blue"), "{out}");
}

#[test]
fn renamed_or_swapped_assets_are_reported() {
    let m = motion(LOGO_MOTION);
    let renamed = LOGO.replace(r#"id="mark""#, r#"id="mark-1""#);
    let report = validate(&m, &renamed, &Limits::default());
    assert!(!report.ok());
    assert_eq!(report.unresolved, vec!["mark"]);
    assert_eq!(report.resolved, vec!["word"]);
    let issue = report
        .issues
        .iter()
        .find(|i| i.code == "unresolved-id")
        .unwrap();
    assert_eq!(issue.path, "/bindings/mark");
    assert!(issue.message.contains("mark-1"), "{}", issue.message);
    assert!(export_svg(&m, &renamed, None, &Limits::default()).is_err());
    assert!(export_lottie(&m, &renamed, None, &Limits::default()).is_err());
    let mut fixed = m.clone();
    fixed.rename_target("mark", "mark-1").unwrap();
    assert!(validate(&fixed, &renamed, &Limits::default()).ok());
    // A different asset altogether, recorded by its digest.
    let mut pinned = m.clone();
    pinned.asset = Some(AssetRef {
        href: Some("logo.svg".into()),
        sha256: Some(sha256_hex(LOGO.as_bytes())),
    });
    assert!(
        validate(&pinned, LOGO, &Limits::default())
            .issues
            .is_empty()
    );
    let swapped = validate(&pinned, ICON, &Limits::default());
    let codes: Vec<&str> = swapped.issues.iter().map(|i| i.code).collect();
    assert!(codes.contains(&"asset-swapped"));
    assert_eq!(swapped.unresolved, vec!["mark", "word"]);
    // Ids that cannot move, and duplicates.
    let mut bad = m.clone();
    bad.bindings
        .insert("label-window".into(), Binding::default());
    let report = validate(&bad, CAPTION, &Limits::default());
    assert!(report.issues.iter().any(|i| i.code == "unmovable"));
    let doubled = LOGO.replace(r#"<g id="word""#, r#"<g id="mark""#);
    let report = validate(&m, &doubled, &Limits::default());
    assert!(report.issues.iter().any(|i| i.code == "duplicate-id"));
}

#[test]
fn bad_documents_are_reported_with_their_place() {
    let mut m = motion(LOGO_MOTION);
    let state = m.states.get_mut("assemble").unwrap();
    state.tracks[0].keyframes[1].time = 0.0;
    state.tracks[1].target = "nowhere".into();
    state.tracks[2].keyframes[0].value = KeyValue::Number(3.0);
    state.tracks[3].keyframes[1].value = KeyValue::Number(1.5);
    state.next = Some("missing".into());
    m.transitions.push(Transition {
        from: "assemble".into(),
        event: "go".into(),
        to: "gone".into(),
    });
    let report = validate(&m, LOGO, &Limits::default());
    let paths: Vec<&str> = report.issues.iter().map(|i| i.path.as_str()).collect();
    for path in [
        "/states/assemble/tracks/0/keyframes/1/time",
        "/states/assemble/tracks/1/target",
        "/states/assemble/tracks/2/keyframes/0/value",
        "/states/assemble/tracks/3/keyframes/1/value",
        "/states/assemble/next",
        "/transitions/0/to",
    ] {
        assert!(paths.contains(&path), "{path} in {paths:?}");
    }
    let mut overshoot = motion(LOGO_MOTION);
    overshoot.states.get_mut("assemble").unwrap().tracks[0].keyframes[0].easing =
        Easing::Curve(CubicBezier {
            cubic_bezier: [0.3, -0.5, 0.7, 1.4],
        });
    assert!(
        validate(&overshoot, LOGO, &Limits::default())
            .issues
            .iter()
            .any(|i| i.code == "easing")
    );
}

#[test]
fn limits_and_cancellation_stop_work() {
    let m = motion(LOGO_MOTION);
    let tight = Limits {
        max_duration: 1.0,
        ..Limits::default()
    };
    let report = validate(&m, LOGO, &tight);
    assert!(report.issues.iter().any(|i| i.code == "limit"));
    assert!(export_svg(&m, LOGO, None, &tight).is_err());
    // Too many frames.
    let few = Limits {
        max_frames: 5,
        ..Limits::default()
    };
    let error = render_frames(
        &m,
        LOGO,
        &FrameOptions::default(),
        &few,
        &Cancel::new(),
        |_| Ok(()),
    )
    .unwrap_err();
    assert!(matches!(error, MotionError::Limit(_)), "{error}");
    // Too large a frame.
    let options = FrameOptions {
        times: vec![0.0],
        width: Some(20_000),
        ..FrameOptions::default()
    };
    let error = render_frames(
        &m,
        LOGO,
        &options,
        &Limits::default(),
        &Cancel::new(),
        |_| Ok(()),
    )
    .unwrap_err();
    assert!(matches!(error, MotionError::Limit(_)));
    let small_memory = Limits {
        max_memory_bytes: 1_000,
        ..Limits::default()
    };
    let options = FrameOptions {
        times: vec![0.0],
        ..FrameOptions::default()
    };
    let error = render_frames(
        &m,
        LOGO,
        &options,
        &small_memory,
        &Cancel::new(),
        |_| Ok(()),
    )
    .unwrap_err();
    assert!(matches!(error, MotionError::Limit(_)));
    // Cancelled before, and part way through.
    let cancel = Cancel::new();
    cancel.cancel();
    assert_eq!(
        render_frames(&m, LOGO, &options, &Limits::default(), &cancel, |_| Ok(())).unwrap_err(),
        MotionError::Cancelled
    );
    let cancel = Cancel::new();
    let mut drawn = 0;
    let options = FrameOptions {
        times: vec![0.0, 0.5, 1.0, 1.5],
        width: Some(48),
        ..FrameOptions::default()
    };
    let error = render_frames(&m, LOGO, &options, &Limits::default(), &cancel, |_| {
        drawn += 1;
        if drawn == 2 {
            cancel.cancel();
        }
        Ok(())
    })
    .unwrap_err();
    assert_eq!(error, MotionError::Cancelled);
    assert_eq!(drawn, 2);
    let mut long = m.clone();
    long.states.get_mut("idle").unwrap().duration = 601.0;
    assert!(!validate(&long, LOGO, &Limits::default()).ok());
    let mut fast = m;
    fast.fps = 500.0;
    assert!(!validate(&fast, LOGO, &Limits::default()).ok());
}

fn decode(png: &[u8]) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::Cursor::new(png));
    let mut reader = decoder.read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    (info.width, info.height, pixels)
}

#[test]
fn frames_are_transparent_where_nothing_is_drawn_and_repeatable() {
    let m = motion(CAPTION_MOTION);
    let mut frames = Vec::new();
    let options = FrameOptions {
        times: vec![0.0, 1.2],
        width: Some(240),
        ..FrameOptions::default()
    };
    let report = render_frames(
        &m,
        CAPTION,
        &options,
        &Limits::default(),
        &Cancel::new(),
        |f| {
            frames.push(f);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!((report.width, report.height, report.frames), (240, 60, 2));
    let (w, h, start) = decode(&frames[0].png);
    assert_eq!((w, h), (240, 60));
    // At 0 s the bar is still off to the left: the plate's place is clear.
    let alpha = |pixels: &[u8], x: u32, y: u32| pixels[((y * w + x) * 4 + 3) as usize];
    assert_eq!(alpha(&start, 120, 30), 0);
    let (_, _, end) = decode(&frames[1].png);
    // At the end the plate is there, see-through at 82%.
    let a = alpha(&end, 120, 12);
    assert!((200..=215).contains(&a), "{a}");
    assert_eq!(alpha(&end, 2, 2), 0);
    // The clip and the Japanese text are in the frame drawn.
    assert!(frames[1].svg.contains(r#"clip-path="url(#label-window)""#));
    assert!(frames[1].svg.contains("山田 花子"));
    // The same frame twice is the same bytes.
    let mut again = Vec::new();
    render_frames(
        &m,
        CAPTION,
        &options,
        &Limits::default(),
        &Cancel::new(),
        |f| {
            again.push(f.png);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(again[1], frames[1].png);
    // Every 1/fps to the end; a loop stops before its end.
    let logo = motion(LOGO_MOTION);
    let times = frame_times(&logo, &FrameOptions::default(), &Limits::default()).unwrap();
    assert_eq!(times.len(), 21);
    let idle = FrameOptions {
        state: Some("idle".into()),
        ..FrameOptions::default()
    };
    let times = frame_times(&logo, &idle, &Limits::default()).unwrap();
    assert_eq!(times.len(), 20);
    assert!(close(*times.last().unwrap(), 1.9));
}

#[test]
fn host_events_move_between_states() {
    let m = motion(ICON_MOTION);
    let mut player = Player::new(&m).unwrap();
    assert_eq!(player.state(), "idle");
    assert!(!player.send("dismiss"));
    player.advance(0.7).unwrap();
    assert!(player.send("succeed"));
    assert_eq!((player.state(), player.elapsed()), ("success", 0.0));
    player.advance(0.4).unwrap();
    let check = find(&player.sample().unwrap(), "check").scale;
    assert!(close(check[0], 1.2));
    // success hands over to idle when it ends, with the time left over.
    player.advance(0.5).unwrap();
    assert_eq!(player.state(), "idle");
    assert!((player.elapsed() - 0.3).abs() < 1e-9);
    assert!(player.send("fail"));
    assert!(player.send("reset"));
    assert_eq!(player.state(), "idle");
    assert!(player.advance(-1.0).is_err());
}

#[test]
fn lottie_carries_the_supported_subset_and_says_what_it_drops() {
    let m = motion(LOGO_MOTION);
    let export = export_lottie(&m, LOGO, None, &Limits::default()).unwrap();
    let lottie: serde_json::Value = serde_json::from_str(&export.text).unwrap();
    assert_eq!(lottie["fr"], 10.0);
    assert_eq!(lottie["op"], 20.0);
    assert_eq!(
        (lottie["w"].as_f64(), lottie["h"].as_f64()),
        (Some(240.0), Some(120.0))
    );
    let layers = lottie["layers"].as_array().unwrap();
    let null = layers
        .iter()
        .find(|l| l["ty"] == 3 && l["nm"] == "mark")
        .unwrap();
    assert_eq!(null["ks"]["a"]["k"], serde_json::json!([60.0, 60.0, 0]));
    let scale = &null["ks"]["s"]["k"];
    assert_eq!(scale[0]["t"], 0.0);
    assert_eq!(scale[0]["s"], serde_json::json!([0.0, 0.0, 100.0]));
    assert_eq!(scale[0]["o"]["x"], serde_json::json!([0.0, 0.0, 0.0]));
    assert_eq!(scale[0]["i"]["x"], serde_json::json!([0.58, 0.58, 0.58]));
    assert_eq!(scale[1]["t"], 10.0);
    let rotation = &null["ks"]["r"]["k"];
    assert_eq!(rotation[0]["s"], serde_json::json!([-90.0]));
    // The word bars: moved by their null in page units (their own transform
    // is part of the shapes), and faded on their shape layer.
    let word = layers
        .iter()
        .find(|l| l["ty"] == 3 && l["nm"] == "word")
        .unwrap();
    assert_eq!(
        word["ks"]["p"]["k"][1]["s"],
        serde_json::json!([90.0, 44.0, 0.0])
    );
    assert_eq!(word["ks"]["p"]["k"][1]["t"], 5.0);
    assert_eq!(
        word["ks"]["p"]["k"][2]["s"],
        serde_json::json!([120.0, 44.0, 0.0])
    );
    assert_eq!(word["ks"]["p"]["k"][2]["t"], 15.0);
    let shape = layers
        .iter()
        .find(|l| l["ty"] == 4 && l["parent"] == word["ind"])
        .unwrap();
    assert_eq!(shape["ks"]["o"]["k"][2]["s"], serde_json::json!([100.0]));
    let first = &shape["shapes"][0]["it"][0]["ks"]["k"];
    assert_eq!(first["c"], true);
    assert!(
        export.report.dropped.is_empty(),
        "{:?}",
        export.report.dropped
    );
    assert!(
        export
            .report
            .notes
            .iter()
            .any(|n| n.contains("not a full copy"))
    );

    let icon = motion(ICON_MOTION);
    let export = export_lottie(&icon, ICON, Some("error"), &Limits::default()).unwrap();
    let lottie: serde_json::Value = serde_json::from_str(&export.text).unwrap();
    let badge = lottie["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["ty"] == 3 && l["nm"] == "badge")
        .unwrap();
    assert_eq!(badge["ks"]["p"]["k"][1]["h"], 1);
    assert!(export.text.contains(r#""n":"d""#), "dashes are kept");

    let caption = motion(CAPTION_MOTION);
    let export = export_lottie(&caption, CAPTION, None, &Limits::default()).unwrap();
    assert!(
        export
            .report
            .dropped
            .iter()
            .any(|d| d.contains("#label moves inside a clip")),
        "{:?}",
        export.report.dropped
    );
    assert!(export.text.contains("masksProperties"));
    assert!(export.report.notes.iter().any(|n| n.contains("outlines")));
}

#[test]
fn adapters_are_checked_not_trusted() {
    let request = MotionRequest {
        prompt: "ロゴを回転させる".into(),
        state: "intro".into(),
        duration: 1.0,
        looping: false,
        ids: Vec::new(),
    };
    let proposal = propose(&FakeAdapter, LOGO, &request, &Limits::default());
    let accepted = proposal.accepted().expect("the fake proposal is valid");
    assert_eq!(accepted.initial, "intro");
    assert_eq!(proposal.metrics.bindings, 2);
    assert!(
        accepted.states["intro"]
            .tracks
            .iter()
            .all(|t| t.property == Property::Rotate)
    );
    // Same request, same answer.
    let again = propose(&FakeAdapter, LOGO, &request, &Limits::default());
    assert_eq!(again.motion, proposal.motion);
    assert!(export_svg(accepted, LOGO, None, &Limits::default()).is_ok());

    let wrong_ids = FixedAdapter {
        name: "fixed".into(),
        answer: Ok(LOGO_MOTION.replace(r#""mark": {"#, r#""logo-mark": {"#)),
    };
    let proposal = propose(&wrong_ids, LOGO, &request, &Limits::default());
    assert!(proposal.accepted().is_none());
    assert!(
        proposal
            .validation
            .unresolved
            .contains(&"logo-mark".to_string())
    );
    let prose = FixedAdapter {
        name: "fixed".into(),
        answer: Ok("Here is your animation!".into()),
    };
    let proposal = propose(&prose, LOGO, &request, &Limits::default());
    assert!(proposal.error.unwrap().contains("not a motion document"));
    let failing = FixedAdapter {
        name: "down".into(),
        answer: Err("model unavailable".into()),
    };
    assert!(
        propose(&failing, LOGO, &request, &Limits::default())
            .error
            .unwrap()
            .contains("model unavailable")
    );
}

#[test]
fn smil_numbers_use_the_shared_svg_spelling() {
    // At most six decimals, no trailing zeroes.
    assert_eq!(smil::num(0.25), "0.25");
    assert_eq!(smil::num(90.0), "90");
    assert_eq!(smil::num(-12.5), "-12.5");
    assert_eq!(smil::num(12345.678), "12345.678");
    // Before: every digit of the shortest spelling
    // (`0.3333333333333333`, `0.30000000000000004`, `1.23456789`).
    assert_eq!(smil::num(1.0 / 3.0), "0.333333");
    assert_eq!(smil::num(0.1 + 0.2), "0.3");
    assert_eq!(smil::num(1.234_567_89), "1.234568");
    // Halves go away from zero.
    assert_eq!(smil::num(0.000_002_5), "0.000003");
    assert_eq!(smil::num(1.000_000_5), "1.000001");
    // Below half a millionth is 0, and never `-0`.
    assert_eq!(smil::num(0.000_000_4), "0");
    assert_eq!(smil::num(-0.000_000_4), "0");
    assert_eq!(smil::num(-0.0), "0");
    // Before: `NaN`, `inf`, `-inf`, which no SVG reader takes as a number.
    assert_eq!(smil::num(f64::NAN), "0");
    assert_eq!(smil::num(f64::INFINITY), "0");
    assert_eq!(smil::num(f64::NEG_INFINITY), "0");
}

#[test]
fn smil_times_keep_every_digit() {
    assert_eq!(smil::time(0.0), "0");
    assert_eq!(smil::time(-0.0), "0");
    assert_eq!(smil::time(1.0), "1");
    assert_eq!(smil::time(0.6), "0.6");
    assert_eq!(smil::time(0.4 / 0.6), "0.6666666666666667");
    assert_eq!(smil::time(0.3 / 0.4), "0.7499999999999999");
    assert_eq!(smil::time(f64::NAN), "0");
    assert_eq!(smil::time(f64::INFINITY), "0");
}

#[test]
fn the_animated_svg_rounds_values_and_keeps_times() {
    let m = motion(&ICON_MOTION.replace(r#""value": 1.2,"#, r#""value": 1.23456789,"#));
    let success = export_svg(&m, ICON, Some("success"), &Limits::default()).unwrap();
    // Values: six decimals (was `0 0;1.23456789 1.23456789;1 1`).
    assert!(
        success
            .text
            .contains(r#"values="0 0;1.234568 1.234568;1 1""#),
        "{}",
        success.text
    );
    // Times: 0.4 s of 0.6 s, every digit, as before.
    assert!(
        success
            .text
            .contains(r#"keyTimes="0;0.6666666666666667;1""#),
        "{}",
        success.text
    );
    assert!(success.text.contains(r#"dur="0.6s""#));
    // A hold that ends at 0.3 s of 0.4 s: the frame at 0.3 s shows the next
    // value only because the key time is not rounded up to 0.75.
    let m = motion(ICON_MOTION);
    let error = export_svg(&m, ICON, Some("error"), &Limits::default()).unwrap();
    assert!(error.text.contains("0.7499999999999999"), "{}", error.text);
    assert_frame_matches(&m, ICON, "error", 0.3);
    // A duration with more than six decimals keeps them too.
    let mut fast = motion(ICON_MOTION);
    fast.set_speed(3.0).unwrap();
    let idle = export_svg(&fast, ICON, Some("idle"), &Limits::default()).unwrap();
    assert!(
        idle.text.contains(r#"dur="0.6666666666666666s""#),
        "{}",
        idle.text
    );
}
