//! Typed patches: select, move, duplicate, delete and the rest, applied
//! only to the revision they were made on.

use serde::{Deserialize, Serialize};

use super::model::{
    Intent, PATCH_FORMAT, Primitive, PrimitiveKind, Provenance, ProvenanceKind, Relation, Review,
    ReviewStatus, RobotSketch, SCHEMA_VERSION, limits,
};
use super::validate::{Issue, ValidateOptions, json_error, validate};

/// One edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PatchOp {
    /// Record a selection. It changes nothing in the sketch.
    Select {
        ids: Vec<String>,
    },
    /// Move a box, point, path, cue or an arrow with its own ends by
    /// `dx, dy` in the sketch's space. An arrow between points moves with
    /// its points.
    Move {
        id: String,
        dx: f64,
        dy: f64,
    },
    /// Replace a primitive's geometry (and nothing else).
    SetGeometry {
        primitive: Primitive,
    },
    Add {
        primitive: Primitive,
    },
    Duplicate {
        id: String,
        new_id: String,
        #[serde(default)]
        dx: f64,
        #[serde(default)]
        dy: f64,
    },
    /// Delete a primitive. One that something refers to is refused unless
    /// `cascade` also deletes the relations and arrows that name it.
    Delete {
        id: String,
        #[serde(default)]
        cascade: bool,
    },
    AddRelation {
        relation: Relation,
    },
    DeleteRelation {
        id: String,
    },
    SetIntent {
        intent: Option<Intent>,
    },
    /// A person confirms this revision's content.
    Confirm {
        by: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<String>,
    },
    Reject {
        by: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
}

/// Who made a patch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PatchActorKind {
    #[default]
    Person,
    Model,
    Host,
}

/// Edits made on one revision of one sketch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SketchPatch {
    pub format: String,
    pub schema_version: String,
    pub patch_id: String,
    pub session_id: String,
    pub sketch_id: String,
    /// The plan revision the edits were made on.
    pub base_plan_revision: u64,
    /// The content hash they were made on, when the editor kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_content_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(default)]
    pub actor_kind: PatchActorKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    pub ops: Vec<PatchOp>,
}

impl SketchPatch {
    /// An empty patch on `sketch` as it is.
    #[must_use]
    pub fn on(sketch: &RobotSketch, patch_id: impl Into<String>) -> Self {
        Self {
            format: PATCH_FORMAT.into(),
            schema_version: SCHEMA_VERSION.into(),
            patch_id: patch_id.into(),
            session_id: sketch.session_id.clone(),
            sketch_id: sketch.sketch_id.clone(),
            base_plan_revision: sketch.plan_revision,
            base_content_hash: Some(super::content_hash(sketch)),
            actor: None,
            actor_kind: PatchActorKind::Person,
            at: None,
            ops: Vec::new(),
        }
    }
}

/// The result of a patch that applied.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedSketch {
    pub patch_id: String,
    pub previous_revision: u64,
    pub previous_content_hash: String,
    /// The content hash after the patch.
    pub applied_hash: String,
    /// The primitive and relation ids added, changed or removed.
    pub changed: Vec<String>,
    /// The last selection the patch recorded.
    pub selection: Vec<String>,
    pub sketch: RobotSketch,
}

/// Why a patch was not applied. Nothing is applied when any op fails.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchRejection {
    /// `revision_conflict`, `hash_conflict`, `sketch_mismatch`,
    /// `invalid_patch` or `patch_invalidates_sketch`.
    pub code: String,
    pub message: String,
    pub current_revision: u64,
    pub base_revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<Issue>,
}

