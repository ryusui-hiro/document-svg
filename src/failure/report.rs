//! The report for people: over the drawing, as annotations and as text.

use std::fmt::Write;

use serde::Serialize;
use serde_json::json;

use super::compare::{Places, Sample};
use super::examine::Setting;
use super::model::{Outcome, Report, Tested};
use super::recording::Recording;
use crate::counterexample::{Pen, Prepared, insert, number};
use crate::sdk::annotation::{
    Annotation, AnnotationSet, Body, EvidenceRef, Origin, OriginType, Review, ReviewStatus, Target,
    merge_candidates,
};
use crate::sdk::geometry::apply;
use crate::sdk::selector::Selector;
use crate::simtest::{YAxis, evaluate, overlay as simtest_overlay};
use crate::xml_escape::single_line as escape;

/// The id of the group the runs are drawn in.
const GROUP: &str = "docsvg-failure";
/// Colours that stay apart on the drawing, one per reproduced hypothesis.
const COLOURS: [&str; 6] = [
    "#cf222e", "#8250df", "#bc4c00", "#1b7c83", "#bf3989", "#4d2d00",
];

pub(super) fn pretty(value: &impl Serialize) -> Vec<u8> {
    let mut bytes = serde_json::to_vec_pretty(value).unwrap_or_default();
    bytes.push(b'\n');
    bytes
}

/// The drawing with the recorded path and the path of every reproducing
/// case, and what became of each hypothesis.
pub(super) fn overlay(
    prepared: &Prepared,
    drawing: &[u8],
    report: &Report,
    runs: &[(String, Vec<Sample>)],
    places: Option<&Places>,
    recording: &Recording,
) -> crate::Result<String> {
    // An empty trace judges nothing: the conditions stay grey.
    let mut plain = evaluate(&prepared.base, "");
    plain.assertions.clear();
    plain.events.clear();
    let drawn = simtest_overlay(&prepared.base, &plain, None, drawing)?;
    let pen = Pen::new(&drawn, &prepared.base)?;
    let mut group = format!(
        "  <g id=\"{GROUP}\" fill=\"none\" stroke-width=\"{}\" font-family=\"sans-serif\" font-size=\"{}\">\n",
        number(pen.stroke),
        number(pen.font * 0.6)
    );
    let path = |points: &[[f64; 2]]| {
        points
            .iter()
            .map(|p| pen.pair(*p))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut lines: Vec<(String, String)> = Vec::new();
    let recorded: Vec<[f64; 2]> = places
        .map(|places| {
            recording
                .frames
                .iter()
                .filter_map(|frame| places.place(frame.pose.as_ref()?))
                .collect()
        })
        .unwrap_or_default();
    if let Some(last) = recorded.last() {
        let [x, y] = pen.user(*last);
        let _ = writeln!(
            group,
            "    <g data-path=\"recorded\" stroke=\"#1f2328\" stroke-dasharray=\"{} {}\"><polyline points=\"{}\"/><circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"#1f2328\"/></g>",
            number(pen.stroke * 3.0),
            number(pen.stroke * 2.0),
            path(&recorded),
            number(x),
            number(y),
            number(pen.stroke * 2.0)
        );
        lines.push(("#1f2328".into(), "recorded positions".into()));
    }
    for (index, (id, samples)) in runs.iter().enumerate() {
        let colour = COLOURS[index % COLOURS.len()];
        let points: Vec<[f64; 2]> = samples.iter().map(|s| [s.pose.x, s.pose.y]).collect();
        let Some(last) = points.last() else { continue };
        let [x, y] = pen.user(*last);
        let size = pen.stroke * 5.0;
        let _ = writeln!(
            group,
            "    <g data-path=\"simulated\" data-hypothesis=\"{}\" stroke=\"{colour}\"><polyline points=\"{}\"/><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"{colour}\" stroke=\"#ffffff\"/></g>",
            escape(id),
            path(&points),
            number(x - size / 2.0),
            number(y - size / 2.0),
            number(size),
            number(size)
        );
    }
    for tested in &report.hypotheses {
        let colour = runs
            .iter()
            .position(|(id, _)| *id == tested.id)
            .map_or("#57606a", |index| COLOURS[index % COLOURS.len()]);
        lines.push((
            colour.into(),
            format!("{} {}: {}", tested.id, words(tested.outcome), short(tested)),
        ));
    }
    for (index, (colour, line)) in lines.iter().enumerate() {
        let [x, y] = pen.text_line(0);
        let _ = writeln!(
            group,
            "    <text x=\"{}\" y=\"{}\" fill=\"{colour}\" stroke=\"#ffffff\" stroke-width=\"{}\" paint-order=\"stroke\">{}</text>",
            number(x),
            number(y - pen.font * 0.4 + index as f64 * pen.font * 0.75),
            number(pen.stroke),
            escape(line)
        );
    }
    group.push_str("  </g>\n");
    insert(&drawn, &group)
}

fn words(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Reproduced => "reproduced",
        Outcome::NotReproduced => "not reproduced",
        Outcome::Inexpressible => "inexpressible",
        Outcome::Untested => "untested",
    }
}

