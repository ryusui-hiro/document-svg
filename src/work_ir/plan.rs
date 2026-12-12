//! Planning: an SVG, a job and a machine profile in; a [`MotionRecipe`]
//! out, or the reasons none can be made.

use std::collections::BTreeMap;

use serde_json::json;

use super::document::WorkDocument;
use super::geometry::{self, Fit, distance, polyline_length};
use super::model::*;
use super::source::{P, Piece};
use super::{SCHEMA_VERSION, digest_of, round6, short_id};
use crate::fabrication::Unit;
use crate::ir::{Matrix, compose};
use crate::sdk::geometry::{apply, invert};
use crate::sdk::recipe::RunStatus;
use crate::sdk::recipe::definition::ConfirmationStatus;
use crate::sdk::recipe::run::{EngineInfo, Issue};

/// The kinematics planned for.
pub const KINEMATICS: &str = "cartesian-2axis";

/// Refusal codes a plan or a check can give, each the start of a reason.
pub const CODES: [&str; 20] = [
    "invalid_job",
    "invalid_profile",
    "unit_not_physical",
    "unit_mismatch",
    "untransformable",
    "calibration_missing",
    "calibration_mismatch",
    "calibration_residual",
    "stale_calibration",
    "stale_display",
    "stale_source",
    "machine_mismatch",
    "unsupported_kinematics",
    "unsupported_tool",
    "unsupported_element",
    "capture_target_missing",
    "out_of_range",
    "too_many_points",
    "empty_plan",
    "deprecated_job",
];

struct Refusals {
    reasons: Vec<String>,
    issues: Vec<Issue>,
    invalid: bool,
}

impl Refusals {
    fn refuse(&mut self, code: &str, path: &str, message: impl Into<String>) {
        let message = message.into();
        self.reasons.push(format!("{code}: {message}"));
        self.issues.push(Issue::error(code, path, message));
    }

    fn invalid(&mut self, code: &str, path: &str, message: impl Into<String>) {
        self.invalid = true;
        self.refuse(code, path, message);
    }

    fn any(&self) -> bool {
        !self.reasons.is_empty()
    }
}

fn finite(values: &[f64]) -> bool {
    values.iter().all(|value| value.is_finite())
}

fn physical(unit: &str) -> Option<Unit> {
    Unit::from_name(unit)
}

/// Checks the profile on its own: numbers, units, kinematics, tools.
pub(crate) fn check_profile(profile: &MachineProfile) -> Vec<Issue> {
    let mut issues = Vec::new();
    let mut error = |code: &str, path: &str, message: String| {
        issues.push(Issue::error(code, path, message));
    };
    if !profile.schema_version.starts_with("1.") {
        error(
            "invalid_profile",
            "$.schemaVersion",
            format!("schema version {} is not 1.x", profile.schema_version),
        );
    }
    if profile.kind != PROFILE_KIND {
        error(
            "invalid_profile",
            "$.kind",
            format!("kind is {}, not {PROFILE_KIND}", profile.kind),
        );
    }
    if physical(&profile.unit).is_none() {
        error(
            "unit_not_physical",
            "$.unit",
            format!(
                "the profile unit {:?} is not a machine length unit (mm, cm, m, in); document pt and screen px are never taken as one",
                profile.unit
            ),
        );
    }
    if profile.kinematics != KINEMATICS {
        error(
            "unsupported_kinematics",
            "$.kinematics",
            format!(
                "{:?} is not planned for; this version plans {KINEMATICS} only (robot arms need tool poses and the machine's own planner)",
                profile.kinematics
            ),
        );
    }
    for (name, axis) in [("x", &profile.axes.x), ("y", &profile.axes.y)] {
        if !finite(&[axis.min, axis.max, axis.max_speed, axis.max_acceleration])
            || axis.max <= axis.min
            || axis.max_speed <= 0.0
            || axis.max_acceleration <= 0.0
        {
            error(
                "invalid_profile",
                &format!("$.axes.{name}"),
                format!("axis {name} needs min < max and a positive speed and acceleration"),
            );
        }
    }
    for (index, tool) in profile.tools.iter().enumerate() {
        let path = format!("$.tools[{index}]");
        if !finite(&[tool.travel_speed, tool.settle_ms])
            || tool.travel_speed <= 0.0
            || tool.settle_ms < 0.0
        {
            error(
                "invalid_profile",
                &path,
                format!(
                    "tool {} needs a positive travel speed and settle time",
                    tool.tool_id
                ),
            );
        }
        if tool.kind == "pen" && !tool.draw_speed.is_some_and(|s| s.is_finite() && s > 0.0) {
            error(
                "invalid_profile",
                &format!("{path}.drawSpeed"),
                format!("pen {} needs a positive drawSpeed", tool.tool_id),
            );
        }
    }
    if let Some(calibration) = &profile.calibration {
        if calibration.unit != profile.unit {
            error(
                "unit_mismatch",
                "$.calibration.unit",
                format!(
                    "the calibration is in {} and the profile in {}; units are never converted implicitly",
                    calibration.unit, profile.unit
                ),
            );
        }
        if !matches!(
            calibration.machine_y_axis.as_deref(),
            None | Some("up" | "down")
        ) {
            error(
                "invalid_profile",
                "$.calibration.machineYAxis",
                "machineYAxis is up or down".into(),
            );
        }
        if !calibration.max_residual.is_finite() || calibration.max_residual < 0.0 {
            error(
                "invalid_profile",
                "$.calibration.maxResidual",
                "maxResidual must be zero or more".into(),
            );
        }
    }
    issues
}