/// Reads a patch.
///
/// # Errors
///
/// A message naming what does not read.
pub fn parse_patch(text: &str) -> Result<SketchPatch, Issue> {
    if text.len() > limits::MAX_DOCUMENT_BYTES {
        return Err(Issue {
            code: "too_large".into(),
            severity: super::validate::Severity::Error,
            path: "$".into(),
            primitive_id: None,
            message: format!(
                "the patch is larger than {} bytes",
                limits::MAX_DOCUMENT_BYTES
            ),
        });
    }
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| json_error(text, &error))?;
    let invalid = |message: String| Issue {
        code: "invalid_patch".into(),
        severity: super::validate::Severity::Error,
        path: "$".into(),
        primitive_id: None,
        message,
    };
    if value["format"] != PATCH_FORMAT || value["schemaVersion"] != SCHEMA_VERSION {
        return Err(invalid(format!(
            "a patch has format {PATCH_FORMAT:?} and schemaVersion {SCHEMA_VERSION:?}"
        )));
    }
    serde_json::from_value(value).map_err(|error| invalid(error.to_string()))
}

fn shift(primitive: &mut Primitive, dx: f64, dy: f64) {
    let move_point = |point: &mut [f64; 2]| {
        point[0] += dx;
        point[1] += dy;
    };
    if let Some([x0, y0, x1, y1]) = &mut primitive.xyxy {
        *x0 += dx;
        *x1 += dx;
        *y0 += dy;
        *y1 += dy;
    }
    primitive.xy.as_mut().map(move_point);
    primitive.from.as_mut().map(move_point);
    primitive.to.as_mut().map(move_point);
    primitive.center.as_mut().map(move_point);
    if let Some(points) = &mut primitive.points {
        points.iter_mut().for_each(move_point);
    }
}

fn copy_geometry(target: &mut Primitive, source: &Primitive) {
    target.xyxy = source.xyxy;
    target.xy = source.xy;
    target.from = source.from;
    target.to = source.to;
    target.from_point_id.clone_from(&source.from_point_id);
    target.to_point_id.clone_from(&source.to_point_id);
    target.points.clone_from(&source.points);
    target.closed = source.closed;
    target.center = source.center;
    target.center_point_id.clone_from(&source.center_point_id);
    target.axis = source.axis;
    target.axis_frame.clone_from(&source.axis_frame);
    target.direction = source.direction;
    target.angle_deg = source.angle_deg;
}

