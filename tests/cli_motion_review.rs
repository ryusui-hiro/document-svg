//! CLI acceptance for read-only, revision-bound timed review.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Files {
    dir: tempfile::TempDir,
    asset: PathBuf,
    motion: PathBuf,
    index: PathBuf,
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}
fn cli() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_docsvg"));
    c.arg("motion");
    c
}
fn report(out: Output, code: i32) -> Value {
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"))
}

impl Files {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/motion");
        let asset = dir.path().join("caption.svg");
        let motion = dir.path().join("caption.motion.json");
        std::fs::copy(source.join("caption.svg"), &asset).unwrap();
        std::fs::copy(source.join("caption.motion.json"), &motion).unwrap();
        let index = dir.path().join("frames/frames.index.json");
        let made = cli()
            .arg("frames")
            .arg(&asset)
            .arg(&motion)
            .args([
                "--state",
                "in",
                "--speed",
                "2",
                "--at",
                "0.4001,0.4002,0.05,0.4001",
                "--index",
                "--output",
            ])
            .arg(index.parent().unwrap())
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        Self {
            dir,
            asset,
            motion,
            index,
        }
    }
    fn review(&self) -> Command {
        let mut c = cli();
        c.arg("review")
            .arg(&self.asset)
            .arg(&self.motion)
            .arg(&self.index);
        c
    }
    fn sidecar(&self) -> Value {
        let mut r = report(self.review().arg("--template").output().unwrap(), 0);
        assert_eq!(r["observations"], json!([]));
        r["observations"] = json!([{"start_seconds":0.4001,"end_seconds":0.4002,"element_id":"label","evidence":"字幕が枠に重なる","suggested_edit":"<script>not an operation</script>","review_state":"pending"}]);
        r
    }
    fn run(&self, r: &Value) -> Output {
        let path = self.dir.path().join("review.json");
        let bytes = serde_json::to_vec_pretty(r).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let result = self.review().arg(&path).output().unwrap();
        assert_eq!(read(&path), bytes);
        result
    }
}

#[test]
fn exact_half_open_matching_retains_order_repeats_and_unmodified_prose() {
    let f = Files::new();
    let mut s = f.sidecar();
    let originals = [&f.asset, &f.motion, &f.index].map(|p| read(p));
    let mut second = s["observations"][0].clone();
    second["element_id"] = json!("name");
    second["start_seconds"] = json!(0.4002);
    second["end_seconds"] = json!(0.5);
    s["observations"].as_array_mut().unwrap().push(second);
    let answer = report(f.run(&s), 0);
    assert_eq!(answer["status"], "matched");
    let a = &answer["results"][0];
    assert_eq!(a["observation"], s["observations"][0]);
    assert_eq!(a["sequences"], json!([1, 4]));
    assert_eq!(a["tracked_in_state"], true);
    assert_eq!(answer["results"][1]["sequences"], json!([2]));
    assert_eq!(answer["results"][1]["tracked_in_state"], false);
    assert_eq!(originals, [&f.asset, &f.motion, &f.index].map(|p| read(p)));
}

#[test]
fn no_id_no_sample_wrong_id_or_defs_do_not_resolve_even_if_marked_accepted() {
    let f = Files::new();
    let mut s = f.sidecar();
    let mut o = s["observations"][0].clone();
    o["review_state"] = json!("accepted");
    let list = s["observations"].as_array_mut().unwrap();
    for id in [
        Value::Null,
        json!("Label"),
        json!("label-window"),
        json!("label"),
    ] {
        o["element_id"] = id;
        list.push(o.clone());
    }
    list[4]["start_seconds"] = json!(0.40015);
    let a = report(f.run(&s), 1);
    assert_eq!(a["status"], "unresolved");
    assert_eq!(a["results"][0]["status"], "matched");
    for (i, reason) in [
        "no_element_id",
        "unknown_id",
        "unsupported_element",
        "no_sample",
    ]
    .iter()
    .enumerate()
    {
        let item = &a["results"][i + 1];
        assert_eq!(item["status"], "unresolved");
        assert_eq!(item["reason"], *reason);
        assert!(item.get("sequences").is_none());
    }
}