/// Checks the job on its own.
pub(crate) fn check_job(job: &WorkJob) -> Vec<Issue> {
    let mut issues = Vec::new();
    let mut error = |code: &str, path: &str, message: String| {
        issues.push(Issue::error(code, path, message));
    };
    if !job.schema_version.starts_with("1.") {
        error(
            "invalid_job",
            "$.schemaVersion",
            format!("schema version {} is not 1.x", job.schema_version),
        );
    }
    if job.kind != JOB_KIND {
        error(
            "invalid_job",
            "$.kind",
            format!("kind is {}, not {JOB_KIND}", job.kind),
        );
    }
    if physical(&job.surface.unit).is_none() {
        error(
            "unit_not_physical",
            "$.surface.unit",
            format!(
                "the surface unit {:?} is not a physical length unit (mm, cm, m, in)",
                job.surface.unit
            ),
        );
    }
    if !finite(&[job.surface.width, job.surface.height])
        || job.surface.width <= 0.0
        || job.surface.height <= 0.0
    {
        error(
            "invalid_job",
            "$.surface",
            "the surface needs a positive width and height".into(),
        );
    }
    let flattening = &job.flattening;
    if !flattening.tolerance.is_finite() || flattening.tolerance <= 0.0 {
        error(
            "invalid_job",
            "$.flattening.tolerance",
            "the tolerance must be a positive length".into(),
        );
    }
    if flattening.max_points_per_operation < 2 || flattening.max_points < 2 {
        error(
            "invalid_job",
            "$.flattening",
            "point limits must be 2 or more".into(),
        );
    }
    match &job.placement {
        Placement::Declared { origin } => {
            if !finite(origin) {
                error(
                    "invalid_job",
                    "$.placement.origin",
                    "origin must be finite".into(),
                );
            }
        }
        Placement::Scale {
            units_per_user_unit,
            origin,
            rotation,
        } => {
            if !finite(&[*units_per_user_unit, *rotation, origin[0], origin[1]])
                || *units_per_user_unit <= 0.0
            {
                error(
                    "invalid_job",
                    "$.placement",
                    "a scale placement needs a positive unitsPerUserUnit and finite origin and rotation".into(),
                );
            }
        }
        Placement::Points { max_residual, .. } => {
            if !max_residual.is_finite() || *max_residual < 0.0 {
                error(
                    "invalid_job",
                    "$.placement.maxResidual",
                    "maxResidual must be zero or more".into(),
                );
            }
        }
    }
    if let Some(park) = job.park
        && !finite(&park)
    {
        error("invalid_job", "$.park", "park must be finite".into());
    }
    issues
}

/// The map from SVG user units to surface units the placement asks for.
fn placement_matrix(
    job: &WorkJob,
    document: &WorkDocument,
    refusals: &mut Refusals,
) -> Option<(Matrix, &'static str, Option<f64>)> {
    let surface_unit = physical(&job.surface.unit)?;
    match &job.placement {
        Placement::Declared { origin } => {
            let (declared, evidence) = document.svg.root.declared();
            let Some((mm_per_unit, _, view_origin)) = declared else {
                refusals.refuse(
                    "unit_not_physical",
                    "$.placement",
                    format!("placement \"declared\" needs a physical size: {evidence}"),
                );
                return None;
            };
            let factor = mm_per_unit / surface_unit.millimetres();
            Some((
                [
                    factor,
                    0.0,
                    0.0,
                    factor,
                    origin[0] - factor * view_origin[0],
                    origin[1] - factor * view_origin[1],
                ],
                "declared",
                None,
            ))
        }
        Placement::Scale {
            units_per_user_unit,
            origin,
            rotation,
        } => Some((
            geometry::scale_rotate(*units_per_user_unit, *rotation, *origin),
            "scale",
            None,
        )),
        Placement::Points {
            points,
            max_residual,
        } => {
            let pairs: Vec<(P, P)> = points.iter().map(|p| (p.document, p.surface)).collect();
            match geometry::fit(&pairs, false) {
                Ok(Fit {
                    matrix, residual, ..
                }) => {
                    if residual > *max_residual {
                        refusals.refuse(
                            "untransformable",
                            "$.placement.points",
                            format!(
                                "the placement points fit with a residual of {} {}, more than the {} allowed",
                                round6(residual),
                                job.surface.unit,
                                max_residual
                            ),
                        );
                        return None;
                    }
                    Some((matrix, "points", Some(round6(residual))))
                }
                Err(problem) => {
                    refusals.refuse(
                        "untransformable",
                        "$.placement.points",
                        format!("the placement cannot be fitted: {problem}"),
                    );
                    None
                }
            }
        }
    }
}

