//! A model's remarks from a meeting recording imported as annotations with
//! the page and the quote decided here, on the made-up decks of
//! tests/fixtures/meeting-remarks (scripts/generate-meeting-remarks-fixtures.py).
//!
//! No model is run and no recording exists: the fake remark candidates were
//! written by hand, and the frames of the "screen share" are drawn here from
//! the decks' own pages, scaled down onto a margin at given seconds, some
//! with a little noise, one beside a speaker tile and one of a desktop that
//! shows no page.

use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::sync::OnceLock;

use document_svg::ConvertOptions;
use document_svg::capabilities::Runtime;
use document_svg::sdk::remarks::{
    self, FlagCode, FrameDecision, ImportOptions, ImportReport, ImportStatus, PageImage,
    RecordingFrame, RemarkCandidates, UnplacedCode,
};
use document_svg::sdk::session::{Action, Actor, ActorKind, Command, OutcomeStatus};
use document_svg::sdk::{
    self, AccessLevel, DocumentSession, IndexOptions, IndexedDocument, OpenOptions, Permissions,
    ReviewStatus, SessionDocument,
};
use image::{Rgba, RgbaImage, imageops};
use serde_json::Value;

#[path = "support/json_schema.rs"]
mod json_schema;
use json_schema::Schemas;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/meeting-remarks")
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn expected() -> Value {
    read(&fixtures().join("expected.json"))
}

fn recording_sha256() -> String {
    expected()["recordingSha256"].as_str().unwrap().to_string()
}

fn candidates(name: &str) -> RemarkCandidates {
    serde_json::from_value(read(&fixtures().join("remarks").join(name))).unwrap()
}

fn document(name: &str) -> IndexedDocument {
    sdk::index_path(
        &fixtures().join("documents").join(name),
        &ConvertOptions::default(),
        IndexOptions {
            include_svg: true,
            ..IndexOptions::default()
        },
    )
    .unwrap()
}

fn pages(document: &IndexedDocument) -> Vec<PageImage> {
    let svgs: Vec<Option<Vec<u8>>> = document
        .pages
        .iter()
        .map(|page| page.svg.clone().map(String::into_bytes))
        .collect();
    remarks::page_images(&document.manifest, &svgs).unwrap()
}

/// How a page sits in a frame of the screen share.
#[derive(Clone, Copy)]
struct Share {
    /// The page's width as a share of the frame's.
    width: f64,
    /// Its top-left corner as shares of the room left around it.
    at: (f64, f64),
    margin: [u8; 3],
    /// Up to this much noise per channel, as compression leaves.
    noise: u8,
    /// A speaker's tile to the right of the page.
    tile: bool,
}

const FRAME: (u32, u32) = (1280, 720);
const DARK: [u8; 3] = [32, 33, 36];
const GREY: [u8; 3] = [60, 64, 67];
const WHITE: [u8; 3] = [255, 255, 255];

fn noisy(image: &mut RgbaImage, amount: u8, seed: u32) {
    let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    for pixel in image.pixels_mut() {
        for channel in 0..3 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let offset = i32::from((state >> 24) as u8 % (2 * amount + 1)) - i32::from(amount);
            pixel[channel] = (i32::from(pixel[channel]) + offset).clamp(0, 255) as u8;
        }
    }
}

