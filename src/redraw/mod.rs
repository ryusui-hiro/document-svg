//! Drawing again only what a pen machine left out, judged by a photograph.
//!
//! [`lines`] takes the layers a pen can draw out of a layered picture; the
//! rest is named, not guessed. `docsvg work` plans and writes the G-code. When
//! the sheet was photographed, [`rectify`] lays the photograph over the plan
//! by measured marks, a model the caller runs compares the two
//! ([`context`]), and [`judge`] looks at the photograph's own pixels along
//! every planned line: a claim counts only when they bear it out. The result
//! is a [`WorkRun`] in which everything else is done, so that
//! `docsvg work gcode --run` writes the missing lines alone.
//!
//! No model is called and no machine is moved.

mod photo;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use photo::{Mark, Photo, Rectified, rectify};

use crate::layered::{DrawnAs, Layer, LayerKind, LayeredAsset, Limits, compose};
use crate::motion::video::FindingsOrigin;
use crate::work_ir::{
    MotionRecipe, Operation, OperationKind, SourceRef, WorkProgress, WorkRun, WorkStatus,
};
use crate::{Error, Result};

pub const PHOTO_SCHEMA: &str = "document-svg/redraw-photo";
pub const ANSWER_SCHEMA: &str = "document-svg/redraw-answer";
pub const REPORT_SCHEMA: &str = "document-svg/redraw-report";
/// The version of all of them.
pub const SCHEMA_VERSION: &str = "1.0";

pub const PHOTO_JSON_SCHEMA: &str = include_str!("../../schemas/redraw-photo-1.0.schema.json");
/// The JSON Schema of [`Answer`], usable for structured outputs.
pub const ANSWER_JSON_SCHEMA: &str = include_str!("../../schemas/redraw-answer-1.0.schema.json");
pub const REPORT_JSON_SCHEMA: &str = include_str!("../../schemas/redraw-report-1.0.schema.json");

/// A line with less of its length drawn than this is missing.
const DRAWN: f64 = 0.5;
/// A line this much paler than most is faint.
const FAINT: f64 = 0.6;
/// Lines whose own length, away from the others, has fewer points than this
/// cannot be judged.
const FEW: usize = 8;

/// The fixed instructions, sent with [`context`].
pub const INSTRUCTIONS: &str = "Compare a photograph of a finished pen drawing with its plan. Both pictures have the same size and lie on each other: plan.png shows every line that should be there, photo.png what is on the paper. In lines, name by its element_id every planned line that is missing or broken in the photograph (missing), or clearly paler than the others (faint). In stray, give the box in pixels of every mark that no planned line explains. Do not report the paper, shadows, the marks at the corners, or lines a little off their place. Say in note what you see. An empty list is a good answer when the drawing is complete.";

fn invalid(why: impl Into<String>) -> Error {
    Error::InvalidInput(why.into())
}

// ------------------------------------------------------------------- lines