/// The variable and value of a hypothesis, or why it has none.
fn short(tested: &Tested) -> String {
    let unit = tested.variable.as_ref().map_or("", |v| v.unit.as_str());
    match (&tested.named, tested.case_value.or(tested.value)) {
        (Some(name), Some(value)) => format!("{name} = {} {unit}", number(value)),
        (Some(name), None) => name.clone(),
        (None, _) => "no variable for it".into(),
    }
}

/// The hypotheses on the drawing: on the condition a variable moves, or on
/// the whole page for one without a place.
pub(super) fn annotations(
    prepared: &Prepared,
    setting: &Setting,
    report: &Report,
) -> AnnotationSet {
    let mut set = AnnotationSet::new(setting.drawing);
    let Some(page) = setting.drawing.pages.first() else {
        return set;
    };
    let base = &prepared.base;
    let area = |tested: &Tested| -> Option<Selector> {
        let space = page.source_space.as_ref()?;
        let scale = base.frame.scale?;
        let parameter = setting
            .spec
            .parameter(tested.variable.as_ref()?.id.as_str())?;
        let geometry = base
            .condition(parameter.condition.as_deref()?)?
            .geometry
            .as_ref()?;
        let bounds = geometry.points().iter().fold(
            [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
            |[x0, y0, x1, y1], [x, y]| {
                let y = if base.frame.y_axis == YAxis::Up {
                    -y
                } else {
                    *y
                };
                let [x, y] = apply(space.to_page, [x / scale, y / scale]);
                [x0.min(x), y0.min(y), x1.max(x), y1.max(y)]
            },
        );
        let [x0, y0] = [
            bounds[0].clamp(0.0, page.width),
            bounds[1].clamp(0.0, page.height),
        ];
        let [x1, y1] = [
            bounds[2].clamp(0.0, page.width),
            bounds[3].clamp(0.0, page.height),
        ];
        (x1 > x0 && y1 > y0).then(|| Selector::rect(x0, y0, x1 - x0, y1 - y0))
    };
    let origin = &report.origin;
    let candidates = report
        .hypotheses
        .iter()
        .map(|tested| {
            let mut evidence: Vec<EvidenceRef> = tested
                .evidence
                .iter()
                .filter(|one| one.status == "found")
                .map(|one| {
                    let what = match (one.frame_seconds, &one.trace_id) {
                        (Some(seconds), _) => format!(
                            "frame at {seconds} s of {} ({})",
                            report.recording.video_id,
                            one.frame.as_deref().unwrap_or("-")
                        ),
                        (None, id) => {
                            format!("firmware trace {}", id.as_deref().unwrap_or("-"))
                        }
                    };
                    EvidenceRef {
                        kind: "frame".into(),
                        note: Some(format!("{what}: {}", one.text)),
                        ..Default::default()
                    }
                })
                .collect();
            if let Some(dataset) = &tested.dataset {
                evidence.push(EvidenceRef {
                    kind: "simulation".into(),
                    note: Some(format!(
                        "{} on {}: {} ({dataset})",
                        words(tested.outcome),
                        report.adapter,
                        tested.message
                    )),
                    ..Default::default()
                });
            }
            Annotation {
                schema_version: crate::sdk::SCHEMA_VERSION.into(),
                id: format!("hypothesis-{}", tested.id),
                target: Target {
                    document_id: setting.drawing.document_id.clone(),
                    source_sha256: Some(setting.drawing.source_sha256.clone()),
                    rendition_id: Some(setting.drawing.rendition_id.clone()),
                    page_id: page.page_id.clone(),
                    selectors: vec![
                        area(tested)
                            .unwrap_or_else(|| Selector::rect(0.0, 0.0, page.width, page.height)),
                    ],
                },
                body: Body {
                    kind: "comment".into(),
                    label: Some("failure hypothesis".into()),
                    comment: Some(tested.text.clone()),
                    value: Some(json!({
                        "variable": tested.named,
                        "value": tested.value,
                        "unit": tested.variable.as_ref().map(|v| &v.unit),
                        "outcome": tested.outcome,
                    })),
                    taxonomy: None,
                },
                origin: Origin {
                    origin_type: OriginType::Ai,
                    author: None,
                    provider: origin.provider.clone(),
                    model: origin.model.clone(),
                    run_id: origin.run_id.clone(),
                    rerun_of: None,
                    prompt_version: origin.prompt_version.clone(),
                    confidence: tested.confidence,
                    evidence,
                },
                review: Review {
                    status: ReviewStatus::NeedsReview,
                    requires_review: true,
                    history: Vec::new(),
                },
                revision: 1,
                created: None,
                modified: None,
                conflicts_with: Vec::new(),
                reanchored: None,
            }
        })
        .collect();
    let at = set.revision;
    // Nothing else holds this set, so its revision cannot have moved on.
    let _ = merge_candidates(&mut set, candidates, at);
    set
}

/// A model's words on one line, with no markup of theirs.
fn plain(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(line.len());
    // A bare address would become a link.
    for c in line.replace("://", ":\u{200b}//").chars() {
        if c.is_ascii_punctuation() && !matches!(c, '.' | ',' | ';' | ':' | '\'' | '"' | '%' | '/')
        {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `report.md`.
pub(super) fn markdown(report: &Report, unit: &str) -> String {
    let mut out = String::from("# Failure hypotheses\n\n");
    let _ = writeln!(out, "> {}\n", report.meaning);
    let _ = writeln!(
        out,
        "- Failure at {} s of `{}`: {}",
        report.failure.at_seconds,
        report.recording.video_id,
        plain(&report.failure.text)
    );
    let _ = writeln!(
        out,
        "- Not met: {} (said by a {})",
        report
            .failure
            .expectations
            .iter()
            .map(|id| plain(id))
            .collect::<Vec<_>>()
            .join(", "),
        report.expectations_from
    );
    let _ = writeln!(
        out,
        "- Specification `{}`, run on {}\n",
        report.spec_id, report.adapter
    );
    out.push_str("![The runs over the drawing](overlay.svg)\n\n");
    out.push_str(
        "| Hypothesis | Outcome | Variable | Evidence found | Cases that fail it |\n|---|---|---|---|---|\n",
    );
    for tested in &report.hypotheses {
        let found = tested
            .evidence
            .iter()
            .filter(|one| one.status == "found")
            .count();
        let _ = writeln!(
            out,
            "| {} | {} | {} | {found} of {} | {} of {} |",
            plain(&tested.id),
            words(tested.outcome),
            plain(&short(tested)),
            tested.evidence.len(),
            tested.cases.reproducing,
            tested.cases.total
        );
    }
    for tested in &report.hypotheses {
        let _ = writeln!(
            out,
            "\n## {}: {}\n\n{}\n\n{}",
            plain(&tested.id),
            words(tested.outcome),
            plain(&tested.text),
            plain(&tested.message)
        );
        for threshold in &tested.thresholds {
            let _ = writeln!(
                out,
                "\n{} fails at {} {} and holds at {}.",
                plain(&threshold.expectation),
                threshold.fails_at,
                threshold.unit,
                threshold.holds_at
            );
        }
        if !tested.evidence.is_empty() {
            out.push_str("\nEvidence the model gave:\n\n");
        }
        for one in &tested.evidence {
            let what = match (one.frame_seconds, &one.trace_id) {
                (Some(seconds), _) => match &one.frame {
                    Some(frame) => format!("[{seconds} s]({frame})"),
                    None => format!("{seconds} s"),
                },
                (None, Some(id)) => format!("trace {}", plain(id)),
                (None, None) => "nothing cited".into(),
            };
            let _ = writeln!(
                out,
                "- {what} ({}): {}",
                one.status.replace('_', " "),
                plain(&one.text)
            );
        }
        if let Some(comparison) = &tested.comparison {
            let _ = writeln!(
                out,
                "\n[Recording and simulation side by side]({}), {} pair(s).{}",
                comparison.sheet,
                comparison.pairs.len(),
                match comparison.alignment.failure_difference_seconds {
                    Some(difference) => format!(
                        " The recorded failure comes {} s {} the simulated one.",
                        difference.abs(),
                        if difference < 0.0 { "before" } else { "after" }
                    ),
                    None => " The two failures are laid on each other, so a difference in timing does not show.".into(),
                }
            );
            if let Some(furthest) = comparison
                .pairs
                .iter()
                .filter_map(|pair| pair.distance)
                .max_by(f64::total_cmp)
            {
                let _ = writeln!(
                    out,
                    "\nThe two positions are at most {furthest} {unit} apart in these pairs."
                );
            }
        }
        if let Some(why) = &tested.comparison_missing {
            let _ = writeln!(out, "\nNot compared with the recording: {}.", plain(why));
        }
    }
    out
}