/// A frame showing `page` as `share` lays it out, and where the page is in
/// it.
fn screen(page: &RgbaImage, share: Share, seed: u32) -> (RgbaImage, [u32; 4]) {
    let (frame_width, frame_height) = FRAME;
    let room = if share.tile {
        frame_width * 2 / 3
    } else {
        frame_width
    };
    let width = (f64::from(frame_width) * share.width).round() as u32;
    let height =
        (f64::from(page.height()) * f64::from(width) / f64::from(page.width())).round() as u32;
    let mut flat = page.clone();
    for pixel in flat.pixels_mut() {
        let alpha = f64::from(pixel[3]) / 255.0;
        for channel in 0..3 {
            pixel[channel] =
                (f64::from(pixel[channel]) * alpha + 255.0 * (1.0 - alpha)).round() as u8;
        }
        pixel[3] = 255;
    }
    let scaled = imageops::resize(&flat, width, height, imageops::FilterType::Triangle);
    let [r, g, b] = share.margin;
    let mut out = RgbaImage::from_pixel(frame_width, frame_height, Rgba([r, g, b, 255]));
    let x = (f64::from(room.saturating_sub(width)) * share.at.0).round() as u32;
    let y = (f64::from(frame_height.saturating_sub(height)) * share.at.1).round() as u32;
    imageops::replace(&mut out, &scaled, i64::from(x), i64::from(y));
    if share.tile {
        let tile = RgbaImage::from_fn(frame_width / 3 - 40, frame_height / 2, |tx, ty| {
            let (cx, cy) = (f64::from(tx) - 186.0, f64::from(ty) - 150.0);
            if cx * cx + cy * cy < 90.0 * 90.0 {
                Rgba([214, 170, 140, 255])
            } else {
                Rgba([84, 110, 122, 255])
            }
        });
        imageops::replace(
            &mut out,
            &tile,
            i64::from(frame_width * 2 / 3 + 20),
            i64::from(frame_height / 4),
        );
    }
    if share.noise > 0 {
        noisy(&mut out, share.noise, seed);
    }
    (out, [x, y, width, height])
}

/// A desktop with windows on it and no page.
fn desktop() -> RgbaImage {
    RgbaImage::from_fn(FRAME.0, FRAME.1, |x, y| {
        if (100..700).contains(&x) && (80..500).contains(&y) {
            if y < 120 {
                Rgba([230, 230, 230, 255])
            } else if (x / 40 + y / 40) % 2 == 0 {
                Rgba([250, 250, 250, 255])
            } else {
                Rgba([200, 220, 240, 255])
            }
        } else if (760..1180).contains(&x) && (200..640).contains(&y) {
            Rgba([40, 40, 40, 255])
        } else {
            Rgba([30, 80 + (y / 8) as u8 % 60, 140, 255])
        }
    })
}

fn frame(seconds: f64, image: RgbaImage, crop: Option<[u32; 4]>) -> RecordingFrame {
    let sha256 = sdk::manifest::sha256_hex(image.as_raw());
    RecordingFrame {
        seconds,
        image,
        sha256,
        crop,
    }
}

const CENTRED_DARK: Share = Share {
    width: 0.8,
    at: (0.5, 0.5),
    margin: DARK,
    noise: 0,
    tile: false,
};
const CORNER_WHITE: Share = Share {
    width: 0.6,
    at: (0.1, 0.2),
    margin: WHITE,
    noise: 3,
    tile: false,
};
const WIDE_GREY: Share = Share {
    width: 0.9,
    at: (0.5, 0.4),
    margin: GREY,
    noise: 4,
    tile: false,
};
const BESIDE_TILE: Share = Share {
    width: 0.55,
    at: (0.3, 0.5),
    margin: DARK,
    noise: 2,
    tile: true,
};

/// The frames of the deck's meeting: page 1 until 30 s, page 2 until 90 s,
/// page 3 until 120 s, a desktop at 125 s, page 2 beside a speaker at 135 s
/// (with its crop), nothing after.
fn deck_frames(pages: &[PageImage]) -> Vec<RecordingFrame> {
    let mut frames = Vec::new();
    let plan: [(usize, &[f64], &[Share]); 3] = [
        (
            0,
            &[5.0, 11.0, 15.0, 25.0, 27.0],
            &[CENTRED_DARK, WIDE_GREY],
        ),
        (
            1,
            &[35.0, 42.0, 50.0, 55.0, 62.0, 80.0],
            &[CORNER_WHITE, CENTRED_DARK, WIDE_GREY],
        ),
        (2, &[95.0, 102.0, 110.0, 116.0], &[WIDE_GREY, CORNER_WHITE]),
    ];
    for (page, seconds, shares) in plan {
        for (position, second) in seconds.iter().enumerate() {
            let (image, _) = screen(
                &pages[page].image,
                shares[position % shares.len()],
                *second as u32,
            );
            frames.push(frame(*second, image, None));
        }
    }
    frames.push(frame(125.0, desktop(), None));
    let (image, crop) = screen(&pages[1].image, BESIDE_TILE, 135);
    frames.push(frame(135.0, image, Some(crop)));
    frames
}