/// The layers of a picture a pen can draw.
#[derive(Clone, Debug)]
pub struct Lines {
    pub svg: String,
    pub drawn: Vec<String>,
    pub left_out: Vec<LeftOut>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct LeftOut {
    pub layer: String,
    pub reason: String,
}

/// Keeps the vector layers of `asset` and hides the rest.
///
/// # Errors
///
/// When the asset is not valid or has no such layer.
pub fn lines(asset: &LayeredAsset, limits: &Limits) -> Result<Lines> {
    let reports = compose(asset, limits)?.layers;
    let mut left_out = Vec::new();
    let mut drawn = Vec::new();
    for (parents, layer) in asset.document.walk() {
        if layer.kind == LayerKind::Group {
            continue;
        }
        let chain = parents
            .iter()
            .filter_map(|id| asset.document.layer(id))
            .chain(std::iter::once(layer));
        let cut = chain
            .clone()
            .any(|one: &Layer| one.clip.is_some() || one.mask.is_some());
        // A fragment may clip its own shapes.
        let cut = cut
            || layer
                .asset
                .as_ref()
                .and_then(|name| asset.assets.get(name))
                .is_some_and(|art| {
                    let text = String::from_utf8_lossy(&art.bytes);
                    layer.kind == LayerKind::Svg
                        && ["clip-path", "mask"].iter().any(|word| text.contains(word))
                });
        let report = reports.iter().find(|one| one.id == layer.id);
        let reason = match report {
            Some(one) if !one.visible => "it is hidden",
            Some(one) if one.drawn_as == DrawnAs::Text => {
                "it is text; turn it into outlines first if it has to be drawn"
            }
            Some(one) if one.drawn_as != DrawnAs::Vector => {
                "it is or holds a picture, which has no lines"
            }
            Some(_) if cut => "it is clipped or masked, and a pen would draw past the edge",
            Some(_) => {
                drawn.push(layer.id.clone());
                continue;
            }
            None => "it is not composed",
        };
        left_out.push(LeftOut {
            layer: layer.id.clone(),
            reason: reason.into(),
        });
    }
    if drawn.is_empty() {
        return Err(invalid("no layer of the picture has lines to draw"));
    }
    let mut kept = asset.clone();
    for one in &left_out {
        if let Some(layer) = kept.document.layer_mut(&one.layer) {
            layer.visible = false;
        }
    }
    Ok(Lines {
        svg: compose(&kept, limits)?.svg,
        drawn,
        left_out,
    })
}

// ----------------------------------------------------------------- answers

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Flaw {
    /// Not there, or broken.
    Missing,
    /// There, and much paler than the others.
    Faint,
}

/// What a model sees in the photograph.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub schema: String,
    pub schema_version: String,
    pub plan_id: String,
    pub photo_sha256: String,
    #[serde(default)]
    pub origin: FindingsOrigin,
    pub lines: Vec<LineClaim>,
    pub stray: Vec<StrayClaim>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LineClaim {
    pub element_id: String,
    pub flaw: Flaw,
    pub note: String,
}

/// A mark no planned line explains.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StrayClaim {
    /// Left, top, width, height in the rectified photograph.
    pub bbox_pixels: [f64; 4],
    pub note: String,
}

// ------------------------------------------------------------------ report

/// `redraw.json`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub schema: String,
    pub schema_version: String,
    pub plan_id: String,
    /// Of the photograph as taken.
    pub photo_sha256: String,
    pub origin: FindingsOrigin,
    /// The run `docsvg work gcode --run` goes on with.
    pub run_id: String,
    /// How far the marks are from where the fit puts them, in photo pixels.
    pub mark_residual: f64,
    /// Operations drawn again.
    pub redraw: Vec<String>,
    pub claims: Vec<JudgedClaim>,
    pub stray: Vec<JudgedStray>,
    /// Lines whose pixels are missing and the model did not name. A person
    /// decides; they are not drawn again.
    pub not_claimed: Vec<Measured>,
    /// Lines the photograph cannot tell about.
    pub cannot_tell: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    /// The photograph's pixels bear it out.
    Supported,
    /// They speak against it.
    Refuted,
    /// They cannot tell.
    CannotTell,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct JudgedClaim {
    pub element_id: String,
    pub flaw: Flaw,
    pub note: String,
    pub standing: Standing,
    /// Each line of the element.
    pub measured: Vec<Measured>,
    /// What a firmware trace of the run says about the element, when given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct JudgedStray {
    pub bbox_pixels: [f64; 4],
    pub note: String,
    pub standing: Standing,
}

/// The photograph along one planned line.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Measured {
    pub operation_id: String,
    pub element_id: String,
    /// Points looked at: on the photograph and away from other lines.
    pub points: usize,
    /// The part of them with ink, 0 to 1; null when there are too few or
    /// some of the line is not on the photograph.
    pub drawn: Option<f64>,
    /// How much the ink stands out from the paper, 0 to 1.
    pub contrast: Option<f64>,
}

impl Measured {
    fn missing(&self) -> bool {
        self.drawn.is_some_and(|drawn| drawn < DRAWN)
    }
}

/// The name of an operation's element in contexts and answers.
fn element_of(source: &SourceRef) -> String {
    source
        .element_id
        .clone()
        .or_else(|| source.svg_id.as_ref().map(|id| format!("#{id}")))
        .unwrap_or_else(|| format!("{}-{}", source.tag, source.ordinal))
}

fn traces(plan: &MotionRecipe) -> impl Iterator<Item = (&Operation, String)> {
    plan.operations
        .iter()
        .filter(|op| op.kind == OperationKind::TracePath)
        .filter_map(|op| Some((op, element_of(op.source.as_ref()?))))
}

