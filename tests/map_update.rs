//! From a robot's round to a map proposal (issue #510), without ROS.
//!
//! The synthetic robot stands in three places on the floor of
//! `tests/spatial.rs`. A ray caster that knows nothing of the crate makes
//! its laser scans in a world that differs from the drawing: a pallet
//! stands at (3.0..3.8, 1.6..2.4), the door in the inner wall is shut and
//! the column is gone. The model's answers are made up.

#[path = "support/json_schema.rs"]
mod json_schema;
#[path = "support/robotlog.rs"]
mod robotlog_support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::motion::video::{FrameRequest, ReadRequest, VideoLimits};
use document_svg::robotlog::{
    Deviations, DeviationsReport, Options, ReadRecord, RobotLog, SeenDeviation, locate_deviations,
};
use document_svg::sdk::annotation::{AnnotationSet, ReviewStatus};
use document_svg::sdk::selector::Selector;
use document_svg::sdk::{DocumentManifest, IndexOptions, index_path};
use document_svg::spatial::update::{
    Action, DeviationKind, Persistence, Update, UpdateOptions, propose,
};
use document_svg::spatial::{self, Spec};
use robotlog_support::*;
use serde_json::{Value, json};

const EXPIRES: &str = "2099-12-24T18:00:00+09:00";

/// Where the robot stands on the floor, and its direction, by 2 seconds.
const STANDS: [[f64; 3]; 3] = [
    [1.0, 2.0, 0.0],
    [4.0, 4.0, 0.0],
    [2.7, 3.0, std::f64::consts::FRAC_PI_2],
];

type Segment = [[f64; 2]; 2];

fn walls_of([x0, y0, x1, y1]: [f64; 4]) -> [Segment; 4] {
    [
        [[x0, y0], [x1, y0]],
        [[x1, y0], [x1, y1]],
        [[x1, y1], [x0, y1]],
        [[x0, y1], [x0, y0]],
    ]
}

/// The floor as it is drawn, or as the robot finds it.
fn world(as_drawn: bool) -> Vec<Segment> {
    let mut boxes = vec![
        [0.2, 0.2, 11.8, 7.8],
        [5.95, 0.2, 6.05, 3.5],
        [5.95, 4.5, 6.05, 7.8],
    ];
    if as_drawn {
        boxes.push([2.5, 5.5, 2.9, 5.9]);
    } else {
        boxes.push([3.0, 1.6, 3.8, 2.4]);
        boxes.push([5.98, 3.5, 6.02, 4.5]);
    }
    boxes.into_iter().flat_map(walls_of).collect()
}

/// How far a ray from `p` goes before it meets a segment.
fn cast(world: &[Segment], p: [f64; 2], angle: f64) -> f64 {
    let (s, c) = angle.sin_cos();
    world
        .iter()
        .filter_map(|[a, b]| {
            let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
            let det = c * ey - s * ex;
            if det.abs() < 1e-12 {
                return None;
            }
            let (dx, dy) = (a[0] - p[0], a[1] - p[1]);
            let along = (dx * ey - dy * ex) / det;
            let part = (dx * s - dy * c) / det;
            (along > 1e-6 && (0.0..=1.0).contains(&part)).then_some(along)
        })
        .fold(f64::INFINITY, f64::min)
}

fn round_of(world: &[Segment]) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for index in 0..30u32 {
        let second = f64::from(index) * 0.2;
        let stamp = at(second);
        let [x, y, yaw] = STANDS[(second / 2.0) as usize];
        let picture = compressed(stamp, "camera_link", "jpeg", &jpeg(0));
        rows.push((CAMERA, COMPRESSED, stamp, picture));
        let pose = to_map([x, y], yaw);
        rows.push(("/amcl_pose", POSE, stamp, amcl(stamp, "map", pose, 0.0)));
        let mut scan = Cdr::default();
        scan.header(stamp, "laser");
        let step = 0.5f64.to_radians();
        let first = -std::f64::consts::PI;
        for value in [first, -first, step, 0.0, 0.1, 0.05, 12.0] {
            scan.f32(value);
        }
        scan.u32(720);
        for ray in 0..720 {
            scan.f32(cast(world, [x, y], yaw + first + f64::from(ray) * step));
        }
        rows.push(("/scan", LASER, stamp, scan.done()));
    }
    let fixed = tf(&[
        (T0, "base_link", "laser", [0.0; 3]),
        (T0, "base_link", "camera_link", [0.0; 3]),
    ]);
    rows.push(("/tf_static", TF, T0, fixed));
    rows
}