fn similar_frames(pages: &[PageImage]) -> Vec<RecordingFrame> {
    [
        (0, 5.0, CENTRED_DARK),
        (1, 10.0, CORNER_WHITE),
        (2, 20.0, WIDE_GREY),
    ]
    .into_iter()
    .map(|(page, seconds, share)| {
        frame(
            seconds,
            screen(&pages[page].image, share, seconds as u32).0,
            None,
        )
    })
    .collect()
}

/// A deck, its pages drawn and the frames of its meeting, made once.
struct Meeting {
    document: IndexedDocument,
    pages: Vec<PageImage>,
    frames: Vec<RecordingFrame>,
}

fn deck() -> &'static Meeting {
    static DECK: OnceLock<Meeting> = OnceLock::new();
    DECK.get_or_init(|| {
        let document = document("deck.drawio");
        let pages = pages(&document);
        let frames = deck_frames(&pages);
        Meeting {
            document,
            pages,
            frames,
        }
    })
}

fn similar() -> &'static Meeting {
    static SIMILAR: OnceLock<Meeting> = OnceLock::new();
    SIMILAR.get_or_init(|| {
        let document = document("similar.drawio");
        let pages = pages(&document);
        let frames = similar_frames(&pages);
        Meeting {
            document,
            pages,
            frames,
        }
    })
}

fn import(meeting: &Meeting, remarks: &str, options: &ImportOptions) -> ImportReport {
    remarks::import_remarks(
        &candidates(remarks),
        &meeting.document.manifest,
        &meeting.document.indexes(),
        &meeting.pages,
        &meeting.frames,
        &recording_sha256(),
        options,
    )
}

struct Run {
    document: IndexedDocument,
    report: ImportReport,
}

fn run_deck(options: &ImportOptions) -> Run {
    Run {
        document: deck().document.clone(),
        report: import(deck(), "deck.json", options),
    }
}

fn run_similar(options: &ImportOptions) -> ImportReport {
    import(similar(), "similar.json", options)
}

fn code<T: serde::Serialize>(value: T) -> String {
    serde_json::to_value(value)
        .unwrap()
        .as_str()
        .unwrap()
        .to_string()
}