/// A trace or a capture before it gets its place in the work order.
struct Item {
    kind: OperationKind,
    source: SourceRef,
    draw_order: usize,
    points: Vec<P>,
    closed: bool,
    closure: Option<String>,
    flattening: Option<FlatteningRecord>,
    id: String,
}

impl Item {
    fn start(&self) -> P {
        self.points[0]
    }
    fn end(&self) -> P {
        *self.points.last().unwrap_or(&self.points[0])
    }
    fn reversible(&self) -> bool {
        self.kind == OperationKind::TracePath && !self.closed
    }
}

fn same_line(a: &[P], b: &[P], closed: bool, tolerance: f64) -> bool {
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let near = |p: P, q: P| distance(p, q) <= tolerance;
    let forward = a.iter().zip(b).all(|(p, q)| near(*p, *q));
    let backward = a.iter().zip(b.iter().rev()).all(|(p, q)| near(*p, *q));
    if forward || backward || !closed {
        return forward || backward;
    }
    // A closed ring may start anywhere: compare without the repeated end.
    let (ra, rb) = (&a[..a.len() - 1], &b[..b.len() - 1]);
    let n = ra.len();
    (0..n).filter(|&k| near(ra[0], rb[k])).any(|k| {
        (0..n).all(|i| near(ra[i], rb[(k + i) % n]))
            || (0..n).all(|i| near(ra[i], rb[(k + n - i) % n]))
    })
}

fn element_key(source: &SourceRef) -> String {
    source
        .element_id
        .clone()
        .or_else(|| source.svg_id.as_ref().map(|id| format!("#{id}")))
        .unwrap_or_else(|| format!("{}[{}]", source.tag, source.ordinal))
}

fn refers_to(reference: &str, source: &SourceRef) -> bool {
    match reference.strip_prefix('#') {
        Some(id) => source.svg_id.as_deref() == Some(id),
        None => source.element_id.as_deref() == Some(reference),
    }
}

fn condition_digest(op: &Operation) -> String {
    digest_of(&json!({
        "kind": op.kind,
        "surfaceId": op.surface_id,
        "tool": op.tool,
        "speed": op.speed,
        "path": op.path,
        "closed": op.closed,
        "reversed": op.reversed,
        "pre": op.pre,
        "post": op.post,
    }))
}