fn seen(id: &str, kind: DeviationKind, at: f64, sides: [f64; 2]) -> SeenDeviation {
    SeenDeviation {
        id: id.into(),
        kind,
        persistence: Persistence::Temporary,
        start_seconds: at - 0.2,
        end_seconds: at + 0.2,
        frame_seconds: at,
        text: format!("{id} is not as drawn"),
        image_left: Some(sides[0]),
        image_right: Some(sides[1]),
        confidence: None,
    }
}

/// What a model would say of the round. The field of view is 60 degrees.
fn answers() -> Vec<SeenDeviation> {
    let mut column = seen("column", DeviationKind::Missing, 5.0, [0.42, 0.58]);
    column.persistence = Persistence::Permanent;
    vec![
        seen("pallet", DeviationKind::Obstacle, 1.0, [0.32, 0.68]),
        seen("door", DeviationKind::ClosedDoor, 3.0, [0.25, 0.75]),
        column,
    ]
}

struct Round {
    files: Files,
    map: PathBuf,
    drawing: PathBuf,
    spec: Spec,
    document: DocumentManifest,
}

impl Round {
    fn on(drawing: &Path, spec: Spec) -> Self {
        let files = Files::new();
        let map = files.path("map");
        spatial::build(drawing, &spec, &map).unwrap();
        let document = index_path(drawing, &Default::default(), IndexOptions::default())
            .unwrap()
            .manifest;
        Self {
            files,
            map,
            drawing: drawing.to_path_buf(),
            spec,
            document,
        }
    }

    fn new() -> Self {
        let spec = spatial::load_spec(&fixture("floor-mm.spec.json")).unwrap();
        Self::on(&fixture("floor-mm.svg"), spec)
    }

    fn locate(&self, as_drawn: bool, answers: Vec<SeenDeviation>) -> DeviationsReport {
        let options = Options {
            pose: Some("/amcl_pose".into()),
            laser: Some("/scan".into()),
            camera_fov: Some(60.0),
            ..Options::new(CAMERA)
        };
        let path = self.files.log(round_of(&world(as_drawn)));
        let mut log = RobotLog::open(&path, &options).unwrap();
        let request = ReadRequest {
            video_id: None,
            start_seconds: 0.0,
            end_seconds: 6.0,
            frames: Some(FrameRequest {
                fps: 1.0,
                size: None,
                crop: None,
            }),
            audio: false,
        };
        let reads: [ReadRecord; 1] = [log.read(&request, &VideoLimits::default()).unwrap().record];
        let given = Deviations {
            schema: "document-svg/robotlog-deviations".into(),
            schema_version: "1.0".into(),
            video_id: log.source().video_id(),
            revision: log.source().revision(),
            origin: Default::default(),
            deviations: answers,
        };
        locate_deviations(&mut log, &self.map, &self.document, &given, &reads).unwrap()
    }

    fn propose(
        &self,
        notes: &AnnotationSet,
        options: &UpdateOptions,
        name: &str,
    ) -> Result<(Update, PathBuf), String> {
        let output = self.files.path(name);
        propose(
            &self.map,
            &self.drawing,
            &self.spec,
            &self.document,
            notes,
            options,
            &output,
        )
        .map(|update| (update, output))
        .map_err(|problem| problem.to_string())
    }
}

fn until() -> UpdateOptions {
    UpdateOptions {
        expires: Some(EXPIRES.into()),
        ..Default::default()
    }
}

/// A person's review.
fn review(notes: &mut AnnotationSet, id: &str, status: ReviewStatus) {
    let note = notes.annotations.iter_mut().find(|n| n.id == id).unwrap();
    note.review.status = status;
}

fn accept_all(mut notes: AnnotationSet) -> AnnotationSet {
    for note in &mut notes.annotations {
        note.review.status = ReviewStatus::Accepted;
    }
    notes
}

