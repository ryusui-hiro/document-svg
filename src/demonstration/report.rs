//! The report for people, and the seconds annotations carry.

use std::fmt::Write;

use serde::Serialize;

use super::model::{CheckedStep, Report, Setup, StepStatus};
use crate::failure::Recording;
use crate::sdk::annotation::{EvidenceRef, MEDIA_TIME_RANGE};

pub(super) fn pretty(value: &impl Serialize) -> Vec<u8> {
    let mut bytes = serde_json::to_vec_pretty(value).unwrap_or_default();
    bytes.push(b'\n');
    bytes
}

/// The seconds of a step, and the frame its sketch is on.
pub(super) fn seconds(recording: &Recording, step: &CheckedStep) -> Vec<EvidenceRef> {
    // Of a robot's recording the revision is not the hash of one file.
    let file = (recording.kind == "frames").then(|| recording.revision.clone());
    let mut evidence = vec![EvidenceRef {
        kind: MEDIA_TIME_RANGE.into(),
        media_sha256: file,
        start_seconds: Some(step.start_seconds),
        end_seconds: Some(step.end_seconds),
        note: Some(format!(
            "seconds of {} at revision {}",
            recording.video_id, recording.revision
        )),
        ..Default::default()
    }];
    if let Some(sketch) = &step.sketch {
        evidence.push(EvidenceRef {
            kind: "frame".into(),
            note: Some(format!(
                "frame at {} s, sha256 {}",
                sketch.frame_seconds, sketch.frame_sha256
            )),
            ..Default::default()
        });
    }
    evidence
}

/// One line of text that Markdown takes as text.
fn text(words: &str) -> String {
    let mut out = String::new();
    for c in words
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
    {
        if "\\`*_[]<>|#!&~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

pub(super) fn markdown(setup: &Setup, report: &Report) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# {}: draft from a demonstration\n",
        text(&setup.title)
    );
    let _ = writeln!(
        out,
        "{} drafted, {} unconfirmed, {} unmapped, {} rejected. Nobody has reviewed this.\n",
        report.count(StepStatus::Drafted),
        report.count(StepStatus::Unconfirmed),
        report.count(StepStatus::Unmapped),
        report.count(StepStatus::Rejected)
    );
    let _ = writeln!(out, "| Step | Seconds | Action | Status | Waits for |");
    let _ = writeln!(out, "|---|---|---|---|---|");
    for step in &report.steps {
        let target = [&step.object, &step.destination]
            .into_iter()
            .flatten()
            .map(|id| text(id))
            .collect::<Vec<_>>()
            .join(" → ");
        let _ = writeln!(
            out,
            "| {} | {}–{} | {} {target} | {} | {} |",
            text(&step.id),
            step.start_seconds,
            step.end_seconds,
            step.action.map_or("none", |action| action.name()),
            step.status.name(),
            step.holds
                .iter()
                .map(|h| text(h))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    for step in &report.steps {
        let _ = writeln!(out, "\n## {}\n\n{}\n", text(&step.id), text(&step.text));
        for reason in &step.reasons {
            let _ = writeln!(
                out,
                "- {} ({}): {}",
                reason.status.name(),
                text(&reason.code),
                text(&reason.message)
            );
        }
        for ground in &step.grounds {
            let _ = writeln!(
                out,
                "- {}: “{}” is {}",
                text(&ground.document),
                text(&ground.quote),
                text(&ground.status)
            );
        }
        if let Some(sketch) = &step.sketch {
            let _ = writeln!(out, "\n![Sketch of {}]({})", text(&step.id), sketch.overlay);
        }
    }
    let _ = writeln!(out, "\n## Card\n");
    let _ = writeln!(out, "- {}", text(&report.card.status));
    for problem in &report.card.problems {
        let _ = writeln!(out, "- {}", text(problem));
    }
    let _ = writeln!(out, "\n## Notes\n");
    for note in &report.notes {
        let _ = writeln!(out, "- {}", text(note));
    }
    out
}