#[test]
fn stale_bytes_or_a_different_source_digest_return_no_links() {
    let f = Files::new();
    let mut s = f.sidecar();
    for p in [&f.index, &f.asset, &f.motion] {
        let bytes = read(p);
        let mut changed = bytes.clone();
        changed.push(b' ');
        std::fs::write(p, changed).unwrap();
        let a = report(f.run(&s), 1);
        assert_eq!(a["status"], "stale");
        assert_eq!(a["results"], json!([]));
        std::fs::write(p, bytes).unwrap();
    }
    s["source"]["motion_sha256"] = json!("0".repeat(64));
    assert_eq!(report(f.run(&s), 1)["status"], "stale");
}

#[test]
fn reject_non_sample_time_bases_bad_intervals_empty_evidence_and_commands() {
    let f = Files::new();
    let s = f.sidecar();
    for (path, value) in [
        ("/time_basis", json!("video_pts")),
        ("/observations/0/start_seconds", json!(-1)),
        ("/observations/0/end_seconds", json!(0.4001)),
        ("/observations/0/evidence", json!("  ")),
        (
            "/observations/0/suggested_edit",
            json!({"run":"not a patch"}),
        ),
        ("/observations/0/review_state", json!("execute")),
    ] {
        let mut bad = s.clone();
        *bad.pointer_mut(path).unwrap() = value;
        let out = f.run(&bad);
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    }
    assert!(!f.review().output().unwrap().status.success());
}

#[test]
fn changed_render_same_source_is_stale_and_duplicate_svg_ids_are_unresolved() {
    let mut f = Files::new();
    let s = f.sidecar();
    for variant in ["replacement", "duplicate", "padded"] {
        if variant == "duplicate" {
            let svg = std::fs::read_to_string(&f.asset)
                .unwrap()
                .replace("id=\"role\"", "id=\"name\"");
            std::fs::write(&f.asset, svg).unwrap();
        }
        if variant == "padded" {
            let svg = std::fs::read_to_string(&f.asset)
                .unwrap()
                .replace(r#"id="name""#, r#"id=" name ""#);
            std::fs::write(&f.asset, svg).unwrap();
        }
        let out = f.dir.path().join(variant);
        let made = cli()
            .arg("frames")
            .arg(&f.asset)
            .arg(&f.motion)
            .args([
                "--at", "0.4001", "--state", "in", "--width", "256", "--index", "--output",
            ])
            .arg(&out)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        f.index = out.join("frames.index.json");
        if variant == "replacement" {
            let a = report(f.run(&s), 1);
            assert_eq!(a["status"], "stale");
            assert_eq!(a["reasons"], json!(["index_changed"]));
        } else {
            let mut r = f.sidecar();
            r["observations"][0]["element_id"] = json!("name");
            assert_eq!(
                report(f.run(&r), 1)["results"][0]["reason"],
                if variant == "duplicate" {
                    "ambiguous_id"
                } else {
                    "unknown_id"
                }
            );
        }
    }
}

#[test]
fn template_rejects_invalid_sequences_and_never_follows_frame_paths() {
    let f = Files::new();
    let mut idx: Value = serde_json::from_slice(&read(&f.index)).unwrap();
    idx["frames"][0]["png"] = json!("frame-0001-9.999s.png");
    std::fs::write(&f.index, serde_json::to_vec(&idx).unwrap()).unwrap();
    let r = f.sidecar();
    assert_eq!(
        report(f.run(&r), 0)["results"][0]["sequences"],
        json!([1, 4])
    );
    idx["frames"][0]["png"] = json!("../not-a-file.png");
    std::fs::write(&f.index, serde_json::to_vec(&idx).unwrap()).unwrap();
    assert!(
        !f.review()
            .arg("--template")
            .output()
            .unwrap()
            .status
            .success()
    );
    idx["frames"][0]["png"] = json!("frame-0001-0.400s.png");
    idx["frames"][1]["sequence"] = json!(1);
    std::fs::write(&f.index, serde_json::to_vec(&idx).unwrap()).unwrap();
    let out = f.review().arg("--template").output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
}