fn area(report: &DeviationsReport, id: &str) -> Vec<[f64; 2]> {
    let note = report.annotations.get(id).unwrap();
    match &note.target.selectors[..] {
        [Selector::Polygon(polygon)] => polygon.points.clone(),
        other => panic!("{other:?}"),
    }
}

fn bounds(points: &[[f64; 2]]) -> [f64; 4] {
    points
        .iter()
        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
            [
                b[0].min(p[0]),
                b[1].min(p[1]),
                b[2].max(p[0]),
                b[3].max(p[1]),
            ]
        })
}

/// A PGM as docsvg writes it, read without docsvg: width and pixels.
fn pgm(path: &Path) -> (usize, Vec<u8>) {
    let bytes = std::fs::read(path).unwrap();
    let mut fields = Vec::new();
    let mut at = 0;
    while fields.len() < 4 {
        let end = at
            + bytes[at..]
                .iter()
                .position(u8::is_ascii_whitespace)
                .unwrap();
        fields.push(String::from_utf8(bytes[at..end].to_vec()).unwrap());
        at = end + 1;
    }
    assert_eq!(fields[0], "P5");
    (fields[1].parse().unwrap(), bytes[at..].to_vec())
}

fn follows_the_schema(path: &Path) {
    let schemas = json_schema::Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas"),
    };
    let value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let errors = schemas.check("spatial-1.0.schema.json", &value);
    assert!(errors.is_empty(), "{}: {errors:?}", path.display());
}

/// The cells, as row and column, that differ between two images.
fn differing(old: &Path, new: &Path) -> BTreeSet<(usize, usize)> {
    let ((width, a), (other, b)) = (pgm(old), pgm(new));
    assert_eq!((width, a.len()), (other, b.len()));
    (0..a.len())
        .filter(|i| a[*i] != b[*i])
        .map(|i| (i / width, i % width))
        .collect()
}

fn listed(update: &Update, layer: &str) -> BTreeSet<(usize, usize)> {
    update
        .changes
        .iter()
        .flat_map(|change| &change.changed)
        .filter(|cells| cells.layer == layer)
        .flat_map(|cells| {
            assert_eq!(
                cells.cells,
                cells.runs.iter().map(|[_, a, b]| b - a + 1).sum::<usize>()
            );
            &cells.runs
        })
        .flat_map(|[row, first, last]| (*first..=*last).map(move |column| (*row, column)))
        .collect()
}

#[test]
fn the_laser_locates_what_the_model_saw() {
    let round = Round::new();
    let report = round.locate(false, answers());
    assert_eq!(
        report.located,
        ["pallet", "door", "column"],
        "{:?}",
        report.unlocated
    );

    // The pallet's near side, 0.1 m wider all round. One unit is 5 cm.
    let [x0, y0, x1, y1] = bounds(&area(&report, "pallet"));
    let (low, high) = (on_page([2.9, 2.5]), on_page([3.1, 1.5]));
    for (got, want) in [(x0, low[0]), (y0, low[1]), (x1, high[0]), (y1, high[1])] {
        near(got, want, 0.6);
    }
    // The door and the column are the drawing's own elements.
    let whole = |id: &str, want: [f64; 4]| {
        let got = bounds(&area(&report, id));
        got.iter().zip(want).for_each(|(a, b)| near(*a, b, 0.01));
    };
    whole("door", [127.0, 80.0, 133.0, 100.0]);
    whole("column", [60.0, 52.0, 68.0, 60.0]);
    let note = serde_json::to_value(report.annotations.get("door").unwrap()).unwrap();
    assert_eq!(note["review"]["status"], "needs_review");
    assert_eq!(note["body"]["value"]["deviation"]["region"], "door-1");
    near(
        note["body"]["value"]["laser"]["distance_m"]
            .as_f64()
            .unwrap(),
        2.0,
        0.05,
    );
}