/// The JSON a model gets beside plan.png and photo.png.
#[must_use]
pub fn context(plan: &MotionRecipe, photo: &Rectified) -> Value {
    let mut elements: BTreeMap<String, (Option<String>, [f64; 4])> = BTreeMap::new();
    for (op, id) in traces(plan) {
        let entry = elements.entry(id).or_insert_with(|| {
            (
                op.source.as_ref().and_then(|source| source.svg_id.clone()),
                [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
            )
        });
        for point in photo.path(op) {
            let [l, t, r, b] = entry.1;
            entry.1 = [
                l.min(point[0]),
                t.min(point[1]),
                r.max(point[0]),
                b.max(point[1]),
            ];
        }
    }
    let mut schema: Value = serde_json::from_str(ANSWER_JSON_SCHEMA).unwrap_or_default();
    let properties = &mut schema["properties"];
    properties["plan_id"]["const"] = json!(plan.plan_id);
    properties["photo_sha256"]["const"] = json!(photo.photo_sha256);
    properties["lines"]["items"]["properties"]["element_id"]["enum"] =
        json!(elements.keys().collect::<Vec<_>>());
    json!({
        "schema": "document-svg/redraw-context",
        "schema_version": SCHEMA_VERSION,
        "instructions": INSTRUCTIONS,
        "plan_id": plan.plan_id,
        "pictures": {
            "plan": "plan.png",
            "photo": "photo.png",
            "width": photo.image.width(),
            "height": photo.image.height(),
        },
        "elements": elements.iter().map(|(id, (svg_id, [l, t, r, b]))| json!({
            "element_id": id,
            "svg_id": svg_id,
            "bbox_pixels": ([*l, *t, r - l, b - t].map(|v| (v * 10.0).round() / 10.0)),
        })).collect::<Vec<_>>(),
        "answer_schema": schema,
    })
}

/// Checks each claim of `answer` against the photograph and makes the run
/// that draws the supported ones again. `previous` is the run that drew the
/// sheet; without it the whole plan is taken as drawn once.
///
/// # Errors
///
/// When the answer or the run is about something else, or an operation of
/// the run is unsettled.
pub fn judge(
    plan: &MotionRecipe,
    photo: &Rectified,
    answer: &Answer,
    previous: Option<&WorkRun>,
) -> Result<(Report, WorkRun)> {
    if (answer.schema.as_str(), answer.schema_version.as_str()) != (ANSWER_SCHEMA, SCHEMA_VERSION) {
        return Err(invalid(format!(
            "the answer is not {ANSWER_SCHEMA} {SCHEMA_VERSION}"
        )));
    }
    if answer.plan_id != plan.plan_id {
        return Err(invalid("the answer is about another plan"));
    }
    if answer.photo_sha256 != photo.photo_sha256 {
        return Err(invalid("the answer is about another photograph"));
    }
    if let Some(run) = previous {
        if run.plan_id != plan.plan_id {
            return Err(invalid("the run is of another plan"));
        }
        if let Some(open) = run
            .operations
            .iter()
            .find(|op| !matches!(op.status, WorkStatus::Completed | WorkStatus::Pending))
        {
            return Err(invalid(format!(
                "whether {} was carried out is not settled; use docsvg work reconcile first",
                open.operation_id
            )));
        }
    }
    // Lines the machine never got to are not flaws.
    let waiting = |id: &str| {
        previous
            .and_then(|run| run.record(id))
            .is_some_and(|record| record.status == WorkStatus::Pending)
    };
    let measured: Vec<Measured> = photo
        .measure(plan)
        .into_iter()
        .filter(|one| !waiting(&one.operation_id))
        .collect();
    let usual = usual_contrast(&measured);
    let known: BTreeSet<String> = traces(plan).map(|(_, id)| id).collect();

    let mut redraw = BTreeSet::new();
    let mut claims = Vec::new();
    let mut seen = BTreeSet::new();
    for claim in &answer.lines {
        if !known.contains(&claim.element_id) {
            return Err(invalid(format!(
                "the plan has no element {:?}",
                claim.element_id
            )));
        }
        if !seen.insert(claim.element_id.as_str()) {
            return Err(invalid(format!("{:?} is named twice", claim.element_id)));
        }
        let mine: Vec<Measured> = measured
            .iter()
            .filter(|one| one.element_id == claim.element_id)
            .cloned()
            .collect();
        let flawed: Vec<&Measured> = mine
            .iter()
            .filter(|one| {
                one.missing()
                    || claim.flaw == Flaw::Faint
                        && usual.zip(one.contrast).is_some_and(|(u, c)| c < u * FAINT)
            })
            .collect();
        let standing = if !flawed.is_empty() {
            redraw.extend(flawed.iter().map(|one| one.operation_id.clone()));
            Standing::Supported
        } else if mine.is_empty()
            || mine.iter().any(|one| one.drawn.is_none())
            || claim.flaw == Flaw::Faint && usual.is_none()
        {
            Standing::CannotTell
        } else {
            Standing::Refuted
        };
        claims.push(JudgedClaim {
            element_id: claim.element_id.clone(),
            flaw: claim.flaw,
            note: claim.note.clone(),
            standing,
            measured: mine,
            trace: None,
        });
    }
    let stray = answer
        .stray
        .iter()
        .map(|claim| JudgedStray {
            bbox_pixels: claim.bbox_pixels,
            note: claim.note.clone(),
            standing: match photo.ink_apart(plan, claim.bbox_pixels) {
                Some(true) => Standing::Supported,
                Some(false) => Standing::Refuted,
                None => Standing::CannotTell,
            },
        })
        .collect();

    let run = redraw_run(plan, photo, answer, previous, &redraw);
    let mut notes = vec!["Lines are drawn again whole, over what is there of them.".to_owned()];
    if photo.marks == 4 {
        notes.push("With four marks the fit cannot show an error in them; measure a fifth.".into());
    }
    if previous.is_none() {
        notes.push("No run was given: the whole plan was taken as drawn.".into());
    }
    let report = Report {
        schema: REPORT_SCHEMA.into(),
        schema_version: SCHEMA_VERSION.into(),
        plan_id: plan.plan_id.clone(),
        photo_sha256: photo.photo_sha256.clone(),
        origin: answer.origin.clone(),
        run_id: run.run_id.clone(),
        mark_residual: photo.residual,
        redraw: redraw.iter().cloned().collect(),
        not_claimed: measured
            .iter()
            .filter(|one| one.missing() && !redraw.contains(&one.operation_id))
            .cloned()
            .collect(),
        cannot_tell: measured
            .iter()
            .filter(|one| one.drawn.is_none())
            .map(|one| one.operation_id.clone())
            .collect(),
        claims,
        stray,
        notes,
    };
    Ok((report, run))
}

/// The middle contrast of the drawn lines, of three at least.
fn usual_contrast(measured: &[Measured]) -> Option<f64> {
    let mut all: Vec<f64> = measured
        .iter()
        .filter(|one| !one.missing())
        .filter_map(|one| one.contrast)
        .collect();
    all.sort_by(f64::total_cmp);
    (all.len() >= 3).then(|| all[all.len() / 2])
}

/// A run in which only `redraw`, what was never drawn, and the photographs
/// are left to do.
fn redraw_run(
    plan: &MotionRecipe,
    photo: &Rectified,
    answer: &Answer,
    previous: Option<&WorkRun>,
    redraw: &BTreeSet<String>,
) -> WorkRun {
    let answered = serde_json::to_string(answer).unwrap_or_default();
    let mut run = crate::work_ir::new_run(
        plan,
        "gcode",
        &crate::work_ir::ExecuteOptions {
            run_id: Some(format!(
                "run-{}",
                &crate::digest::sha256_hex(
                    [
                        plan.plan_id.as_str(),
                        photo.photo_sha256.as_str(),
                        answered.as_str(),
                        previous.map_or("", |run| run.run_id.as_str()),
                    ]
                    .join("\u{1f}")
                    .as_bytes()
                )[..12]
            )),
            parent_run_id: previous.map(|run| run.run_id.clone()),
            ..Default::default()
        },
    );
    let evidence = format!("photograph {}", photo.photo_sha256);
    let mut left = 0;
    for record in &mut run.operations {
        let before = previous.and_then(|run| run.record(&record.operation_id));
        if let Some(before) = before {
            record.attempts = before.attempts;
        }
        let waiting = before.is_some_and(|before| before.status == WorkStatus::Pending);
        if redraw.contains(&record.operation_id) {
            record.reason = Some(format!("drawn again: not on the {evidence}"));
            left += 1;
        } else if waiting && record.kind != OperationKind::CaptureAtPoint {
            left += 1;
        } else if record.kind != OperationKind::CaptureAtPoint {
            record.status = WorkStatus::Completed;
            record.completed_by = Some("observation".into());
            record.evidence = Some(evidence.clone());
        }
    }
    if left == 0 {
        // Nothing to draw, so nothing new to photograph.
        for record in &mut run.operations {
            record.status = WorkStatus::Completed;
            record.completed_by = Some("observation".into());
            record.evidence = Some(evidence.clone());
        }
    }
    run.progress = WorkProgress::default();
    run.recount();
    run
}