/// Every remark of `report` against expected.json.
fn check_expected(report: &ImportReport) {
    let expected = expected();
    let mut checked = 0;
    for placed in &report.annotated {
        let want = &expected["remarks"][&placed.remark_id];
        assert_eq!(
            want["annotated"].as_str(),
            Some(placed.page_id.as_str()),
            "{}: {placed:?}",
            placed.remark_id
        );
        let flags: Vec<String> = placed.flags.iter().map(|flag| code(flag.code)).collect();
        let want_flags: Vec<String> = want["flags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|flag| flag.as_str().unwrap().to_string())
            .collect();
        assert_eq!(flags, want_flags, "{}", placed.remark_id);
        checked += 1;
    }
    for entry in &report.unplaced {
        let want = &expected["remarks"][&entry.remark_id];
        assert_eq!(
            want["unplaced"].as_str(),
            Some(code(entry.reason).as_str()),
            "{}: {entry:?}",
            entry.remark_id
        );
        if let Some(page) = want["page"].as_str() {
            assert_eq!(entry.page_id.as_deref(), Some(page), "{}", entry.remark_id);
        }
        if let Some(pages) = want["candidates"].as_array() {
            let pages: Vec<&str> = pages.iter().map(|page| page.as_str().unwrap()).collect();
            assert_eq!(entry.candidates, pages, "{}", entry.remark_id);
        }
        assert!(!entry.message.is_empty());
        checked += 1;
    }
    assert_eq!(checked, report.summary.remarks);
}

#[test]
fn the_frames_decide_the_page_and_the_quote_the_place() {
    let Run { report, .. } = run_deck(&ImportOptions::default());
    assert_eq!(
        report.status,
        ImportStatus::Partial,
        "{:#?}",
        report.refused
    );
    check_expected(&report);
    assert_eq!(report.summary.annotated, 5);
    assert_eq!(report.summary.flagged, 2);

    // Every frame of a page shows that page and no other, scaled and
    // placed as it is; the desktop shows none.
    for frame in &report.frames {
        let want = match frame.seconds {
            s if s < 30.0 => Some("page-0001"),
            s if s < 90.0 => Some("page-0002"),
            s if s < 120.0 => Some("page-0003"),
            s if s < 130.0 => None,
            _ => Some("page-0002"),
        };
        match want {
            Some(page) => {
                assert_eq!(frame.decision, FrameDecision::Matched, "{frame:?}");
                assert_eq!(frame.page_ids, [page], "{frame:?}");
                assert!(
                    frame.scores[0].score - frame.scores[1].score >= remarks::DEFAULT_MIN_MARGIN,
                    "{frame:?}"
                );
            }
            None => assert_eq!(frame.decision, FrameDecision::NoMatch, "{frame:?}"),
        }
    }
    let tile = report.frames.iter().find(|f| f.seconds == 135.0).unwrap();
    assert_eq!(code(tile.crop_method), "given");

    // A page the model named that the frames do not show is a flag, not
    // the page.
    let mismatch = report
        .annotated
        .iter()
        .find(|placed| placed.remark_id == "r-claim-mismatch")
        .unwrap();
    assert_eq!(mismatch.flags[0].code, FlagCode::PageClaimMismatch);
    assert!(mismatch.flags[0].message.contains("page 3"));
}

#[test]
fn two_pages_that_look_alike_are_held_as_ambiguous() {
    let report = run_similar(&ImportOptions::default());
    check_expected(&report);
    assert_eq!(report.summary.annotated, 1);
    for frame in &report.frames {
        if frame.seconds == 5.0 {
            assert_eq!(frame.decision, FrameDecision::Matched, "{frame:?}");
        } else {
            assert_eq!(frame.decision, FrameDecision::Ambiguous, "{frame:?}");
            assert_eq!(frame.page_ids, ["page-0002", "page-0003"], "{frame:?}");
        }
    }
    // Nothing was put on either of the two pages.
    let set = report.annotations.as_ref().unwrap();
    assert!(
        set.annotations
            .iter()
            .all(|annotation| annotation.target.page_id == "page-0001")
    );
}

#[test]
fn the_thresholds_are_the_callers() {
    // A margin no pair of pages meets holds every frame.
    let strict = run_similar(&ImportOptions {
        min_score: 0.3,
        min_margin: 0.99,
        ..ImportOptions::default()
    });
    assert!(
        strict
            .frames
            .iter()
            .all(|frame| frame.decision == FrameDecision::Ambiguous)
    );
    assert_eq!(strict.summary.annotated, 0);
    assert_eq!(strict.status, ImportStatus::None);
    // A score no frame reaches matches nothing.
    let Run { report, .. } = run_deck(&ImportOptions {
        min_score: 1.0,
        ..ImportOptions::default()
    });
    assert!(
        report
            .frames
            .iter()
            .all(|frame| frame.decision == FrameDecision::NoMatch)
    );
    assert!(
        report
            .unplaced
            .iter()
            .all(|entry| entry.reason != UnplacedCode::QuoteNotFound)
    );
    // Slack lets a frame just outside a remark count.
    let Run { report, .. } = run_deck(&ImportOptions {
        slack_seconds: 10.0,
        ..ImportOptions::default()
    });
    assert!(
        report
            .annotated
            .iter()
            .any(|placed| placed.remark_id == "r-total" && placed.frames.len() > 1)
    );
    assert!(
        ImportOptions {
            min_score: 0.0,
            ..ImportOptions::default()
        }
        .check()
        .is_err()
    );
}

#[test]
fn annotations_are_proposals_with_the_recording_by_hash_only() {
    let Run { document, report } = run_deck(&ImportOptions::default());
    let set = report.annotations.clone().unwrap();
    let validation = sdk::validate_set(&set, Some(&document.manifest), &document.indexes());
    assert!(validation.valid, "{validation:?}");
    assert_eq!(validation.warnings, 0, "{validation:?}");
    let resolutions = sdk::resolve_all(&set, &document.manifest, &document.indexes());
    assert!(
        resolutions
            .iter()
            .all(|resolution| resolution.status == sdk::ResolutionStatus::Resolved),
        "{resolutions:?}"
    );
    let recording = recording_sha256();
    for annotation in &set.annotations {
        assert_eq!(annotation.origin.origin_type, sdk::OriginType::Ai);
        assert_eq!(annotation.origin.provider.as_deref(), Some("fixture"));
        assert_eq!(
            annotation.origin.model.as_deref(),
            Some("fake-meeting-model")
        );
        assert_eq!(annotation.origin.run_id.as_deref(), Some("run-2026-12-01"));
        assert_eq!(
            annotation.origin.prompt_version.as_deref(),
            Some("meeting-remarks-v1")
        );
        assert_eq!(annotation.review.status, ReviewStatus::NeedsReview);
        assert!(annotation.review.requires_review);
        assert!(matches!(
            annotation.target.selectors[0],
            sdk::Selector::TextQuote(_)
        ));
        let media: Vec<_> = annotation
            .origin
            .evidence
            .iter()
            .filter(|evidence| evidence.kind == sdk::annotation::MEDIA_TIME_RANGE)
            .collect();
        assert_eq!(media.len(), 1);
        assert_eq!(media[0].media_sha256.as_deref(), Some(recording.as_str()));
        let remark = candidates("deck.json")
            .remarks
            .into_iter()
            .find(|remark| remark.id == annotation.id)
            .unwrap();
        assert_eq!(media[0].start_seconds, Some(remark.start_seconds));
        assert_eq!(media[0].end_seconds, Some(remark.end_seconds));
        // The model's confidence, unchanged.
        assert_eq!(annotation.origin.confidence, remark.confidence);
    }
    // Flags are in the review history for the person who reviews.
    let mismatch = set.get("r-claim-mismatch").unwrap();
    assert_eq!(mismatch.review.history.len(), 1);
    assert_eq!(
        mismatch.review.history[0].by.as_deref(),
        Some(remarks::ACTOR)
    );

    // The schemas.
    let schemas = Schemas {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/1.0"),
    };
    let value = serde_json::to_value(&set).unwrap();
    assert_eq!(
        schemas.check("annotation.schema.json", &value),
        Vec::<String>::new()
    );
    let report_value = serde_json::to_value(&report).unwrap();
    assert_eq!(
        schemas.check("meeting-remarks-report.schema.json", &report_value),
        Vec::<String>::new()
    );
    for name in ["deck.json", "similar.json"] {
        assert_eq!(
            schemas.check(
                "meeting-remarks.schema.json",
                &read(&fixtures().join("remarks").join(name))
            ),
            Vec::<String>::new()
        );
    }
    // A media_time_range without its hash or with its times backwards does
    // not validate.
    let mut broken = value.clone();
    let evidence = &mut broken["annotations"][0]["origin"]["evidence"][0];
    evidence.as_object_mut().unwrap().remove("mediaSha256");
    evidence["endSeconds"] = 0.into();
    assert!(!schemas.check("annotation.schema.json", &broken).is_empty());
    let report = sdk::validate(&broken, Some(&document.manifest), &document.indexes());
    assert_eq!(report.errors, 2, "{report:?}");
    for (file, constant) in [
        ("meeting-remarks.schema.json", remarks::CANDIDATES_SCHEMA),
        ("meeting-remarks-report.schema.json", remarks::REPORT_SCHEMA),
    ] {
        assert_eq!(
            std::fs::read_to_string(schemas.root.join(file)).unwrap(),
            constant
        );
    }

    // No recording, frame or transcript is in the sidecar or the report:
    // only the model's summaries and quotes, the document's words and hashes.
    let text = serde_json::to_string(&set).unwrap();
    assert!(!text.contains("base64") && !text.contains("data:"));
    assert!(text.len() < 20_000, "{}", text.len());
    assert!(
        serde_json::to_string(&report_value).unwrap().len() < 40_000,
        "the report holds no pictures"
    );
}

#[test]
fn the_same_inputs_give_the_same_bytes_in_any_frame_order() {
    let Meeting {
        document,
        pages,
        frames,
    } = deck();
    let mut reversed = frames.clone();
    reversed.reverse();
    let outputs: Vec<String> = [frames, &reversed]
        .into_iter()
        .map(|frames| {
            serde_json::to_string(&remarks::import_remarks(
                &candidates("deck.json"),
                &document.manifest,
                &document.indexes(),
                pages,
                frames,
                &recording_sha256(),
                &ImportOptions::default(),
            ))
            .unwrap()
        })
        .collect();
    assert_eq!(outputs[0], outputs[1]);
    // Nothing in it reads a clock.
    assert!(!outputs[0].contains("\"created\"") && !outputs[0].contains("\"at\""));
    assert!(!outputs[0].contains("2026-12-14"));
}

#[test]
fn remarks_of_another_recording_or_document_are_refused() {
    let Meeting {
        document,
        pages,
        frames,
    } = deck();
    let import = |candidates: &RemarkCandidates, recording: &str, pages: &[PageImage]| {
        remarks::import_remarks(
            candidates,
            &document.manifest,
            &document.indexes(),
            pages,
            frames,
            recording,
            &ImportOptions::default(),
        )
    };
    let other = "0".repeat(64);
    let report = import(&candidates("deck.json"), &other, pages);
    assert_eq!(report.status, ImportStatus::Refused);
    assert!(report.annotations.is_none());
    assert!(report.refused[0].contains("recording"));
    let mut elsewhere = candidates("deck.json");
    elsewhere.document.document_id = Some("another-document".into());
    let report = import(&elsewhere, &recording_sha256(), pages);
    assert_eq!(report.status, ImportStatus::Refused);
    // Every page is needed to compare with.
    let report = import(&candidates("deck.json"), &recording_sha256(), &pages[..2]);
    assert_eq!(report.status, ImportStatus::Refused);
    assert!(report.refused[0].contains("page-0003"));
    // The whole file about the earlier revision: nothing is annotated.
    let mut old = candidates("deck.json");
    old.document.revision = Some("f".repeat(64));
    let report = import(&old, &recording_sha256(), pages);
    assert_eq!(report.summary.annotated, 0);
    assert!(
        report
            .unplaced
            .iter()
            .filter(|entry| entry.reason != UnplacedCode::Invalid)
            .all(|entry| entry.reason == UnplacedCode::StaleRevision)
    );
}

#[test]
fn unconfirmed_annotations_look_unconfirmed_when_drawn_and_exported() {
    let Run { document, report } = run_deck(&ImportOptions::default());
    let mut set = report.annotations.unwrap();
    let resolutions = sdk::resolve_all(&set, &document.manifest, &document.indexes());
    let page = document.manifest.page("page-0002").unwrap();
    let draw = |set: &sdk::AnnotationSet| {
        let annotations: Vec<&sdk::Annotation> = set
            .annotations
            .iter()
            .filter(|annotation| annotation.target.page_id == "page-0002")
            .collect();
        sdk::render_overlay(
            page,
            &annotations,
            &resolutions,
            &sdk::OverlayOptions::default(),
        )
    };
    let drawn = draw(&set);
    assert_eq!(
        drawn.matches(sdk::overlay::UNCONFIRMED_MARK).count(),
        3,
        "{drawn}"
    );
    assert_eq!(
        drawn.matches("data-review-status=\"needs_review\"").count(),
        3
    );
    assert_eq!(drawn.matches("stroke-dasharray").count(), 3);
    let coco = sdk::export(
        &set,
        &document.manifest,
        &resolutions,
        sdk::ExportFormat::Coco,
    );
    assert!(
        coco.warnings
            .iter()
            .any(|warning| warning.contains("5 annotation(s) are unconfirmed")),
        "{:?}",
        coco.warnings
    );
    // Once a person accepts one, it is drawn as confirmed.
    set.annotations
        .iter_mut()
        .find(|annotation| annotation.id == "r-total")
        .unwrap()
        .review
        .status = ReviewStatus::Accepted;
    let drawn = draw(&set);
    assert_eq!(drawn.matches(sdk::overlay::UNCONFIRMED_MARK).count(), 2);
    assert_eq!(drawn.matches("data-review-status=\"accepted\"").count(), 1);
}

#[test]
fn a_person_decides_in_the_session() {
    let Run {
        document: indexed,
        report,
    } = run_deck(&ImportOptions::default());
    let document = SessionDocument::new(indexed.manifest.clone(), indexed.indexes()).unwrap();
    let mut session = DocumentSession::open(
        &document,
        OpenOptions {
            session_id: "s-meeting".into(),
            permissions: Permissions {
                level: AccessLevel::Review,
                pages: Vec::new(),
                outputs: Vec::new(),
            },
            created_at: None,
            expires_at: None,
            runtime: Runtime::Native,
            annotations: None,
        },
    )
    .unwrap();
    let commands = remarks::review_commands(&report, &session).unwrap();
    assert_eq!(commands.len(), report.summary.annotated);
    for command in &commands {
        let outcome = session.apply(command, Some(&document));
        assert_eq!(outcome.status, OutcomeStatus::Applied, "{outcome:?}");
    }
    assert!(session.decisions.is_empty());
    let outcome = session.apply(
        &Command {
            schema_version: "1.0".into(),
            request_id: "person-1".into(),
            session_id: session.session_id.clone(),
            document_id: session.source.document_id.clone(),
            expected_revision: Some(session.annotations.revision),
            expected_display_revision: Some(session.display.display_revision.clone()),
            actor: Some(Actor {
                id: "reviewer".into(),
                kind: ActorKind::Person,
            }),
            at: Some("2026-12-14T10:00:00Z".into()),
            action: Action::Approve {
                annotation_id: "r-total".into(),
                note: None,
                corrected: false,
            },
        },
        Some(&document),
    );
    assert_eq!(outcome.status, OutcomeStatus::Applied, "{outcome:?}");
    assert_eq!(
        session.annotations.get("r-total").unwrap().review.status,
        ReviewStatus::Accepted
    );
    // Importing and queueing again keeps the decision.
    for command in remarks::review_commands(&report, &session).unwrap() {
        let outcome = session.apply(&command, Some(&document));
        assert_eq!(outcome.status, OutcomeStatus::Applied, "{outcome:?}");
    }
    assert_eq!(
        session.annotations.get("r-total").unwrap().review.status,
        ReviewStatus::Accepted
    );

    // The annotations carry over to another revision with reanchor: here
    // the earlier one, where the draw.io cells are the same objects with
    // other amounts in them.
    let old = self::document("deck-v0.drawio");
    let set = report.annotations.unwrap();
    let (from, to) = (indexed.indexes(), old.indexes());
    let moved = sdk::reanchor_all(&set, (&indexed.manifest, &from), (&old.manifest, &to));
    assert_eq!(moved.len(), 5);
    for result in &moved {
        assert_eq!(result.status, sdk::ResolutionStatus::Resolved, "{result:?}");
        let annotation = result.annotation.as_ref().unwrap();
        assert_eq!(
            annotation.target.source_sha256.as_deref(),
            Some(old.manifest.source_sha256.as_str())
        );
        assert_eq!(annotation.review.status, ReviewStatus::NeedsReview);
    }
}

#[test]
fn the_command_line_writes_the_sidecar_report_and_overlay() {
    let docsvg = env!("CARGO_BIN_EXE_docsvg");
    let folder = tempfile::tempdir().unwrap();
    let mut entries = Vec::new();
    for (position, frame) in deck().frames.iter().enumerate() {
        let name = format!("frame-{position:02}.png");
        frame.image.save(folder.path().join(&name)).unwrap();
        entries.push(serde_json::json!({
            "seconds": frame.seconds, "path": name, "crop": frame.crop,
        }));
    }
    let frames = folder.path().join("frames.json");
    std::fs::write(
        &frames,
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema": remarks::FRAMES,
            "schemaVersion": "1.0",
            "recordingSha256": recording_sha256(),
            "frames": entries,
        }))
        .unwrap(),
    )
    .unwrap();
    let out = folder.path().join("out");
    let run = || {
        Process::new(docsvg)
            .args(["annotate", "import-remarks"])
            .arg(fixtures().join("remarks/deck.json"))
            .arg("--frames")
            .arg(&frames)
            .arg("--input")
            .arg(fixtures().join("documents/deck.drawio"))
            .arg("--output")
            .arg(folder.path().join("annotations.json"))
            .arg("--report")
            .arg(folder.path().join("report.json"))
            .arg("--overlay")
            .arg(&out)
            .output()
            .unwrap()
    };
    let output = run();
    // Some remarks are kept without a place: exit status 1.
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("annotated r-total on page-0002"),
        "{stdout}"
    );
    assert!(
        stdout.contains("unplaced r-no-page (page_not_found)"),
        "{stdout}"
    );
    let annotations = std::fs::read(folder.path().join("annotations.json")).unwrap();
    let report = std::fs::read(folder.path().join("report.json")).unwrap();
    let set: sdk::AnnotationSet = serde_json::from_slice(&annotations).unwrap();
    assert_eq!(set.annotations.len(), 5);
    let overlay = std::fs::read_to_string(out.join("page-0002.svg")).unwrap();
    assert!(overlay.contains(sdk::overlay::UNCONFIRMED_MARK));
    assert!(overlay.contains("docsvg-page"));
    // Again: the same bytes.
    run();
    assert_eq!(
        std::fs::read(folder.path().join("annotations.json")).unwrap(),
        annotations
    );
    assert_eq!(
        std::fs::read(folder.path().join("report.json")).unwrap(),
        report
    );

    // --schema prints the candidates' schema.
    let schema = Process::new(docsvg)
        .args(["annotate", "import-remarks", "--schema"])
        .output()
        .unwrap();
    assert!(schema.status.success());
    assert_eq!(
        String::from_utf8(schema.stdout).unwrap(),
        remarks::CANDIDATES_SCHEMA
    );

    // A recording given to check is hashed, never copied.
    let recording = folder.path().join("recording.bin");
    std::fs::write(&recording, b"not the recording").unwrap();
    let refused = Process::new(docsvg)
        .args(["annotate", "import-remarks"])
        .arg(fixtures().join("remarks/deck.json"))
        .arg("--frames")
        .arg(&frames)
        .arg("--input")
        .arg(fixtures().join("documents/deck.drawio"))
        .arg("--recording")
        .arg(&recording)
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("the remarks are about recording"),
        "{refused:?}"
    );
}