#[test]
fn what_the_laser_does_not_confirm_has_no_place() {
    let round = Round::new();
    // On a floor that is as drawn, all three are the model's mistakes.
    let report = round.locate(true, answers());
    assert!(report.located.is_empty());
    assert!(report.annotations.annotations.is_empty());
    let why: Vec<_> = report
        .unlocated
        .iter()
        .map(|left| (left.deviation.id.as_str(), left.reason))
        .collect();
    assert_eq!(
        why,
        [
            ("pallet", "not_confirmed"),
            ("door", "not_confirmed"),
            ("column", "not_confirmed")
        ]
    );
    assert!(
        report.unlocated[2].message.contains("still meets column-1")
            || report.unlocated[2].message.contains("no laser ray")
    );
    assert!(report.unlocated[0].deviation.text.contains("not as drawn"));

    // Looking beside the pallet, or without saying where.
    let mut nowhere = seen("nowhere", DeviationKind::Obstacle, 1.0, [0.0, 1.0]);
    nowhere.image_left = None;
    let report = round.locate(
        false,
        vec![
            seen("beside", DeviationKind::Obstacle, 1.0, [0.85, 0.98]),
            nowhere,
            seen("swapped", DeviationKind::Obstacle, 1.0, [0.7, 0.3]),
            seen("wall", DeviationKind::Missing, 3.0, [0.0, 0.2]),
        ],
    );
    assert!(report.located.is_empty(), "{:?}", report.located);
    assert!(
        report
            .unlocated
            .iter()
            .all(|left| left.reason == "not_confirmed")
    );
}

#[test]
fn only_accepted_deviations_reach_the_map_and_every_cell_is_explained() {
    let round = Round::new();
    let before: Vec<_> = ["map.pgm", "keepout_mask.pgm", "spatial.json"]
        .iter()
        .map(|name| std::fs::read(round.map.join(name)).unwrap())
        .collect();
    let mut notes = round.locate(false, answers()).annotations;
    review(&mut notes, "pallet", ReviewStatus::Accepted);
    review(&mut notes, "column", ReviewStatus::Accepted);
    let (update, output) = round.propose(&notes, &until(), "proposal").unwrap();
    assert_eq!(update.status, "proposed");
    for (file, folder) in [
        ("update.json", ""),
        ("spec.json", ""),
        ("spatial.json", "map"),
    ] {
        follows_the_schema(&output.join(folder).join(file));
    }
    let actions: Vec<_> = update
        .changes
        .iter()
        .map(|c| (c.annotation.as_str(), c.action))
        .collect();
    assert_eq!(
        actions,
        [
            ("pallet", Action::TemporaryKeepout),
            ("column", Action::RemoveElement)
        ]
    );
    assert_eq!(update.not_used[0].annotation, "door");
    assert_eq!(update.not_used[0].reason, "not-decided");

    // Exactly the cells that differ in the files are listed.
    let map = differing(&round.map.join("map.pgm"), &output.join("map/map.pgm"));
    let mask = differing(
        &round.map.join("keepout_mask.pgm"),
        &output.join("map/keepout_mask.pgm"),
    );
    assert_eq!(listed(&update, "map"), map);
    assert_eq!(listed(&update, "keepout_mask"), mask);
    assert_eq!(update.changed_cells, map.len() + mask.len());
    // 0.4 m x 0.4 m and 0.2 m x 1.0 m in cells of 0.05 m, turned.
    assert!((64..=110).contains(&map.len()), "{}", map.len());
    assert!((80..=140).contains(&mask.len()), "{}", mask.len());
    let evidence = serde_json::to_value(&update.changes[0]).unwrap();
    assert!(
        evidence["evidence"][1]["note"]
            .as_str()
            .unwrap()
            .contains("frame at 1 s")
    );
    assert!(evidence["place"]["laser"]["message_sha256"].is_string());

    // The files say what they are, and the present map is as it was.
    let located = |folder: &Path, floor: [f64; 2]| {
        let [x, y, _] = to_map(floor, 0.0);
        spatial::locate(folder, [x, y]).unwrap()
    };
    let new = output.join("map");
    assert!(spatial::verify(&new).unwrap().passed);
    assert_eq!(located(&new, [3.0, 2.0]).in_keepout, Some(true));
    assert_eq!(
        located(&new, [3.0, 2.0]).regions.last().unwrap().id,
        "pallet"
    );
    assert_eq!(
        located(&round.map, [2.7, 5.7]).occupancy.as_deref(),
        Some("occupied")
    );
    assert_eq!(located(&new, [2.7, 5.7]).occupancy.as_deref(), Some("free"));
    let zones: Value =
        serde_json::from_slice(&std::fs::read(new.join("zones.json")).unwrap()).unwrap();
    let zone = zones["zones"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["id"] == "pallet")
        .unwrap();
    assert_eq!(zone["properties"]["expires"], EXPIRES);
    for (name, bytes) in ["map.pgm", "keepout_mask.pgm", "spatial.json"]
        .iter()
        .zip(before)
    {
        assert_eq!(std::fs::read(round.map.join(name)).unwrap(), bytes);
    }

    // The drawing lost the column and nothing else.
    let original = std::fs::read_to_string(&round.drawing).unwrap();
    let column = r##"<rect id="column-1" x="60" y="52" width="8" height="8" fill="#555"/>"##;
    assert!(original.contains(column));
    let revised = std::fs::read_to_string(output.join(update.drawing.unwrap())).unwrap();
    assert_eq!(revised, original.replace(column, ""));

    // The written specification builds that map again, and without the
    // keepout once it has expired.
    let mut spec = spatial::load_spec(&output.join("spec.json")).unwrap();
    let again = round.files.path("again");
    let drawing = output.join("floor-mm.revised.svg");
    assert_eq!(
        spatial::build(&drawing, &spec, &again).unwrap().status,
        spatial::Status::Ok
    );
    assert!(
        differing(
            &new.join("keepout_mask.pgm"),
            &again.join("keepout_mask.pgm")
        )
        .is_empty()
    );
    let time = |text: &str| chrono::DateTime::parse_from_rfc3339(text).unwrap().to_utc();
    assert!(spec.drop_expired(time("2099-12-24T08:59:59Z")).is_empty());
    assert_eq!(spec.drop_expired(time("2099-12-24T09:00:00Z")), ["pallet"]);
    let later = round.files.path("later");
    spatial::build(&drawing, &spec, &later).unwrap();
    assert!(
        differing(
            &round.map.join("keepout_mask.pgm"),
            &later.join("keepout_mask.pgm")
        )
        .is_empty()
    );
}