/// Plans `job` on `document` for the machine `profile`. A plan that cannot
/// be made safely comes back `blocked` (or `invalid`) with no operations
/// and the reasons; nothing is guessed.
#[must_use]
pub fn plan(document: &WorkDocument, job: &WorkJob, profile: &MachineProfile) -> MotionRecipe {
    let job_digest = digest_of(&serde_json::to_value(job).unwrap_or_default());
    let profile_digest = digest_of(&serde_json::to_value(profile).unwrap_or_default());
    let (_, unit_evidence) = document.svg.root.declared();
    let declared_unit = document.svg.root.declared().0.map(|(_, unit, _)| unit);
    let plan_id = format!(
        "plan-{}",
        short_id(&[
            &job_digest,
            &profile_digest,
            &document.manifest.source_sha256,
            &document.display_revision
        ])
    );
    let mut recipe = MotionRecipe {
        schema_version: SCHEMA_VERSION.into(),
        kind: PLAN_KIND.into(),
        plan_id,
        status: RunStatus::Planned,
        engine: EngineInfo::default(),
        job_id: job.job_id.clone(),
        job_digest,
        confirmation: job.confirmation.clone(),
        recipe: job.recipe.clone(),
        source: WorkSource {
            document_id: document.manifest.document_id.clone(),
            source_sha256: document.manifest.source_sha256.clone(),
            rendition_id: document.manifest.rendition_id.clone(),
            display_revision: document.display_revision.clone(),
            source_format: document.manifest.source_format.clone(),
            page_id: document.page_id().to_string(),
            unit_evidence,
            declared_unit,
        },
        machine: MachineRef {
            machine_id: profile.machine_id.clone(),
            revision: profile.revision,
            kinematics: profile.kinematics.clone(),
            profile_digest,
        },
        tools: Vec::new(),
        calibration: None,
        units: Units {
            length: profile.unit.clone(),
            speed: format!("{}/s", profile.unit),
            acceleration: format!("{}/s^2", profile.unit),
            time: "s".into(),
        },
        frames: None,
        flattening: job.flattening.clone(),
        ordering: None,
        operations: Vec::new(),
        skipped: Vec::new(),
        summary: PlanSummary::default(),
        reasons: Vec::new(),
        issues: Vec::new(),
    };
    let mut refusals = Refusals {
        reasons: Vec::new(),
        issues: Vec::new(),
        invalid: false,
    };
    for warning in &document.svg.warnings {
        recipe
            .issues
            .push(Issue::warning("element_id", "$.source", warning.clone()));
    }
    for issue in check_profile(profile).into_iter().chain(check_job(job)) {
        refusals.invalid(&issue.code, &issue.path, issue.message);
    }
    if job.confirmation.status == ConfirmationStatus::Deprecated {
        refusals.refuse("deprecated_job", "$.confirmation", "the job is deprecated");
    }
    if refusals.any() {
        return finish(recipe, refusals);
    }

    // Revisions the job was written against.
    if let Some(expect) = &job.expect {
        if let Some(machine) = &expect.machine_id
            && *machine != profile.machine_id
        {
            refusals.refuse(
                "machine_mismatch",
                "$.expect.machineId",
                format!(
                    "the job is for {machine}, the profile is {}",
                    profile.machine_id
                ),
            );
        }
        if let Some(expected) = &expect.calibration_revision {
            let current = profile.calibration.as_ref().map(|c| c.revision.as_str());
            if current != Some(expected.as_str()) {
                refusals.refuse(
                    "stale_calibration",
                    "$.expect.calibrationRevision",
                    format!(
                        "the job was written against calibration {expected}; the machine is at {}",
                        current.unwrap_or("none")
                    ),
                );
            }
        }
        if let Some(expected) = &expect.display_revision
            && *expected != document.display_revision
        {
            refusals.refuse(
                "stale_display",
                "$.expect.displayRevision",
                format!(
                    "the job was made on display {expected}; the drawing is now displayed as {}: element ids and positions may differ",
                    document.display_revision
                ),
            );
        }
        if let Some(expected) = &expect.source_sha256
            && *expected != document.manifest.source_sha256
        {
            refusals.refuse(
                "stale_source",
                "$.expect.sourceSha256",
                "the drawing changed since the job was made",
            );
        }
    }

    // Units: never converted implicitly.
    if job.surface.unit != profile.unit {
        refusals.refuse(
            "unit_mismatch",
            "$.surface.unit",
            format!(
                "the surface is in {} and the machine in {}; give both in the same unit",
                job.surface.unit, profile.unit
            ),
        );
    }

    // Tools.
    let pen = profile.tool(&job.tool_id);
    match pen {
        Some(tool) if tool.kind == "pen" => recipe.tools.push(ToolRef {
            tool_id: tool.tool_id.clone(),
            kind: tool.kind.clone(),
        }),
        Some(tool) => refusals.refuse(
            "unsupported_tool",
            "$.toolId",
            format!(
                "tool {} is a {:?}; traces need a pen",
                tool.tool_id, tool.kind
            ),
        ),
        None => refusals.refuse(
            "unsupported_tool",
            "$.toolId",
            format!("the machine has no tool {:?}", job.tool_id),
        ),
    }
    let camera = job
        .capture
        .as_ref()
        .and_then(|capture| match profile.tool(&capture.tool_id) {
            Some(tool) if tool.kind == "camera" => {
                recipe.tools.push(ToolRef {
                    tool_id: tool.tool_id.clone(),
                    kind: tool.kind.clone(),
                });
                Some(tool)
            }
            Some(tool) => {
                refusals.refuse(
                    "unsupported_tool",
                    "$.capture.toolId",
                    format!(
                        "tool {} is a {:?}; captures need a camera",
                        tool.tool_id, tool.kind
                    ),
                );
                None
            }
            None => {
                refusals.refuse(
                    "unsupported_tool",
                    "$.capture.toolId",
                    format!("the machine has no tool {:?}", capture.tool_id),
                );
                None
            }
        });

    // Elements that cannot be worked.
    let unsupported = &document.svg.unsupported;
    if !unsupported.is_empty() {
        match job.unsupported {
            UnsupportedPolicy::Refuse => {
                let listed: Vec<String> = unsupported
                    .iter()
                    .map(|item| format!("{} ({})", item.source.label(), item.message))
                    .collect();
                refusals.refuse(
                    "unsupported_element",
                    "$.unsupported",
                    format!(
                        "{} element(s) cannot be worked: {}; remove them or set \"unsupported\": \"skip\"",
                        unsupported.len(),
                        listed.join("; ")
                    ),
                );
            }
            UnsupportedPolicy::Skip => recipe.skipped.extend(unsupported.iter().cloned()),
        }
    }
    recipe.skipped.extend(document.svg.skipped.iter().cloned());

    // Frames.
    let Some(calibration) = &profile.calibration else {
        refusals.refuse(
            "calibration_missing",
            "$.calibration",
            "the machine profile has no calibration: the surface cannot be placed in machine coordinates",
        );
        return finish(recipe, refusals);
    };
    if calibration.surface_id != job.surface.surface_id {
        refusals.refuse(
            "calibration_mismatch",
            "$.calibration.surfaceId",
            format!(
                "the calibration was measured on surface {}, the job uses {}",
                calibration.surface_id, job.surface.surface_id
            ),
        );
    }
    let calibration_fit = {
        let pairs: Vec<(P, P)> = calibration
            .points
            .iter()
            .map(|p| (p.surface, p.machine))
            .collect();
        // A surface is y-down; two points cannot tell whether the
        // machine's y turns the other way, so the profile says.
        let mirrored = calibration.machine_y_axis.as_deref() != Some("down");
        match geometry::fit(&pairs, mirrored) {
            Ok(fit) if fit.residual <= calibration.max_residual => Some(fit),
            Ok(fit) => {
                refusals.refuse(
                    "calibration_residual",
                    "$.calibration.points",
                    format!(
                        "the calibration points fit with a residual of {} {}, more than the {} allowed: measure again",
                        round6(fit.residual),
                        profile.unit,
                        calibration.max_residual
                    ),
                );
                None
            }
            Err(problem) => {
                refusals.refuse(
                    "untransformable",
                    "$.calibration.points",
                    format!("the calibration cannot be fitted: {problem}"),
                );
                None
            }
        }
    };
    let placement = placement_matrix(job, document, &mut refusals);
    let (Some(calibration_fit), Some((to_surface, method, placement_residual))) =
        (calibration_fit, placement)
    else {
        return finish(recipe, refusals);
    };
    let to_machine = compose(calibration_fit.matrix, to_surface);
    let Some(machine_to_surface) = invert(calibration_fit.matrix) else {
        refusals.refuse(
            "untransformable",
            "$.calibration",
            "the calibration flattens the plane",
        );
        return finish(recipe, refusals);
    };
    recipe.calibration = Some(CalibrationRef {
        revision: calibration.revision.clone(),
        surface_id: calibration.surface_id.clone(),
        fit: calibration_fit.kind.into(),
        points: calibration.points.len(),
        residual: round6(calibration_fit.residual),
    });
    recipe.frames = Some(Frames {
        document: FrameInfo {
            name: "svg-user".into(),
            unit: "user-unit".into(),
            y_axis: "down".into(),
            from: None,
            matrix: None,
            method: None,
            residual: None,
        },
        page: FrameInfo {
            name: "page".into(),
            unit: "pt".into(),
            y_axis: "down".into(),
            from: Some("svg-user".into()),
            matrix: Some(document.user_to_page),
            method: Some("reader".into()),
            residual: None,
        },
        surface: FrameInfo {
            name: format!("surface:{}", job.surface.surface_id),
            unit: job.surface.unit.clone(),
            y_axis: "down".into(),
            from: Some("svg-user".into()),
            matrix: Some(to_surface.map(round_matrix)),
            method: Some(method.into()),
            residual: placement_residual,
        },
        machine: FrameInfo {
            name: format!("machine:{}", profile.machine_id),
            unit: profile.unit.clone(),
            y_axis: if calibration_fit.matrix[0] * calibration_fit.matrix[3]
                - calibration_fit.matrix[1] * calibration_fit.matrix[2]
                < 0.0
            {
                "up".into()
            } else {
                "down".into()
            },
            from: Some(format!("surface:{}", job.surface.surface_id)),
            matrix: Some(calibration_fit.matrix.map(round_matrix)),
            method: Some("calibration".into()),
            residual: Some(round6(calibration_fit.residual)),
        },
        document_to_machine: to_machine.map(round_matrix),
    });

    // Captures.
    let tolerance = job.flattening.tolerance;
    let mut captured: BTreeMap<usize, String> = BTreeMap::new();
    let mut items: Vec<Item> = Vec::new();
    if let (Some(capture), Some(_)) = (&job.capture, camera) {
        for (index, reference) in capture.elements.iter().enumerate() {
            let pieces: Vec<&Piece> = document
                .svg
                .pieces
                .iter()
                .filter(|piece| refers_to(reference, &piece.source))
                .collect();
            let Some(first) = pieces.first() else {
                refusals.refuse(
                    "capture_target_missing",
                    &format!("$.capture.elements[{index}]"),
                    format!("no drawn element is {reference}"),
                );
                continue;
            };
            let mut bounds = [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ];
            for piece in &pieces {
                for point in geometry::sample(&piece.subpath, crate::ir::IDENTITY, 64) {
                    bounds[0] = bounds[0].min(point[0]);
                    bounds[1] = bounds[1].min(point[1]);
                    bounds[2] = bounds[2].max(point[0]);
                    bounds[3] = bounds[3].max(point[1]);
                }
            }
            let centre = [(bounds[0] + bounds[2]) / 2.0, (bounds[1] + bounds[3]) / 2.0];
            let source = SourceRef {
                segment: 0,
                ..first.source.clone()
            };
            let id = format!(
                "op-{}",
                short_id(&["captureAtPoint", &element_key(&source), "0"])
            );
            for piece in &pieces {
                captured.insert(piece.source.ordinal, id.clone());
            }
            items.push(Item {
                kind: OperationKind::CaptureAtPoint,
                draw_order: source.ordinal,
                source,
                points: vec![apply(to_machine, centre)],
                closed: false,
                closure: None,
                flattening: None,
                id,
            });
        }
    }

    // Traces.
    let limit = job.flattening.max_points_per_operation;
    for piece in &document.svg.pieces {
        if let Some(capture) = captured.get(&piece.source.ordinal) {
            recipe.skipped.push(SkippedItem {
                source: piece.source.clone(),
                reason: "capture_marker".into(),
                message: "marks a capture point; photographed, not traced".into(),
                duplicate_of: Some(capture.clone()),
            });
            continue;
        }
        if geometry::count_points(&piece.subpath, to_machine, tolerance, limit).is_none() {
            refusals.refuse(
                "too_many_points",
                "$.flattening.maxPointsPerOperation",
                format!(
                    "{} needs more than {limit} points at a tolerance of {tolerance} {}; raise the limit or the tolerance, or simplify the drawing",
                    piece.source.label(),
                    profile.unit
                ),
            );
            continue;
        }
        let flat = geometry::flatten(&piece.subpath, to_machine, tolerance);
        let mut points: Vec<P> = flat.points.iter().map(|p| p.map(round6)).collect();
        points.dedup_by(|b, a| distance(*a, *b) <= 1e-9);
        let length = polyline_length(&points);
        if points.len() < 2 || length <= 1e-9 {
            recipe.skipped.push(SkippedItem {
                source: piece.source.clone(),
                reason: "degenerate".into(),
                message: "has no length to trace".into(),
                duplicate_of: None,
            });
            continue;
        }
        let (closed, closure) = if piece.subpath.closed {
            if distance(points[0], *points.last().unwrap_or(&points[0])) > 1e-9 {
                points.push(points[0]);
            }
            (true, Some("explicit".to_string()))
        } else if points.len() > 2
            && distance(points[0], *points.last().unwrap_or(&points[0])) <= tolerance
        {
            let last = points.len() - 1;
            points[last] = points[0];
            (true, Some("coincident".to_string()))
        } else {
            (false, None)
        };
        let id = format!(
            "op-{}",
            short_id(&[
                "tracePath",
                &element_key(&piece.source),
                &piece.source.segment.to_string()
            ])
        );
        items.push(Item {
            kind: OperationKind::TracePath,
            source: piece.source.clone(),
            draw_order: piece.source.ordinal,
            closed,
            closure,
            flattening: Some(FlatteningRecord {
                curved: piece.subpath.is_curved(),
                points: points.len(),
                max_deviation: round6(flat.max_deviation),
            }),
            points,
            id,
        });
    }
    items.sort_by_key(|item| {
        (
            item.draw_order,
            item.source.segment,
            item.kind == OperationKind::TracePath,
        )
    });

    // Lines drawn twice.
    if job.duplicates == DuplicatePolicy::Skip {
        let mut kept: Vec<Item> = Vec::new();
        for item in items {
            let original = (item.kind == OperationKind::TracePath)
                .then(|| {
                    kept.iter().find(|other| {
                        other.kind == OperationKind::TracePath
                            && other.closed == item.closed
                            && same_line(&other.points, &item.points, item.closed, tolerance)
                    })
                })
                .flatten();
            match original {
                Some(original) => recipe.skipped.push(SkippedItem {
                    source: item.source.clone(),
                    reason: "duplicate".into(),
                    message: format!(
                        "traces the same line as {} within {tolerance} {}",
                        original.source.label(),
                        profile.unit
                    ),
                    duplicate_of: Some(original.id.clone()),
                }),
                None => kept.push(item),
            }
        }
        items = kept;
    }

    // Surface and machine reach.
    let surface = &job.surface;
    let mut out_of_range = Vec::new();
    for item in &items {
        for point in &item.points {
            let on_surface = apply(machine_to_surface, *point);
            let slack = 1e-6;
            if on_surface[0] < -slack
                || on_surface[1] < -slack
                || on_surface[0] > surface.width + slack
                || on_surface[1] > surface.height + slack
            {
                out_of_range.push(format!(
                    "{} leaves surface {} at ({}, {}) {}",
                    item.source.label(),
                    surface.surface_id,
                    round6(on_surface[0]),
                    round6(on_surface[1]),
                    surface.unit
                ));
                break;
            }
            if let Some(problem) = reach(profile, *point) {
                out_of_range.push(format!("{} {problem}", item.source.label()));
                break;
            }
        }
    }
    if let Some(park) = job.park
        && let Some(problem) = reach(profile, park)
    {
        out_of_range.push(format!("the park position {problem}"));
    }
    if !out_of_range.is_empty() {
        refusals.refuse(
            "out_of_range",
            "$.operations",
            format!(
                "{} target(s) out of range: {}",
                out_of_range.len(),
                out_of_range.join("; ")
            ),
        );
    }
    if items.is_empty() && !refusals.any() {
        refusals.refuse(
            "empty_plan",
            "$.operations",
            "nothing in the drawing can be worked",
        );
    }
    let total_points: usize = items.iter().map(|item| item.points.len()).sum();
    if total_points > job.flattening.max_points {
        refusals.refuse(
            "too_many_points",
            "$.flattening.maxPoints",
            format!(
                "the plan needs {total_points} points, more than the {} allowed",
                job.flattening.max_points
            ),
        );
    }
    if refusals.any() {
        return finish(recipe, refusals);
    }

    // Work order.
    let draw_order: Vec<String> = items.iter().map(|item| item.id.clone()).collect();
    let travel_in_draw_order = travel_of(items.iter().map(|item| (item.start(), item.end())));
    let mut reversed = vec![false; items.len()];
    let order: Vec<usize> = match job.order {
        OrderStrategy::Document => (0..items.len()).collect(),
        OrderStrategy::Nearest => {
            let mut left: Vec<usize> = (1..items.len()).collect();
            let mut order = vec![0];
            let mut at = items[0].end();
            while !left.is_empty() {
                let mut best = (f64::INFINITY, 0usize, false);
                for (slot, &index) in left.iter().enumerate() {
                    let item = &items[index];
                    let forward = distance(at, item.start());
                    if forward < best.0 {
                        best = (forward, slot, false);
                    }
                    if item.reversible() {
                        let backward = distance(at, item.end());
                        if backward < best.0 {
                            best = (backward, slot, true);
                        }
                    }
                }
                let index = left.remove(best.1);
                reversed[index] = best.2;
                at = if best.2 {
                    items[index].start()
                } else {
                    items[index].end()
                };
                order.push(index);
            }
            order
        }
    };

    // Operations: a move before each trace and capture.
    let pen = pen.expect("checked above");
    let pen_speed = SpeedCondition {
        max_speed: pen.draw_speed.unwrap_or(pen.travel_speed),
        max_acceleration: profile
            .axes
            .x
            .max_acceleration
            .min(profile.axes.y.max_acceleration),
        settle_ms: pen.settle_ms,
    };
    let travel_speed = SpeedCondition {
        max_speed: pen.travel_speed,
        max_acceleration: pen_speed.max_acceleration,
        settle_ms: 0.0,
    };
    let up = |tool: &str| Condition::ToolState {
        tool_id: tool.to_string(),
        state: ToolPosition::Up,
    };
    let mut operations: Vec<Operation> = Vec::new();
    let mut at: Option<P> = None;
    for &index in &order {
        let item = &mut items[index];
        if reversed[index] {
            item.points.reverse();
        }
        let target = item.start();
        let move_id = format!("op-{}", short_id(&["moveWithoutDrawing", &item.id]));
        let mut move_pre = vec![up(&pen.tool_id)];
        if let Some(previous) = operations.last() {
            move_pre.push(Condition::Completed {
                operation_id: previous.operation_id.clone(),
            });
        }
        let path = match at {
            Some(from) => vec![from, target],
            None => vec![target],
        };
        operations.push(Operation {
            operation_id: move_id.clone(),
            kind: OperationKind::MoveWithoutDrawing,
            work_order: 0,
            draw_order: None,
            source: None,
            surface_id: surface.surface_id.clone(),
            tool: ToolState {
                tool_id: pen.tool_id.clone(),
                state: ToolPosition::Up,
            },
            speed: travel_speed.clone(),
            length: round6(polyline_length(&path)),
            path,
            closed: false,
            closure: None,
            reversed: false,
            flattening: None,
            pre: move_pre,
            post: vec![Condition::At {
                point: target,
                tolerance,
            }],
            input_digest: String::new(),
        });
        let (tool, speed, post) = match item.kind {
            OperationKind::CaptureAtPoint => {
                let camera = camera.expect("captures need a camera");
                (
                    ToolState {
                        tool_id: camera.tool_id.clone(),
                        state: ToolPosition::Capture,
                    },
                    SpeedCondition {
                        max_speed: camera.travel_speed,
                        max_acceleration: pen_speed.max_acceleration,
                        settle_ms: camera.settle_ms,
                    },
                    vec![Condition::ToolState {
                        tool_id: camera.tool_id.clone(),
                        state: ToolPosition::Capture,
                    }],
                )
            }
            _ => (
                ToolState {
                    tool_id: pen.tool_id.clone(),
                    state: ToolPosition::Down,
                },
                pen_speed.clone(),
                vec![
                    up(&pen.tool_id),
                    Condition::At {
                        point: item.end(),
                        tolerance,
                    },
                ],
            ),
        };
        operations.push(Operation {
            operation_id: item.id.clone(),
            kind: item.kind,
            work_order: 0,
            draw_order: Some(item.draw_order),
            source: Some(item.source.clone()),
            surface_id: surface.surface_id.clone(),
            tool,
            speed,
            length: round6(polyline_length(&item.points)),
            path: item.points.clone(),
            closed: item.closed,
            closure: item.closure.clone(),
            reversed: reversed[index],
            flattening: item.flattening.clone(),
            pre: vec![
                Condition::Completed {
                    operation_id: move_id,
                },
                Condition::At {
                    point: target,
                    tolerance,
                },
                up(&pen.tool_id),
            ],
            post,
            input_digest: String::new(),
        });
        at = Some(item.end());
    }
    if let (Some(park), Some(from)) = (job.park, at) {
        let path = vec![from, park];
        operations.push(Operation {
            operation_id: format!("op-{}", short_id(&["moveWithoutDrawing", "park"])),
            kind: OperationKind::MoveWithoutDrawing,
            work_order: 0,
            draw_order: None,
            source: None,
            surface_id: surface.surface_id.clone(),
            tool: ToolState {
                tool_id: pen.tool_id.clone(),
                state: ToolPosition::Up,
            },
            speed: travel_speed,
            length: round6(polyline_length(&path)),
            path,
            closed: false,
            closure: None,
            reversed: false,
            flattening: None,
            pre: vec![
                up(&pen.tool_id),
                Condition::Completed {
                    operation_id: operations
                        .last()
                        .map(|op| op.operation_id.clone())
                        .unwrap_or_default(),
                },
            ],
            post: vec![Condition::At {
                point: park,
                tolerance,
            }],
            input_digest: String::new(),
        });
    }
    for (position, op) in operations.iter_mut().enumerate() {
        op.work_order = position;
        op.input_digest = condition_digest(op);
    }

    let travel: f64 = operations
        .iter()
        .filter(|op| op.kind == OperationKind::MoveWithoutDrawing)
        .map(|op| op.length)
        .sum();
    recipe.ordering = Some(OrderingRecord {
        strategy: job.order,
        draw_order,
        travel_length: round6(travel),
        travel_length_in_draw_order: round6(travel_in_draw_order),
    });
    recipe.summary = PlanSummary {
        operations: operations.len(),
        traces: operations
            .iter()
            .filter(|op| op.kind == OperationKind::TracePath)
            .count(),
        moves: operations
            .iter()
            .filter(|op| op.kind == OperationKind::MoveWithoutDrawing)
            .count(),
        captures: operations
            .iter()
            .filter(|op| op.kind == OperationKind::CaptureAtPoint)
            .count(),
        closed_contours: operations.iter().filter(|op| op.closed).count(),
        duplicates: recipe
            .skipped
            .iter()
            .filter(|item| item.reason == "duplicate")
            .count(),
        skipped: recipe.skipped.len(),
        points: operations.iter().map(|op| op.path.len()).sum(),
        draw_length: round6(
            operations
                .iter()
                .filter(|op| op.kind == OperationKind::TracePath)
                .map(|op| op.length)
                .sum(),
        ),
        travel_length: round6(travel),
        max_deviation: operations
            .iter()
            .filter_map(|op| op.flattening.as_ref().map(|f| f.max_deviation))
            .fold(0.0, f64::max),
    };
    recipe.operations = operations;
    finish(recipe, refusals)
}

