//! The recordings of `tests/fixtures/live`, replayed through the docsvg
//! commands by `scripts/live-conformance/live.py`: no key and no network.
//! A recording whose fields changed fails with the names of the fields.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// `None` where Python or the kit is missing, as in the published crate.
fn kit(arguments: &[&str]) -> Option<Output> {
    let script = root().join("scripts/live-conformance/live.py");
    if !script.is_file() {
        eprintln!("{} is not here; skipped", script.display());
        return None;
    }
    match Command::new("python3")
        .arg("-B")
        .arg(script)
        .args(arguments)
        .env("DOCSVG", env!("CARGO_BIN_EXE_docsvg"))
        .env_remove("OPENAI_API_KEY")
        .output()
    {
        Ok(output) => Some(output),
        Err(error) => {
            eprintln!("python3 is not available ({error}); skipped");
            None
        }
    }
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn every_recording_goes_through_the_adapters() {
    let Some(output) = kit(&["replay"]) else {
        return;
    };
    let said = text(&output);
    assert!(output.status.success(), "{said}");
    for flow in [
        "tools",
        "motion",
        "deck",
        "remarks",
        "inspection",
        "answers",
        "goal",
        "strict",
    ] {
        assert!(
            said.contains(&format!("ok documented/{flow}.json")),
            "{said}"
        );
    }
}

#[test]
fn a_changed_answer_fails_with_the_name_of_the_field() {
    let folder = tempfile::tempdir().unwrap();
    let live = root().join("tests/fixtures/live");
    std::fs::copy(live.join("shapes.json"), folder.path().join("shapes.json")).unwrap();
    let recorded: PathBuf = folder.path().join("documented");
    std::fs::create_dir(&recorded).unwrap();
    let motion = std::fs::read_to_string(live.join("documented/motion.json")).unwrap();
    let changed = motion.replacen("\"start_seconds\": 0,", "\"start_ms\": 0,", 1);
    assert_ne!(motion, changed);
    std::fs::write(recorded.join("motion.json"), changed).unwrap();
    let Some(output) = kit(&["--folder", folder.path().to_str().unwrap(), "replay"]) else {
        return;
    };
    let said = text(&output);
    assert!(!output.status.success(), "{said}");
    assert!(
        said.contains("item video_read_call: new field start_ms (number)"),
        "{said}"
    );
    assert!(
        said.contains("item video_read_call: field start_seconds is gone"),
        "{said}"
    );
}