#[test]
fn permanent_changes_are_drawn() {
    let round = Round::new();
    let notes = accept_all(round.locate(false, answers()).annotations);
    let options = UpdateOptions {
        persistence: BTreeMap::from([
            ("pallet".into(), Persistence::Permanent),
            ("door".into(), Persistence::Permanent),
        ]),
        ..Default::default()
    };
    let (update, output) = round.propose(&notes, &options, "proposal").unwrap();
    assert!(update.not_used.is_empty());
    assert_eq!(update.changes[0].action, Action::AddElement);
    assert_eq!(update.changes[0].element, "as-built-pallet");
    let state = |floor: [f64; 2]| {
        let [x, y, _] = to_map(floor, 0.0);
        spatial::locate(&output.join("map"), [x, y])
            .unwrap()
            .occupancy
            .unwrap()
    };
    assert_eq!(state([3.0, 2.0]), "occupied");
    assert_eq!(state([6.0, 4.0]), "occupied");
    assert_eq!(state([2.7, 5.7]), "free");
    assert_eq!(
        listed(&update, "map"),
        differing(&round.map.join("map.pgm"), &output.join("map/map.pgm"))
    );
    let revised = std::fs::read_to_string(output.join("floor-mm.revised.svg")).unwrap();
    assert!(revised.contains(r#"<polygon id="as-built-pallet""#) && !revised.contains("door-1"));
    assert!(revised.trim_end().ends_with("</svg>"));
}

#[test]
fn a_person_can_move_the_area() {
    let round = Round::new();
    let mut notes = round.locate(false, answers()).annotations;
    review(&mut notes, "pallet", ReviewStatus::Corrected);
    let note = notes
        .annotations
        .iter_mut()
        .find(|n| n.id == "pallet")
        .unwrap();
    let Selector::Polygon(polygon) = &mut note.target.selectors[0] else {
        panic!()
    };
    // The whole pallet, as the person knows it.
    polygon.points = [[3.0, 1.6], [3.8, 1.6], [3.8, 2.4], [3.0, 2.4]]
        .map(on_page)
        .to_vec();
    let (_, output) = round.propose(&notes, &until(), "proposal").unwrap();
    let [x, y, _] = to_map([3.7, 2.3], 0.0);
    let place = spatial::locate(&output.join("map"), [x, y]).unwrap();
    assert_eq!(place.in_keepout, Some(true));
}

#[test]
fn a_proposal_is_refused_or_says_what_is_left() {
    let round = Round::new();
    let notes = accept_all(round.locate(false, answers()).annotations);
    let refused = |notes: &AnnotationSet, options: &UpdateOptions| {
        let why = round.propose(notes, options, "refused").unwrap_err();
        let left = std::fs::read_dir(round.files.path("refused"));
        assert!(left.is_err() || left.unwrap().next().is_none());
        why
    };
    assert!(refused(&notes, &UpdateOptions::default()).contains("say when its keepout ends"));
    let soon = UpdateOptions {
        expires: Some("tomorrow".into()),
        ..Default::default()
    };
    assert!(refused(&notes, &soon).contains("not a time"));
    let mut unknown = until();
    unknown
        .persistence
        .insert("nobody".into(), Persistence::Permanent);
    assert!(refused(&notes, &unknown).contains("nobody"));
    let mut other = notes.clone();
    other.source_sha256 = Some("0".repeat(64));
    assert!(refused(&other, &until()).contains("not on the drawing"));

    // Each accepted one that is not used says why.
    let with = |edit: &dyn Fn(&mut Value)| {
        let mut changed = notes.clone();
        for note in &mut changed.annotations {
            edit(note.body.value.as_mut().unwrap());
        }
        let name = format!("left-{}", rand_name());
        round.propose(&changed, &until(), &name).unwrap().0
    };
    let update = with(&|value| value["deviation"]["persistence"] = json!("unclear"));
    assert_eq!(
        (update.status.as_str(), update.proposed.is_none()),
        ("nothing-to-apply", true)
    );
    assert!(
        update
            .not_used
            .iter()
            .all(|left| left.reason == "undecided-persistence")
    );
    let update = with(&|value| value["geometry_revision"] = json!("old"));
    assert!(
        update
            .not_used
            .iter()
            .all(|left| left.reason == "other-map" && left.accepted())
    );
    let update = with(&|value| value["deviation"]["region"] = json!("wall-outer"));
    let left: Vec<_> = update
        .not_used
        .iter()
        .map(|left| left.reason.as_str())
        .collect();
    assert_eq!(left, ["no-region", "no-region"]);
    let update = with(&|value| value["deviation"]["persistence"] = json!("temporary"));
    assert_eq!(update.not_used[0].reason, "nothing-to-change");

    // The files have to be those of the map.
    let mut spec = round.spec.clone();
    spec.map.padding_m = 1.0;
    let output = round.files.path("spec");
    let why = propose(
        &round.map,
        &round.drawing,
        &spec,
        &round.document,
        &notes,
        &until(),
        &output,
    );
    assert!(
        why.unwrap_err()
            .to_string()
            .contains("specification is not the one")
    );
}

/// A name no other call gave.
fn rand_name() -> usize {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The proposal is refused when what was accepted does not come out on the
/// map, and two additions never share an id.
#[test]
fn additions_have_to_be_seen_on_the_new_map() {
    let options = UpdateOptions {
        persistence: BTreeMap::from([
            ("a b".into(), Persistence::Permanent),
            ("a-b".into(), Persistence::Permanent),
        ]),
        ..Default::default()
    };
    let round = Round::new();
    let mut notes = round.locate(false, answers()[..1].to_vec()).annotations;
    let mut second = notes.annotations[0].clone();
    notes.annotations[0].id = "a b".into();
    second.id = "a-b".into();
    notes.annotations.push(second);
    let mut notes = accept_all(notes);
    let (update, _) = round.propose(&notes, &options, "two").unwrap();
    let ids: Vec<_> = update.changes.iter().map(|c| c.element.as_str()).collect();
    assert_eq!(ids, ["as-built-a-b", "as-built-a-b-2"]);

    // This drawing's style sheet hides what is added.
    let files = Files::new();
    let drawing = files.path("hidden.svg");
    let text = std::fs::read_to_string(fixture("floor-mm.svg")).unwrap();
    let style = "<style>polygon { display: none }</style></svg>";
    std::fs::write(&drawing, text.replace("</svg>", style)).unwrap();
    let mut spec = spatial::load_spec(&fixture("floor-mm.spec.json")).unwrap();
    spec.calibration.as_mut().unwrap().source_sha256 = None;
    let round = Round::on(&drawing, spec);
    notes.source_sha256 = Some(round.document.source_sha256.clone());
    let revision = spatial::load_manifest(&round.map).unwrap().revision;
    for note in &mut notes.annotations {
        note.body.value.as_mut().unwrap()["geometry_revision"] = json!(revision.geometry_revision);
    }
    let why = round.propose(&notes, &options, "hidden").unwrap_err();
    assert!(why.contains("not where it was accepted"), "{why}");
    assert!(!round.files.path("hidden/map").exists());
}

/// An element other parts refer to, and one that is not an SVG's, are left
/// for a person to change.
#[test]
fn what_docsvg_cannot_change_is_to_be_done_by_hand() {
    let files = Files::new();
    let drawing = files.path("floor.svg");
    let text = std::fs::read_to_string(fixture("floor-mm.svg")).unwrap();
    let text = text.replace("</svg>", "  <!-- see #column-1 -->\n</svg>");
    std::fs::write(&drawing, &text).unwrap();
    let mut spec = spatial::load_spec(&fixture("floor-mm.spec.json")).unwrap();
    spec.calibration.as_mut().unwrap().source_sha256 = None;
    let round = Round::on(&drawing, spec);
    let notes = accept_all(round.locate(false, answers()).annotations);
    let (update, output) = round.propose(&notes, &until(), "proposal").unwrap();
    let column = &update.changes[2];
    assert!(!column.applied && column.changed.is_empty());
    assert!(column.by_hand.as_ref().unwrap().contains("refer to it"));
    assert!(!output.join("floor.revised.svg").exists());
    assert_eq!(update.drawing, None);
}

#[test]
fn a_bad_temporary_keepout_stops_the_map() {
    let files = Files::new();
    let text = std::fs::read_to_string(fixture("floor-mm.spec.json")).unwrap();
    let mut value: Value = serde_json::from_str(&text).unwrap();
    let good = json!([[3, 0], [4, 0], [4, 1]]);
    for (id, polygon, expires) in [
        ("a", good.clone(), "2026-12-24"),
        ("a", json!([[3, 0], [4, 0]]), EXPIRES),
        ("door-1", good.clone(), EXPIRES),
        ("", good, EXPIRES),
    ] {
        value["temporary_keepouts"] = json!([{"id": id, "polygon": polygon, "expires": expires}]);
        let spec = spatial::parse_spec(&value.to_string()).unwrap();
        let built = spatial::build(&fixture("floor-mm.svg"), &spec, &files.path("map")).unwrap();
        assert_eq!(built.status, spatial::Status::Refused);
        assert!(
            built.reasons[0].starts_with("temporary-keepout"),
            "{:?}",
            built.reasons
        );
    }
}

#[test]
fn the_commands_go_from_a_recording_to_a_proposal() {
    let round = Round::new();
    let log = round.files.log(round_of(&world(false)));
    let run = |arguments: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .args(arguments)
            .current_dir(round.files.dir.path())
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.code().unwrap(), text)
    };
    let log = log.to_str().unwrap();
    let drawing = round.drawing.to_str().unwrap();
    let camera = ["--camera", CAMERA, "--pose", "/amcl_pose"];
    let read = [
        &["robotlog", "read", log][..],
        &camera,
        &["--start", "0", "--end", "6", "--output", "read"],
    ]
    .concat();
    assert_eq!(run(&read).0, 0);
    let record: Value =
        serde_json::from_slice(&std::fs::read(round.files.path("read/read.json")).unwrap())
            .unwrap();
    let given = json!({
        "schema": "document-svg/robotlog-deviations", "schema_version": "1.0",
        "video_id": record["video_id"], "revision": record["revision"],
        "origin": {"provider": null, "model": null, "run_id": null, "prompt_version": null},
        "deviations": answers(),
    });
    std::fs::write(round.files.path("deviations.json"), given.to_string()).unwrap();
    let locate = [
        &["robotlog", "deviations", log][..],
        &camera,
        &[
            "--laser",
            "/scan",
            "--camera-fov",
            "60",
            "--deviations",
            "deviations.json",
            "--read",
            "read",
            "--map",
            "map",
            "--drawing",
            drawing,
            "--output",
            "changes.json",
        ],
    ]
    .concat();
    let (code, text) = run(&locate);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("3 located, 0 not"), "{text}");
    assert_eq!(run(&["annotate", "validate", "changes.json"]).0, 0);

    let spec = fixture("floor-mm.spec.json");
    let propose = |notes: &str, output: &str, expires: &str| {
        run(&[
            "spatial",
            "update",
            "map",
            "--drawing",
            drawing,
            "--spec",
            spec.to_str().unwrap(),
            "--annotations",
            notes,
            "--expires",
            expires,
            "--output",
            output,
        ])
    };
    // Nobody has accepted anything yet.
    let (code, text) = propose("changes.json", "none", EXPIRES);
    assert_eq!(code, 1);
    assert!(text.contains("nobody has accepted it"), "{text}");
    // A person does, in a session.
    let (code, text) = run(&["manifest", drawing, "--output", "anchors"]);
    assert_eq!(code, 0, "{text}");
    let manifest = "anchors/manifest.json";
    let open = "session open --manifest anchors/manifest.json --session-id s-1 --level review \
                --annotations changes.json --output s-1.json";
    let (code, text) = run(&open.split_whitespace().collect::<Vec<_>>());
    assert_eq!(code, 0, "{text}");
    let session = || -> Value {
        serde_json::from_slice(&std::fs::read(round.files.path("s-1.json")).unwrap()).unwrap()
    };
    let opened = session();
    for (id, decision) in [
        ("pallet", "approve"),
        ("door", "reject"),
        ("column", "approve"),
    ] {
        let command = json!({
            "schemaVersion": "1.0", "requestId": id, "sessionId": "s-1",
            "documentId": opened["source"]["documentId"], "type": decision, "annotationId": id,
            "expectedRevision": session()["annotations"]["revision"],
            "expectedDisplayRevision": opened["display"]["displayRevision"],
            "actor": {"id": "floor-manager", "kind": "person"}, "at": "2026-12-22T10:00:00Z",
        });
        std::fs::write(round.files.path("command.json"), command.to_string()).unwrap();
        let apply = [
            "session",
            "apply",
            "s-1.json",
            "command.json",
            "--manifest",
            manifest,
        ];
        let (code, text) = run(&[&apply[..], &["--output", "s-1.json"]].concat());
        assert_eq!(code, 0, "{text}");
    }
    assert!(
        propose("s-1.json", "past", "2020-01-01T00:00:00Z")
            .1
            .contains("has passed")
    );
    let (code, text) = propose("s-1.json", "proposal", EXPIRES);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("column: column-1 taken off the drawing"),
        "{text}"
    );
    assert!(text.contains("not used door (rejected)"), "{text}");
    let (code, text) = run(&[
        "spatial",
        "map",
        "proposal/floor-mm.revised.svg",
        "--spec",
        "proposal/spec.json",
        "--as-of",
        "2099-12-25T00:00:00Z",
        "--output",
        "later",
    ]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("left out pallet"), "{text}");
    let (code, text) = run(&["robotlog", "schema", "--deviations"]);
    assert_eq!(code, 0);
    let schema: Value = serde_json::from_str(&text).unwrap();
    let item = &schema["properties"]["deviations"]["items"];
    let names: BTreeSet<&String> = item["properties"].as_object().unwrap().keys().collect();
    let one = serde_json::to_value(seen("a", DeviationKind::Missing, 1.0, [0.0, 1.0])).unwrap();
    let mut fields: BTreeSet<&String> = one.as_object().unwrap().keys().collect();
    let confidence = "confidence".to_owned();
    fields.insert(&confidence);
    assert_eq!(names, fields);
    assert_eq!(item["required"].as_array().unwrap().len(), names.len());
}