fn round_matrix(value: f64) -> f64 {
    (value * 1e9).round() / 1e9 + 0.0
}

fn travel_of(items: impl Iterator<Item = (P, P)>) -> f64 {
    let mut total = 0.0;
    let mut at: Option<P> = None;
    for (start, end) in items {
        if let Some(from) = at {
            total += distance(from, start);
        }
        at = Some(end);
    }
    total
}

/// Why `point` is out of the machine's reach, if it is.
pub(crate) fn reach(profile: &MachineProfile, point: P) -> Option<String> {
    let slack = 1e-6;
    let axes = &profile.axes;
    for (name, value, axis) in [("x", point[0], &axes.x), ("y", point[1], &axes.y)] {
        if !value.is_finite() || value < axis.min - slack || value > axis.max + slack {
            return Some(format!(
                "reaches {name} = {} {}, outside {}..{}",
                round6(value),
                profile.unit,
                axis.min,
                axis.max
            ));
        }
    }
    None
}

fn finish(mut recipe: MotionRecipe, refusals: Refusals) -> MotionRecipe {
    if refusals.any() {
        recipe.status = if refusals.invalid {
            RunStatus::Invalid
        } else {
            RunStatus::Blocked
        };
        recipe.operations.clear();
        recipe.ordering = None;
        recipe.summary = PlanSummary {
            skipped: recipe.skipped.len(),
            ..PlanSummary::default()
        };
    }
    recipe.reasons = refusals.reasons;
    recipe.issues.extend(refusals.issues);
    recipe
}
