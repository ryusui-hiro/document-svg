//! `docsvg motion read` and `docsvg motion findings`: an SVG that moves read
//! as a video by a client-executed video reader, without encoding a video,
//! and the reader's timed findings kept as annotations. A fake reader plays
//! recorded `video_read_call` items; nothing reaches a network or needs an
//! API key.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use document_svg::motion::video::{FrameRequest, ReadRequest, Size, VideoLimits, VideoSource};
use document_svg::motion::{Cancel, Limits, MotionError};
use serde_json::{Value, json};

fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .current_dir(repository())
        .env_remove("OPENAI_API_KEY")
        .output()
        .unwrap()
}

fn ok(output: &Output) -> String {
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn refused(output: &Output) -> String {
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn motion(name: &str) -> String {
    format!("tests/fixtures/motion/{name}")
}

fn dir(folder: &tempfile::TempDir, name: &str) -> PathBuf {
    folder.path().join(name)
}

/// `docsvg motion read ... --json`, and its answer.
fn read(asset: &str, recipe: Option<&str>, output: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["motion", "read", asset];
    args.extend(recipe);
    args.extend(["--output", output.to_str().unwrap(), "--json"]);
    args.extend_from_slice(extra);
    serde_json::from_str(&ok(&docsvg(&args))).unwrap()
}

fn rgba(path: &Path) -> image::RgbaImage {
    image::open(path).unwrap().to_rgba8()
}

fn seconds(list: &[f64]) -> String {
    list.iter()
        .map(f64::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn timestamps(answer: &Value) -> Vec<f64> {
    answer["record"]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|frame| frame["timestamp_seconds"].as_f64().unwrap())
        .collect()
}

/// The frames `docsvg motion frames --at` draws at `times`, by second.
fn frames_at(
    folder: &tempfile::TempDir,
    name: &str,
    asset: &str,
    recipe: &str,
    times: &[f64],
    extra: &[&str],
) -> Vec<PathBuf> {
    let out = dir(folder, name);
    let at = seconds(times);
    let mut args = vec![
        "motion",
        "frames",
        asset,
        recipe,
        "--output",
        out.to_str().unwrap(),
        "--at",
        &at,
    ];
    args.extend_from_slice(extra);
    ok(&docsvg(&args));
    times
        .iter()
        .enumerate()
        .map(|(i, t)| out.join(format!("frame-{:04}-{t:.3}s.png", i + 1)))
        .collect()
}

/// A fixture, its state, start, end and fps, and the seconds expected.
type Case<'a> = (
    &'a str,
    Option<&'a str>,
    &'a str,
    &'a str,
    &'a str,
    &'a [f64],
);

#[test]
fn frames_match_motion_frames_at_the_same_seconds_with_an_exclusive_end() {
    let folder = tempfile::tempdir().unwrap();
    let cases: [Case; 4] = [
        ("logo", None, "0.5", "1.5", "4", &[0.5, 0.75, 1.0, 1.25]),
        ("icon", Some("idle"), "1.5", "2", "4", &[1.5, 1.75]),
        ("caption", None, "0.1", "0.4", "10", &[0.1, 0.2, 0.3]),
        ("caption", None, "0", "1.2", "2.5", &[0.0, 0.4, 0.8]),
    ];
    for (n, (name, state, start, end, fps, expected)) in cases.into_iter().enumerate() {
        let asset = motion(&format!("{name}.svg"));
        let recipe = motion(&format!("{name}.motion.json"));
        let out = dir(&folder, &format!("read-{n}"));
        let mut extra = vec!["--start", start, "--end", end, "--fps", fps];
        if let Some(state) = state {
            extra.extend(["--state", state]);
        }
        let answer = read(&asset, Some(&recipe), &out, &extra);
        let times = timestamps(&answer);
        assert_eq!(times, expected, "{name}");
        assert!(times.windows(2).all(|w| w[0] < w[1]), "{name}: {times:?}");
        let end: f64 = end.parse().unwrap();
        assert!(times.iter().all(|t| *t < end), "{name}: the end is drawn");
        let state_args: Vec<&str> = state.map_or(Vec::new(), |s| vec!["--state", s]);
        let reference = frames_at(
            &folder,
            &format!("frames-{n}"),
            &asset,
            &recipe,
            &times,
            &state_args,
        );
        for (i, frame) in answer["frames"].as_array().unwrap().iter().enumerate() {
            let png = out.join(frame["png"].as_str().unwrap());
            assert_eq!(
                std::fs::read(&png).unwrap(),
                std::fs::read(&reference[i]).unwrap(),
                "{name} at {} s",
                times[i]
            );
        }
        // The record cites every frame by its bytes.
        for (frame, record) in answer["frames"]
            .as_array()
            .unwrap()
            .iter()
            .zip(answer["record"]["frames"].as_array().unwrap())
        {
            let bytes = std::fs::read(out.join(frame["png"].as_str().unwrap())).unwrap();
            assert_eq!(
                record["sha256"],
                document_svg::motion::sha256_hex(&bytes),
                "{name}"
            );
        }
    }
}

#[test]
fn a_looping_state_is_one_period_and_its_end_shows_its_start() {
    let folder = tempfile::tempdir().unwrap();
    let (asset, recipe) = (motion("icon.svg"), motion("icon.motion.json"));
    let metadata: Value = serde_json::from_str(&ok(&docsvg(&[
        "motion",
        "read",
        &asset,
        &recipe,
        "--metadata",
        "--json",
    ])))
    .unwrap();
    assert_eq!(metadata["duration_seconds"], 2.0);
    assert_eq!(metadata["loop"], true);
    assert_eq!(metadata["source_fps"], 20.0);
    assert_eq!(metadata["has_audio"], false);
    assert_eq!(metadata["timeline"], "frames");
    // [0, 2) at 1 fps: 0 and 1, never 2, which is 0 again.
    let answer = read(
        &asset,
        Some(&recipe),
        &dir(&folder, "period"),
        &["--start", "0", "--end", "2", "--fps", "1"],
    );
    assert_eq!(timestamps(&answer), [0.0, 1.0]);
    let at = frames_at(&folder, "boundary", &asset, &recipe, &[0.0, 2.0], &[]);
    assert_eq!(rgba(&at[0]), rgba(&at[1]));
    assert_eq!(
        std::fs::read(dir(&folder, "period").join("frame-0001-0.000s.png")).unwrap(),
        std::fs::read(&at[1]).unwrap()
    );
    // Past the period is refused, not wrapped.
    let message = refused(&docsvg(&[
        "motion",
        "read",
        &asset,
        &recipe,
        "--start",
        "1.5",
        "--end",
        "2.5",
        "--fps",
        "2",
        "--output",
        dir(&folder, "past").to_str().unwrap(),
    ]));
    assert!(
        message.contains("one period of a looping state"),
        "{message}"
    );
    assert!(!dir(&folder, "past").exists());
}

/// The mean and largest difference of two pictures' channels.
fn difference(a: &image::RgbaImage, b: &image::RgbaImage) -> (f64, u8) {
    assert_eq!(a.dimensions(), b.dimensions());
    let mut sum = 0u64;
    let mut most = 0u8;
    for (x, y) in a.as_raw().iter().zip(b.as_raw()) {
        let d = x.abs_diff(*y);
        sum += u64::from(d);
        most = most.max(d);
    }
    (sum as f64 / a.as_raw().len() as f64, most)
}

#[test]
fn crop_and_size_match_a_crop_of_the_full_frame() {
    let folder = tempfile::tempdir().unwrap();
    for (name, crop, at) in [
        ("logo", [60u32, 20, 100, 80], "1"),
        ("caption", [30, 30, 200, 60], "1.1"),
    ] {
        let asset = motion(&format!("{name}.svg"));
        let recipe = motion(&format!("{name}.motion.json"));
        let crop_arg = format!("{},{},{},{}", crop[0], crop[1], crop[2], crop[3]);
        let end = format!("{}", at.parse::<f64>().unwrap() + 0.05);
        let base = ["--start", at, "--end", &end, "--fps", "10"];
        let full = read(
            &asset,
            Some(&recipe),
            &dir(&folder, &format!("{name}-full")),
            &base,
        );
        let full = rgba(
            &dir(&folder, &format!("{name}-full")).join(full["frames"][0]["png"].as_str().unwrap()),
        );
        // Crop alone: one frame pixel per source pixel.
        let mut args = base.to_vec();
        args.extend(["--crop", &crop_arg]);
        let cropped = read(
            &asset,
            Some(&recipe),
            &dir(&folder, &format!("{name}-crop")),
            &args,
        );
        assert_eq!(cropped["record"]["render"]["width"], crop[2]);
        let cropped = rgba(
            &dir(&folder, &format!("{name}-crop"))
                .join(cropped["frames"][0]["png"].as_str().unwrap()),
        );
        let expected =
            image::imageops::crop_imm(&full, crop[0], crop[1], crop[2], crop[3]).to_image();
        let (mean, most) = difference(&cropped, &expected);
        assert!(
            mean < 0.05 && most <= 2,
            "{name} crop: mean {mean}, most {most}"
        );

        // Crop and twice the size, against the frame drawn twice as wide.
        let size = format!("{}x{}", crop[2] * 2, crop[3] * 2);
        let mut args = base.to_vec();
        args.extend(["--crop", &crop_arg, "--size", &size]);
        let large = read(
            &asset,
            Some(&recipe),
            &dir(&folder, &format!("{name}-large")),
            &args,
        );
        assert_eq!(large["record"]["render"]["scale"], 2.0);
        let large = rgba(
            &dir(&folder, &format!("{name}-large"))
                .join(large["frames"][0]["png"].as_str().unwrap()),
        );
        let width = (full.width() * 2).to_string();
        let wide = frames_at(
            &folder,
            &format!("{name}-wide"),
            &asset,
            &recipe,
            &[at.parse().unwrap()],
            &["--width", &width],
        );
        let wide = rgba(&wide[0]);
        let expected =
            image::imageops::crop_imm(&wide, crop[0] * 2, crop[1] * 2, crop[2] * 2, crop[3] * 2)
                .to_image();
        let (mean, most) = difference(&large, &expected);
        assert!(
            mean < 0.5 && most <= 64,
            "{name} 2x: mean {mean}, most {most}"
        );

        // A size of another shape fits the crop inside; the rest is clear.
        let size = format!("{}x{}", crop[2] * 3, crop[3]);
        let mut args = base.to_vec();
        args.extend(["--crop", &crop_arg, "--size", &size]);
        let fitted = read(
            &asset,
            Some(&recipe),
            &dir(&folder, &format!("{name}-fit")),
            &args,
        );
        assert_eq!(
            fitted["record"]["render"]["content_box"],
            json!([
                f64::from(crop[2]),
                0.0,
                f64::from(crop[2]),
                f64::from(crop[3])
            ])
        );
        let fitted = rgba(
            &dir(&folder, &format!("{name}-fit"))
                .join(fitted["frames"][0]["png"].as_str().unwrap()),
        );
        for (x, _, pixel) in fitted.enumerate_pixels() {
            if x < crop[2] || x >= crop[2] * 2 {
                assert_eq!(
                    pixel.0[3], 0,
                    "{name}: column {x} outside the crop is drawn"
                );
            }
        }
        let middle = image::imageops::crop_imm(&fitted, crop[2], 0, crop[2], crop[3]).to_image();
        let expected =
            image::imageops::crop_imm(&full, crop[0], crop[1], crop[2], crop[3]).to_image();
        let (mean, most) = difference(&middle, &expected);
        assert!(
            mean < 0.05 && most <= 2,
            "{name} fitted: mean {mean}, most {most}"
        );
    }
}

/// The 16-bit samples and rate of a mono WAV.
fn wav(bytes: &[u8]) -> (u32, Vec<i16>) {
    assert_eq!(&bytes[..4], b"RIFF");
    let rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let samples = bytes[44..]
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    (rate, samples)
}

#[test]
fn sound_starts_and_lasts_as_the_interval_and_short_intervals_have_none() {
    let folder = tempfile::tempdir().unwrap();
    let scene = "tests/fixtures/code-media-lighthouse.svg";
    let whole = dir(&folder, "whole.wav");
    ok(&docsvg(&["media", scene, "--wav", whole.to_str().unwrap()]));
    let (rate, all) = wav(&std::fs::read(&whole).unwrap());
    assert_eq!(rate, 16_000);

    let answer = read(
        scene,
        None,
        &dir(&folder, "sound"),
        &["--start", "1.25", "--end", "2.5", "--fps", "2"],
    );
    let audio = &answer["record"]["audio"];
    assert_eq!(audio["start_seconds"], 1.25);
    assert_eq!(audio["end_seconds"], 2.5);
    assert_eq!(audio["samples"], 20_000);
    let (rate, samples) = wav(&std::fs::read(dir(&folder, "sound").join("audio.wav")).unwrap());
    assert_eq!(rate, 16_000);
    assert_eq!(samples.len(), 20_000);
    assert_eq!(samples, all[20_000..40_000]);

    // Sound only, at the end of the sound: silence fills the rest.
    let answer = read(
        scene,
        None,
        &dir(&folder, "tail"),
        &["--start", "4.5", "--end", "5"],
    );
    assert_eq!(answer["frames"], json!([]));
    assert_eq!(answer["record"]["audio"]["samples"], 8_000);

    // Under 12.5 ms: frames, no sound, and a note saying so.
    let answer = read(
        scene,
        None,
        &dir(&folder, "short"),
        &["--start", "1", "--end", "1.0124", "--fps", "10"],
    );
    assert_eq!(answer["audio"], Value::Null);
    assert_eq!(answer["record"]["audio"], Value::Null);
    assert_eq!(timestamps(&answer), [1.0]);
    assert!(!dir(&folder, "short").join("audio.wav").exists());
    assert!(
        answer["record"]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().contains("shorter than 12.5 ms")),
        "{answer}"
    );
    let answer = read(
        scene,
        None,
        &dir(&folder, "just"),
        &["--start", "1", "--end", "1.0125"],
    );
    assert_eq!(answer["record"]["audio"]["samples"], 200);

    // Over the sound limit of one read: refused, nothing written.
    let source = VideoSource::open(
        &std::fs::read(repository().join(scene)).unwrap(),
        None,
        None,
        &Limits::default(),
    )
    .unwrap();
    let limits = VideoLimits {
        max_audio_seconds: 1.0,
        ..VideoLimits::default()
    };
    let request = ReadRequest {
        video_id: None,
        start_seconds: 0.0,
        end_seconds: 2.0,
        frames: None,
        audio: true,
    };
    assert!(matches!(
        source.read(&request, &limits, &Cancel::new()),
        Err(MotionError::Limit(_))
    ));
    let quiet = ReadRequest {
        audio: false,
        ..request
    };
    assert!(
        source
            .read(&quiet, &limits, &Cancel::new())
            .unwrap()
            .wav
            .is_none()
    );
}

#[test]
fn over_the_limits_scripts_and_external_references_are_refused_or_not_run() {
    let folder = tempfile::tempdir().unwrap();
    let (asset, recipe) = (motion("logo.svg"), motion("logo.motion.json"));
    let out = dir(&folder, "never");
    let out_arg = out.to_str().unwrap().to_owned();
    for (extra, why) in [
        (
            vec!["--start", "0", "--end", "2", "--fps", "40"],
            "at most 64 are returned",
        ),
        (
            vec!["--start", "0", "--end", "1", "--fps", "61"],
            "at most 60",
        ),
        (
            vec![
                "--start", "0", "--end", "1", "--fps", "1", "--size", "5000x10",
            ],
            "refused rather than made smaller",
        ),
        (
            vec![
                "--start",
                "0",
                "--end",
                "2",
                "--fps",
                "30",
                "--size",
                "1920x1080",
            ],
            "Ask for fewer frames",
        ),
        (
            vec![
                "--start",
                "0",
                "--end",
                "1",
                "--fps",
                "1",
                "--crop",
                "200,0,100,10",
            ],
            "not inside",
        ),
        (
            vec!["--start", "1", "--end", "3", "--fps", "1"],
            "past its end",
        ),
        (
            vec!["--start", "1", "--end", "1", "--fps", "1"],
            "start_seconds < end_seconds",
        ),
        (
            vec![
                "--start",
                "0",
                "--end",
                "1",
                "--fps",
                "1",
                "--video-id",
                "docsvg-000000000000000000000000",
            ],
            "is not this source",
        ),
    ] {
        let mut args = vec!["motion", "read", &asset, &recipe, "--output", &out_arg];
        args.extend(extra.iter().copied());
        let message = refused(&docsvg(&args));
        assert!(message.contains(why), "{extra:?}: {message}");
        assert!(!out.exists(), "{extra:?} wrote something");
    }

    // A script is never run: the frame shows what the markup draws.
    let scripted = dir(&folder, "scripted.svg");
    std::fs::write(
        &scripted,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect id="r" width="40" height="20" fill="#3366cc"><animate attributeName="width" from="10" to="40" dur="2s" fill="freeze"/></rect><script>document.getElementById('r').setAttribute('fill', 'red')</script></svg>"##,
    )
    .unwrap();
    let answer = read(
        scripted.to_str().unwrap(),
        None,
        &dir(&folder, "scripted"),
        &["--start", "1", "--end", "1.5", "--fps", "2"],
    );
    let frame = rgba(&dir(&folder, "scripted").join(answer["frames"][0]["png"].as_str().unwrap()));
    assert_eq!(frame.get_pixel(5, 10).0, [0x33, 0x66, 0xcc, 255]);
    assert_eq!(frame.get_pixel(35, 10).0[3], 0, "the width at 1 s is 25");
    assert!(
        answer["record"]["notes"][0]
            .as_str()
            .unwrap()
            .contains("script(s) in the SVG are not run")
    );

    // An external reference is refused, never fetched.
    let external = dir(&folder, "external.svg");
    std::fs::write(
        &external,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#36c"><animate attributeName="width" from="10" to="40" dur="2s"/></rect><image href="https://example.invalid/a.png" width="10" height="10"/></svg>"##,
    )
    .unwrap();
    let message = refused(&docsvg(&[
        "motion",
        "read",
        external.to_str().unwrap(),
        "--start",
        "0",
        "--end",
        "1",
        "--fps",
        "1",
        "--output",
        &out_arg,
    ]));
    assert!(message.contains("external"), "{message}");
    assert!(!out.exists());

    // A still has no length to read.
    let still = dir(&folder, "still.svg");
    std::fs::write(
        &still,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4"/></svg>"##,
    )
    .unwrap();
    let message = refused(&docsvg(&[
        "motion",
        "read",
        still.to_str().unwrap(),
        "--start",
        "0",
        "--end",
        "1",
        "--fps",
        "1",
        "--output",
        &out_arg,
    ]));
    assert!(message.contains("neither moves nor plays"), "{message}");
}

#[test]
fn the_same_read_gives_the_same_bytes() {
    let folder = tempfile::tempdir().unwrap();
    let scene = "tests/fixtures/code-media-kite.svg";
    let args = [
        "--start", "0.5", "--end", "2", "--fps", "2", "--size", "160",
    ];
    read(scene, None, &dir(&folder, "a"), &args);
    read(scene, None, &dir(&folder, "b"), &args);
    let mut names: Vec<_> = std::fs::read_dir(dir(&folder, "a"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names.len(), 5, "{names:?}");
    for name in names {
        assert_eq!(
            std::fs::read(dir(&folder, "a").join(&name)).unwrap(),
            std::fs::read(dir(&folder, "b").join(&name)).unwrap(),
            "{name:?}"
        );
    }
    let record = std::fs::read_to_string(dir(&folder, "a").join("read.json")).unwrap();
    assert!(!record.contains("_at\""), "no time of day in a record");
}

#[test]
fn the_library_reads_a_request_without_writing() {
    let source = VideoSource::open(
        &std::fs::read(repository().join(motion("logo.svg"))).unwrap(),
        Some(&std::fs::read(repository().join(motion("logo.motion.json"))).unwrap()),
        None,
        &Limits::default(),
    )
    .unwrap();
    let request = ReadRequest {
        video_id: Some(source.source().video_id()),
        start_seconds: 0.0,
        end_seconds: 1.0,
        frames: Some(FrameRequest {
            fps: 2.0,
            size: Some(Size {
                width: Some(120),
                height: None,
            }),
            crop: None,
        }),
        audio: true,
    };
    let read = source
        .read(&request, &VideoLimits::default(), &Cancel::new())
        .unwrap();
    assert_eq!(read.frames.len(), 2);
    assert!(read.wav.is_none());
    let render = read.record.render.unwrap();
    assert_eq!((render.width, render.height), (120, 60));
    let cancel = Cancel::new();
    cancel.cancel();
    assert_eq!(
        source.read(&request, &VideoLimits::default(), &cancel),
        Err(MotionError::Cancelled)
    );
}

/// A running Responses bridge, asked one line at a time.
struct Bridge {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
}

impl Bridge {
    fn start(work: &Path, extra: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .args(["mcp", "--transport", "responses", "--library"])
            .arg(work.join("library"))
            .args(extra)
            .current_dir(work)
            .env_remove("OPENAI_API_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn ask(&mut self, request: &Value) -> Value {
        writeln!(self.stdin, "{request}").unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("not JSON: {line:?}"))
    }

    fn stop(self) {
        drop(self.stdin);
        assert!(self.child.wait_with_output().unwrap().status.success());
    }
}

#[test]
fn fake_video_read_calls_become_findings_that_a_new_revision_refuses() {
    let folder = tempfile::tempdir().unwrap();
    let work = folder.path();
    for name in ["logo.svg", "logo.motion.json"] {
        std::fs::copy(repository().join(motion(name)), work.join(name)).unwrap();
    }
    let mut bridge = Bridge::start(work, &["--send-images", "--call-log", "calls.jsonl"]);
    let video =
        bridge.ask(&json!({"op": "video", "path": "logo.svg", "motion_path": "logo.motion.json"}))
            ["video"]
            .clone();
    let id = video["video_id"].as_str().unwrap().to_owned();
    assert_eq!(video["duration_seconds"], 2.0);
    assert_eq!(video["has_audio"], false);

    // What a model asks for: the whole state at 2 fps, then a closer look
    // at the word bars fading in, then a video the bridge does not know.
    let calls = json!([
        {"type": "video_read_call", "id": "vr_1", "call_id": "call_1", "execution": "client",
         "video_id": id, "start_seconds": 0, "end_seconds": 2, "frames": {"fps": 2, "size": {"width": 120}}},
        {"type": "video_read_call", "id": "vr_2", "call_id": "call_2", "execution": "client",
         "arguments": json!({"video_id": id, "start_seconds": 0.5, "end_seconds": 1.0,
                             "frames": {"fps": 10, "size": [160, 80], "crop": {"x": 80, "y": 40, "width": 160, "height": 80}}}).to_string()},
        {"type": "video_read_call", "call_id": "call_3", "video_id": "someone-elses"},
    ]);
    let answer = bridge.ask(&json!({"op": "call", "items": calls}));
    assert_eq!(answer["ignored"], json!(["call_3"]));
    let outputs = answer["input"].as_array().unwrap();
    assert_eq!(outputs.len(), 2);
    for (output, frames) in outputs.iter().zip([4, 5]) {
        assert_eq!(output["type"], "video_read_call_output");
        assert_eq!(output["execution"], "client");
        assert_eq!(output["status"], "completed");
        let shown = output["output"]["frames"].as_array().unwrap();
        assert_eq!(shown.len(), frames);
        assert!(shown.iter().all(|frame| {
            frame["image_url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        }));
        assert!(output["output"].get("audio").is_none());
    }
    assert_eq!(answer["report"][0]["images_sent"], 4);
    let records: Vec<Value> = answer["video_records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["record"].clone())
        .collect();
    assert_eq!(records.len(), 2);
    assert_eq!(
        records[1]["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|frame| frame["timestamp_seconds"].as_f64().unwrap())
            .collect::<Vec<_>>(),
        [0.5, 0.6, 0.7, 0.8, 0.9]
    );
    // Each frame is sent with the second its record has.
    for (output, record) in outputs.iter().zip(&records) {
        let seconds = |frames: &Value| -> Vec<f64> {
            let frames = frames.as_array().unwrap().iter();
            frames
                .map(|frame| frame["timestamp_seconds"].as_f64().unwrap())
                .collect()
        };
        assert_eq!(
            seconds(&output["output"]["frames"]),
            seconds(&record["frames"])
        );
    }
    // The same call sent again is answered from the log, not run again.
    let again = bridge.ask(&json!({"op": "call", "items": [calls[0]]}));
    assert_eq!(again["report"][0]["status"], "replayed");
    assert_eq!(again["video_records"][0]["record"], records[0]);
    bridge.stop();

    for (n, record) in records.iter().enumerate() {
        std::fs::write(
            work.join(format!("read-{n}.json")),
            serde_json::to_vec_pretty(record).unwrap(),
        )
        .unwrap();
    }
    // What the model found, with its own seconds.
    let findings = json!({
        "schema": "document-svg/motion-video-findings", "schema_version": "1.0",
        "video_id": id, "revision": video["revision"],
        "origin": {"provider": "openai", "model": "gpt-6.3-astra", "run_id": "fake-run-1"},
        "findings": [
            {"id": "fade", "start_seconds": 0.6, "end_seconds": 0.8, "text": "The word bars appear before the mark has grown.", "label": "timing", "element_id": "word", "confidence": 0.7},
            {"id": "end", "start_seconds": 1.95, "end_seconds": 2.0, "text": "A jump at the very end."},
            {"id": "later", "start_seconds": 2.5, "end_seconds": 3.0, "text": "After the end."}
        ]
    });
    std::fs::write(work.join("findings.json"), findings.to_string()).unwrap();
    let run = |asset: &Path, recipe: &Path, extra: &[&str]| {
        let mut args: Vec<String> = vec![
            "motion".into(),
            "findings".into(),
            asset.display().to_string(),
            recipe.display().to_string(),
            "--findings".into(),
            work.join("findings.json").display().to_string(),
        ];
        for n in 0..records.len() {
            args.extend([
                "--read".into(),
                work.join(format!("read-{n}.json")).display().to_string(),
            ]);
        }
        args.extend(extra.iter().map(|s| s.to_string()));
        Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .args(&args)
            .env_remove("OPENAI_API_KEY")
            .output()
            .unwrap()
    };
    let saved = work.join("annotations.json");
    let output = run(
        &work.join("logo.svg"),
        &work.join("logo.motion.json"),
        &["--output", saved.to_str().unwrap()],
    );
    let answer: Value = serde_json::from_str(&ok(&output)).unwrap();
    let report = &answer["report"];
    assert_eq!(report["status"], "partial");
    assert_eq!(report["accepted"], json!(["fade"]));
    let dropped: Vec<(&str, &str)> = report["dropped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["id"].as_str().unwrap(), d["reason"].as_str().unwrap()))
        .collect();
    assert_eq!(dropped, [("end", "not_shown"), ("later", "outside_video")]);
    let set: Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
    assert_eq!(set["documentId"], id);
    assert_eq!(set["renditionId"], video["revision"]);
    let annotation = &set["annotations"][0];
    assert_eq!(annotation["origin"]["type"], "ai");
    assert_eq!(annotation["origin"]["model"], "gpt-6.3-astra");
    assert_eq!(annotation["review"]["status"], "needs_review");
    assert_eq!(
        annotation["target"]["selectors"],
        json!([{"type": "TimeRangeSelector", "start": 0.6, "end": 0.8}])
    );
    assert_eq!(
        annotation["body"]["value"]["frames_shown_seconds"],
        json!([0.6, 0.7])
    );
    assert_eq!(
        annotation["origin"]["evidence"].as_array().unwrap().len(),
        2
    );
    // The sidecar validates as an annotation set.
    let check = ok(&docsvg(&[
        "annotate",
        "validate",
        saved.to_str().unwrap(),
        "--json",
    ]));
    let check: Value = serde_json::from_str(&check).unwrap();
    assert_eq!(check["errors"], 0, "{check}");

    // The motion changes: the findings are of another revision and are not
    // applied, to a new file or to the sidecar.
    let changed = work.join("changed.motion.json");
    std::fs::write(
        &changed,
        std::fs::read_to_string(work.join("logo.motion.json"))
            .unwrap()
            .replace("\"fps\": 10", "\"fps\": 12"),
    )
    .unwrap();
    let other = work.join("other.json");
    let output = run(
        &work.join("logo.svg"),
        &changed,
        &["--output", other.to_str().unwrap()],
    );
    assert!(!output.status.success());
    let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(answer["report"]["status"], "stale");
    assert_eq!(answer["report"]["annotations"], Value::Null);
    assert!(!other.exists());
    let before = std::fs::read(&saved).unwrap();
    let output = run(
        &work.join("logo.svg"),
        &changed,
        &["--into", saved.to_str().unwrap()],
    );
    assert!(!output.status.success());
    assert_eq!(std::fs::read(&saved).unwrap(), before);
    // On the same revision the sidecar takes them, once per run.
    let output = run(
        &work.join("logo.svg"),
        &work.join("logo.motion.json"),
        &["--into", saved.to_str().unwrap()],
    );
    let answer: Value = serde_json::from_str(&ok(&output)).unwrap();
    assert_eq!(answer["merged"]["updated"], json!(["fade"]));
}

#[test]
fn a_bridge_answers_metadata_modalities_and_reads_it_cannot_give() {
    let folder = tempfile::tempdir().unwrap();
    let work = folder.path();
    let scene = "tests/fixtures/code-media-lighthouse.svg";
    std::fs::copy(repository().join(scene), work.join("beep.svg")).unwrap();
    let mut bridge = Bridge::start(work, &["--send-images", "--send-audio"]);
    let video = bridge.ask(&json!({"op": "video", "path": "beep.svg"}))["video"].clone();
    assert_eq!(video["has_audio"], true, "{video}");
    let id = &video["video_id"];
    let read = |call_id: &str, end: f64, modalities: Value| {
        json!({"type": "video_read_call", "call_id": call_id, "execution": "client", "video_id": id,
               "start_seconds": 0.25, "end_seconds": end, "modalities": modalities,
               "frames": {"fps": 4, "size": {"width": 64, "height": 64}}, "compression": 0.05})
    };
    let answer = bridge.ask(&json!({"op": "call", "items": [
        {"type": "video_metadata_call", "call_id": "meta", "execution": "client", "video_id": id},
        read("both", 0.75, json!(["frames", "audio"])),
        read("sound", 0.75, json!(["audio"])),
        read("late", 1e6, json!(["frames"])),
    ]}));
    let input = answer["input"].as_array().unwrap();
    assert_eq!(input[0]["type"], "video_metadata_call_output");
    assert_eq!(
        input[0]["output"],
        json!({"duration_seconds": video["duration_seconds"], "width": video["width"],
               "height": video["height"], "source_fps": video["source_fps"], "has_audio": true})
    );
    let both = &input[1]["output"];
    assert_eq!(both["frames"].as_array().unwrap().len(), 2);
    assert_eq!(both["audio"]["start_seconds"], 0.25);
    assert!(
        both["audio"]["audio_url"]
            .as_str()
            .unwrap()
            .starts_with("data:audio/wav;base64,")
    );
    assert_eq!(answer["report"][1]["audio_sent"], 1);
    assert!(input[2]["output"].get("frames").is_none());
    assert!(input[2]["output"]["audio"].is_object());
    // A read that cannot be answered is still completed, with the reason.
    assert_eq!(input[3]["status"], "completed");
    assert!(
        input[3]["output"]
            .as_str()
            .unwrap()
            .starts_with("docsvg tool error: ")
    );
    bridge.stop();

    let mut quiet = Bridge::start(work, &[]);
    quiet.ask(&json!({"op": "video", "path": "beep.svg"}));
    let kept = quiet
        .ask(&json!({"op": "call", "items": [read("both", 0.75, json!(["frames", "audio"]))]}));
    let said = kept["input"][0]["output"].as_str().unwrap();
    assert!(said.contains("--send-images"), "{said}");
    assert_eq!(kept["report"][0]["kept_back"], 3);
    assert!(kept["video_records"][0]["record"]["frames"].is_array());
    quiet.stop();
}