/// Applies `patch` to `sketch`: all its ops or none.
///
/// A patch made on another revision or content is a conflict: it is never
/// applied to the newer shapes. A patch that changes anything raises the
/// plan revision by one, records itself in the provenance and puts the
/// review back to `proposed`, unless it confirms or rejects the result
/// itself.
///
/// # Errors
///
/// The rejection.
pub fn apply_patch(
    sketch: &RobotSketch,
    patch: &SketchPatch,
) -> Result<AppliedSketch, Box<PatchRejection>> {
    let reject = |code: &str, message: String, issues: Vec<Issue>| {
        Box::new(PatchRejection {
            code: code.into(),
            message,
            current_revision: sketch.plan_revision,
            base_revision: patch.base_plan_revision,
            issues,
        })
    };
    if patch.sketch_id != sketch.sketch_id || patch.session_id != sketch.session_id {
        return Err(reject(
            "sketch_mismatch",
            format!(
                "the patch is for {}/{}, not {}/{}",
                patch.session_id, patch.sketch_id, sketch.session_id, sketch.sketch_id
            ),
            Vec::new(),
        ));
    }
    if patch.base_plan_revision != sketch.plan_revision {
        return Err(reject(
            "revision_conflict",
            format!(
                "the patch was made on plan revision {}, the sketch is at {}; re-make it on the current revision",
                patch.base_plan_revision, sketch.plan_revision
            ),
            Vec::new(),
        ));
    }
    let previous_hash = super::content_hash(sketch);
    if let Some(base) = &patch.base_content_hash
        && base != &previous_hash
    {
        return Err(reject(
            "hash_conflict",
            format!("the patch was made on content {base}, the sketch has {previous_hash}"),
            Vec::new(),
        ));
    }
    if patch.ops.len() > limits::MAX_PATCH_OPS {
        return Err(reject(
            "invalid_patch",
            format!("more than {} ops", limits::MAX_PATCH_OPS),
            Vec::new(),
        ));
    }
    let mut next = sketch.clone();
    let mut changed: Vec<String> = Vec::new();
    let mut selection = Vec::new();
    let mut review: Option<Review> = None;
    let mut geometry_changed = false;
    let invalid = |message: String| reject("invalid_patch", message, Vec::new());
    let find = |next: &RobotSketch, id: &str| next.primitives.iter().position(|p| p.id == id);
    for (index, op) in patch.ops.iter().enumerate() {
        match op {
            PatchOp::Select { ids } => {
                for id in ids {
                    if find(&next, id).is_none() && next.relation(id).is_none() {
                        return Err(invalid(format!("op {index}: nothing has id {id:?}")));
                    }
                }
                selection.clone_from(ids);
            }
            PatchOp::Move { id, dx, dy } => {
                if !(dx.is_finite() && dy.is_finite()) {
                    return Err(invalid(format!("op {index}: the move is not finite")));
                }
                let position = find(&next, id)
                    .ok_or_else(|| invalid(format!("op {index}: no primitive {id:?}")))?;
                let primitive = &mut next.primitives[position];
                if primitive.kind == PrimitiveKind::TranslationArrow
                    && (primitive.from_point_id.is_some() || primitive.to_point_id.is_some())
                {
                    return Err(invalid(format!(
                        "op {index}: arrow {id:?} is drawn between points; move the points"
                    )));
                }
                if primitive.kind == PrimitiveKind::RotationCue
                    && primitive.center_point_id.is_some()
                {
                    return Err(invalid(format!(
                        "op {index}: cue {id:?} is centred on a point; move the point"
                    )));
                }
                shift(primitive, *dx, *dy);
                changed.push(id.clone());
                geometry_changed = true;
            }
            PatchOp::SetGeometry { primitive } => {
                let position = find(&next, &primitive.id).ok_or_else(|| {
                    invalid(format!("op {index}: no primitive {:?}", primitive.id))
                })?;
                if next.primitives[position].kind != primitive.kind {
                    return Err(invalid(format!(
                        "op {index}: {:?} is a {}; geometry does not change its kind",
                        primitive.id,
                        next.primitives[position].kind.name()
                    )));
                }
                copy_geometry(&mut next.primitives[position], primitive);
                changed.push(primitive.id.clone());
                geometry_changed = true;
            }
            PatchOp::Add { primitive } => {
                if find(&next, &primitive.id).is_some() || next.relation(&primitive.id).is_some() {
                    return Err(invalid(format!(
                        "op {index}: {:?} already exists",
                        primitive.id
                    )));
                }
                next.primitives.push(primitive.clone());
                changed.push(primitive.id.clone());
                geometry_changed = true;
            }
            PatchOp::Duplicate { id, new_id, dx, dy } => {
                let position = find(&next, id)
                    .ok_or_else(|| invalid(format!("op {index}: no primitive {id:?}")))?;
                if find(&next, new_id).is_some() || next.relation(new_id).is_some() {
                    return Err(invalid(format!("op {index}: {new_id:?} already exists")));
                }
                let mut copy = next.primitives[position].clone();
                copy.id.clone_from(new_id);
                // A copy is a new thing on the page, not the tracked object.
                copy.object_track_id = None;
                copy.track_status = None;
                shift(&mut copy, *dx, *dy);
                next.primitives.push(copy);
                changed.push(new_id.clone());
                geometry_changed = true;
            }
            PatchOp::Delete { id, cascade } => {
                let position = find(&next, id)
                    .ok_or_else(|| invalid(format!("op {index}: no primitive {id:?}")))?;
                let referrers: Vec<String> = next
                    .primitives
                    .iter()
                    .filter(|p| {
                        p.from_point_id.as_deref() == Some(id)
                            || p.to_point_id.as_deref() == Some(id)
                            || p.center_point_id.as_deref() == Some(id)
                    })
                    .map(|p| p.id.clone())
                    .chain(
                        next.relations
                            .iter()
                            .filter(|r| &r.from == id || &r.to == id)
                            .map(|r| r.id.clone()),
                    )
                    .collect();
                let in_intent = next.intent.as_ref().is_some_and(|intent| {
                    intent.target_ref.as_deref() == Some(id)
                        || intent.destination_ref.as_deref() == Some(id)
                });
                if (!referrers.is_empty() || in_intent) && !cascade {
                    return Err(invalid(format!(
                        "op {index}: {id:?} is referred to by {referrers:?}{}; delete those first or set cascade",
                        if in_intent { " and the intent" } else { "" }
                    )));
                }
                next.primitives.remove(position);
                next.primitives.retain(|p| !referrers.contains(&p.id));
                next.relations.retain(|r| !referrers.contains(&r.id));
                if let Some(intent) = &mut next.intent {
                    if intent.target_ref.as_deref() == Some(id) {
                        intent.target_ref = None;
                    }
                    if intent.destination_ref.as_deref() == Some(id) {
                        intent.destination_ref = None;
                    }
                }
                changed.push(id.clone());
                changed.extend(referrers);
                geometry_changed = true;
            }
            PatchOp::AddRelation { relation } => {
                if next.relation(&relation.id).is_some() || find(&next, &relation.id).is_some() {
                    return Err(invalid(format!(
                        "op {index}: {:?} already exists",
                        relation.id
                    )));
                }
                next.relations.push(relation.clone());
                changed.push(relation.id.clone());
                geometry_changed = true;
            }
            PatchOp::DeleteRelation { id } => {
                let before = next.relations.len();
                next.relations.retain(|r| &r.id != id);
                if next.relations.len() == before {
                    return Err(invalid(format!("op {index}: no relation {id:?}")));
                }
                changed.push(id.clone());
                geometry_changed = true;
            }
            PatchOp::SetIntent { intent } => {
                next.intent.clone_from(intent);
                changed.push("intent".into());
                geometry_changed = true;
            }
            PatchOp::Confirm { by, at } => {
                review = Some(Review {
                    status: ReviewStatus::Confirmed,
                    by: Some(by.clone()),
                    at: at.clone(),
                    ..Review::default()
                });
            }
            PatchOp::Reject { by, at, note } => {
                review = Some(Review {
                    status: ReviewStatus::Rejected,
                    by: Some(by.clone()),
                    at: at.clone(),
                    note: note.clone(),
                    ..Review::default()
                });
            }
        }
    }
    if geometry_changed {
        next.plan_revision = sketch.plan_revision + 1;
        next.provenance = Provenance {
            kind: match patch.actor_kind {
                PatchActorKind::Model => ProvenanceKind::ModelProposed,
                _ => ProvenanceKind::HumanEdit,
            },
            parent_revision: Some(sketch.plan_revision),
            actor: patch.actor.clone(),
            model: None,
            run_id: None,
            patch_id: Some(patch.patch_id.clone()),
            at: patch.at.clone(),
        };
        next.times.edited_at.clone_from(&patch.at);
        next.review = Review::default();
    }
    if let Some(mut decided) = review {
        decided.plan_revision = Some(next.plan_revision);
        decided.content_hash = Some(super::content_hash(&next));
        next.review = decided;
    }
    let report = validate(&next, &ValidateOptions::default());
    if !report.is_valid() {
        return Err(reject(
            "patch_invalidates_sketch",
            "the patched sketch would be invalid; nothing was applied".into(),
            report.issues.into_iter().filter(Issue::is_error).collect(),
        ));
    }
    Ok(AppliedSketch {
        patch_id: patch.patch_id.clone(),
        previous_revision: sketch.plan_revision,
        previous_content_hash: previous_hash,
        applied_hash: super::content_hash(&next),
        changed,
        selection,
        sketch: next,
    })
}
