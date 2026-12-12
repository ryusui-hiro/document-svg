//! Applying calls, the diff each one makes, conflicts and replay.

use std::collections::{BTreeSet, HashSet};

use serde::Serialize;

use crate::sdk::annotation::OriginType;
use crate::visual_spec::{
    Change, Diagnostic, Element, ElementKind, Endpoint, Frame, MAX_COORDINATE_POINTS,
    MAX_TEXT_CHARS, Placement, Severity, ShapeKind, Style, VisualSpec, apply_changes, valid_id,
};

use super::geometry::{Measured, Measurement, Query, measure};
use super::model::{ApplyRequest, LogEntry, Note, Op, Snapshot, Workspace, scene_sha256};
use super::task::{TaskReport, evaluate_measured};
use super::{MAX_LOG_ENTRIES, MAX_NOTES, MAX_OPS_PER_CALL, MAX_QUERIES_PER_CALL, MAX_SNAPSHOTS};

/// The smallest side a line's frame gets, so a horizontal or vertical line
/// still has a frame of positive size. The line itself is its two points.
const LINE_FRAME_MINIMUM: f64 = 0.001;

/// A call that was accepted.
#[derive(Clone, Debug, Serialize)]
pub struct Applied {
    /// The workspace after the call.
    #[serde(skip)]
    pub workspace: Workspace,
    pub revision: u64,
    pub diff: Diff,
    /// Warnings about the scene after the call, such as text that does not
    /// fit or an element past the canvas.
    pub diagnostics: Vec<Diagnostic>,
    /// The task's report after the call, when there is a task.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskReport>,
}

/// What one call changed, element by element.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Diff {
    pub from_revision: u64,
    pub to_revision: u64,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<ElementChange>,
    /// Snapshots taken.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub snapshots: Vec<String>,
    /// The snapshot restored, the last one when there were several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restored: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub task_changed: bool,
    #[serde(skip_serializing_if = "is_zero")]
    pub notes_added: usize,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

/// One element that is in the scene before and after a call but differs.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ElementChange {
    pub id: String,
    /// What differs: `type`, `frame`, `points`, `text`, `style`, `parent`,
    /// `ends`.
    pub fields: Vec<&'static str>,
    pub before: Frame,
    pub after: Frame,
}

/// A call made on a revision that is not the current one.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Conflict {
    pub expected_revision: u64,
    pub revision: u64,
    /// The calls accepted since `expected_revision`, oldest first.
    pub since: Vec<ConflictEntry>,
}

/// A call someone else made in the meantime.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConflictEntry {
    pub revision: u64,
    pub actor: OriginType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub ops: Vec<&'static str>,
    pub ids: Vec<String>,
}

/// Why a call was not applied. Nothing changed.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum ApplyError {
    /// The call was made on another revision; read the workspace again.
    Conflict(Conflict),
    /// An operation or the scene it would make is not valid.
    Rejected { diagnostics: Vec<Diagnostic> },
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict(conflict) => {
                write!(
                    formatter,
                    "conflict: the call was made on revision {}, but the workspace is at revision {}",
                    conflict.expected_revision, conflict.revision
                )?;
                for entry in &conflict.since {
                    write!(
                        formatter,
                        "\n- revision {} by {:?}{}: {} on {}",
                        entry.revision,
                        entry.actor,
                        entry
                            .author
                            .as_deref()
                            .map(|author| format!(" ({author})"))
                            .unwrap_or_default(),
                        entry.ops.join(", "),
                        if entry.ids.is_empty() {
                            "the workspace".to_owned()
                        } else {
                            entry.ids.join(", ")
                        }
                    )?;
                }
                write!(
                    formatter,
                    "\nNothing was changed. Read the workspace again and make the call on revision {}.",
                    conflict.revision
                )
            }
            Self::Rejected { diagnostics } => {
                write!(formatter, "the call was not applied; nothing was changed")?;
                for diagnostic in diagnostics {
                    write!(formatter, "\n- {diagnostic}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ApplyError {}

fn problem(index: usize, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        severity: Severity::Error,
        code,
        path: format!("/ops/{index}"),
        element: None,
        message: message.into(),
        hint: None,
    }
}

fn rejected(diagnostic: Diagnostic) -> ApplyError {
    ApplyError::Rejected {
        diagnostics: vec![diagnostic],
    }
}

/// The scene being changed, with its layout measured when an operation
/// needs it.
struct Working {
    state: Workspace,
    measured: Option<Measured>,
    revision: u64,
    actor: OriginType,
    author: Option<String>,
    diff: Diff,
}

impl Working {
    fn measured(&mut self, index: usize) -> Result<&Measured, Diagnostic> {
        if self.measured.is_none() {
            let measured = measure(&self.state.scene).map_err(|diagnostics| {
                let mut first = diagnostics
                    .into_iter()
                    .find(|diagnostic| diagnostic.severity == Severity::Error)
                    .unwrap_or_else(|| {
                        problem(index, "invalid-scene", "the scene cannot be laid out")
                    });
                first.message = format!(
                    "before operation {index} the scene cannot be laid out: {}",
                    first.message
                );
                first
            })?;
            self.measured = Some(measured);
        }
        Ok(self.measured.as_ref().expect("measured above"))
    }

    fn frame(&mut self, index: usize, id: &str) -> Result<Frame, Diagnostic> {
        let measured = self.measured(index)?;
        measured
            .get(id)
            .map(|shape| shape.frame)
            .map_err(|message| problem(index, "unknown-id", message))
    }

    /// The canvas point a child of `parent` is placed relative to.
    fn origin(&mut self, index: usize, parent: Option<&str>) -> Result<(f64, f64), Diagnostic> {
        match parent {
            None => Ok((0.0, 0.0)),
            Some(parent) => {
                let kind = self
                    .state
                    .scene
                    .find(parent)
                    .map(|element| element.kind)
                    .ok_or_else(|| {
                        problem(
                            index,
                            "unknown-id",
                            format!("no element has the id {parent:?}"),
                        )
                    })?;
                if kind != ElementKind::Group {
                    return Err(problem(
                        index,
                        "invalid-op",
                        format!("{parent:?} is a {}, not a group", kind.name()),
                    ));
                }
                let frame = self.frame(index, parent)?;
                Ok((frame.x, frame.y))
            }
        }
    }

    fn change(&mut self, index: usize, changes: &[Change]) -> Result<(), Diagnostic> {
        self.state.scene = apply_changes(&self.state.scene, changes).map_err(|diagnostics| {
            let mut first = diagnostics
                .into_iter()
                .next()
                .unwrap_or_else(|| problem(index, "invalid-op", "the change was refused"));
            first.path = format!("/ops/{index}");
            first
        })?;
        self.measured = None;
        Ok(())
    }

    fn parent_of(&self, id: &str) -> Option<String> {
        self.state
            .scene
            .walk()
            .into_iter()
            .find(|(element, _)| element.id == id)
            .and_then(|(_, parent)| parent.map(str::to_owned))
    }
}

fn round(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn number(index: usize, name: &str, value: f64, unit_points: f64) -> Result<f64, Diagnostic> {
    if !value.is_finite() || value.abs() * unit_points > MAX_COORDINATE_POINTS {
        return Err(problem(
            index,
            "invalid-coordinate",
            format!("{name} is {value}; it must be a finite number within the canvas range"),
        ));
    }
    Ok(value)
}

fn size(index: usize, name: &str, value: f64, unit_points: f64) -> Result<f64, Diagnostic> {
    let value = number(index, name, value, unit_points)?;
    if value <= 0.0 {
        return Err(problem(
            index,
            "invalid-coordinate",
            format!("{name} is {value}; sizes must be greater than 0"),
        ));
    }
    Ok(value)
}

fn new_id(index: usize, scene: &VisualSpec, id: &str) -> Result<(), Diagnostic> {
    if !valid_id(id) {
        return Err(problem(
            index,
            "invalid-id",
            format!("{id:?} is not a valid id: use 1 to 128 letters, digits, _ or -"),
        ));
    }
    let taken = scene.walk().iter().any(|(element, _)| element.id == id)
        || scene.relations.iter().any(|relation| relation.id == id);
    if taken {
        return Err(problem(
            index,
            "duplicate-id",
            format!("the id {id:?} is already used"),
        ));
    }
    Ok(())
}

fn existing<'a>(index: usize, scene: &'a VisualSpec, id: &str) -> Result<&'a Element, Diagnostic> {
    scene
        .find(id)
        .ok_or_else(|| problem(index, "unknown-id", format!("no element has the id {id:?}")))
}

fn text(index: usize, value: &str) -> Result<(), Diagnostic> {
    if value.chars().count() > MAX_TEXT_CHARS {
        return Err(problem(
            index,
            "limit-exceeded",
            format!("the text is longer than {MAX_TEXT_CHARS} characters"),
        ));
    }
    Ok(())
}

/// A number written briefly for path data.
fn short(value: f64) -> String {
    let value = round(value);
    if value == 0.0 {
        "0".to_owned()
    } else {
        format!("{value}")
    }
}

fn siblings_mut<'a>(scene: &'a mut VisualSpec, parent: Option<&str>) -> &'a mut Vec<Element> {
    match parent {
        None => &mut scene.elements,
        Some(parent) => {
            &mut scene
                .find_mut(parent)
                .expect("the parent was found in the same scene")
                .children
        }
    }
}

fn apply_op(work: &mut Working, index: usize, op: &Op) -> Result<(), Diagnostic> {
    let unit = work.state.scene.units.points();
    match op {
        Op::AddRect {
            id,
            x,
            y,
            width,
            height,
            parent,
            text: label,
            style,
        } => {
            new_id(index, &work.state.scene, id)?;
            let (x, y) = (number(index, "x", *x, unit)?, number(index, "y", *y, unit)?);
            let (width, height) = (
                size(index, "width", *width, unit)?,
                size(index, "height", *height, unit)?,
            );
            if let Some(label) = label {
                text(index, label)?;
            }
            let origin = work.origin(index, parent.as_deref())?;
            let mut element = Element::new(id, ElementKind::Shape);
            element.shape = Some(ShapeKind::Rect);
            element.text.clone_from(label);
            if let Some(style) = style {
                element.style = style.clone();
            }
            work.change(
                index,
                &[Change::AddElement {
                    parent: parent.clone(),
                    index: None,
                    element: Box::new(element),
                    placement: Some(Placement {
                        x: Some(round(x - origin.0)),
                        y: Some(round(y - origin.1)),
                        width: Some(width),
                        height: Some(height),
                        layout: None,
                    }),
                }],
            )
        }
        Op::AddText {
            id,
            x,
            y,
            text: words,
            width,
            height,
            parent,
            style,
        } => {
            new_id(index, &work.state.scene, id)?;
            text(index, words)?;
            let (x, y) = (number(index, "x", *x, unit)?, number(index, "y", *y, unit)?);
            let width = width
                .map(|value| size(index, "width", value, unit))
                .transpose()?;
            let height = height
                .map(|value| size(index, "height", value, unit))
                .transpose()?;
            let origin = work.origin(index, parent.as_deref())?;
            let mut element = Element::new(id, ElementKind::Text);
            element.text = Some(words.clone());
            if let Some(style) = style {
                element.style = style.clone();
            }
            work.change(
                index,
                &[Change::AddElement {
                    parent: parent.clone(),
                    index: None,
                    element: Box::new(element),
                    placement: Some(Placement {
                        x: Some(round(x - origin.0)),
                        y: Some(round(y - origin.1)),
                        width,
                        height,
                        layout: None,
                    }),
                }],
            )
        }
        Op::AddLine {
            id,
            from,
            to,
            parent,
            style,
        } => {
            new_id(index, &work.state.scene, id)?;
            for (name, value) in [
                ("from[0]", from[0]),
                ("from[1]", from[1]),
                ("to[0]", to[0]),
                ("to[1]", to[1]),
            ] {
                number(index, name, value, unit)?;
            }
            if from == to {
                return Err(problem(
                    index,
                    "invalid-coordinate",
                    "a line needs two different points",
                ));
            }
            let origin = work.origin(index, parent.as_deref())?;
            let (left, top) = (from[0].min(to[0]), from[1].min(to[1]));
            let mut element = Element::new(id, ElementKind::Shape);
            element.shape = Some(ShapeKind::Path);
            element.path = Some(format!(
                "M{} {} L{} {}",
                short(from[0] - left),
                short(from[1] - top),
                short(to[0] - left),
                short(to[1] - top)
            ));
            element.style = Style {
                fill: Some("none".to_owned()),
                ..Style::default()
            };
            if let Some(style) = style {
                element.style.merge(style);
            }
            work.change(
                index,
                &[Change::AddElement {
                    parent: parent.clone(),
                    index: None,
                    element: Box::new(element),
                    placement: Some(Placement {
                        x: Some(round(left - origin.0)),
                        y: Some(round(top - origin.1)),
                        width: Some(round((from[0] - to[0]).abs()).max(LINE_FRAME_MINIMUM)),
                        height: Some(round((from[1] - to[1]).abs()).max(LINE_FRAME_MINIMUM)),
                        layout: None,
                    }),
                }],
            )
        }
        Op::Connect {
            id,
            from,
            to,
            text: label,
            arrow,
            routing,
        } => {
            new_id(index, &work.state.scene, id)?;
            for end in [from, to] {
                if existing(index, &work.state.scene, end)?.kind == ElementKind::Connector {
                    return Err(problem(
                        index,
                        "invalid-op",
                        format!("{end:?} is a connector; connect elements, not lines"),
                    ));
                }
            }
            if let Some(label) = label {
                text(index, label)?;
            }
            let mut element = Element::new(id, ElementKind::Connector);
            element.from = Some(Endpoint::Id(from.clone()));
            element.to = Some(Endpoint::Id(to.clone()));
            element.text.clone_from(label);
            element.arrow = *arrow;
            element.routing = *routing;
            work.change(
                index,
                &[Change::AddElement {
                    parent: None,
                    index: None,
                    element: Box::new(element),
                    placement: None,
                }],
            )
        }
        Op::Group {
            id,
            children,
            style,
        } => group(work, index, id, children, style.as_ref()),
        Op::Ungroup { id } => ungroup(work, index, id),
        Op::MoveBy { id, dx, dy } => {
            let (dx, dy) = (
                number(index, "dx", *dx, unit)?,
                number(index, "dy", *dy, unit)?,
            );
            let frame = movable(work, index, id)?;
            place_at(work, index, id, frame.x + dx, frame.y + dy)
        }
        Op::MoveTo { id, x, y } => {
            let (x, y) = (number(index, "x", *x, unit)?, number(index, "y", *y, unit)?);
            movable(work, index, id)?;
            place_at(work, index, id, x, y)
        }
        Op::Resize { id, width, height } => {
            let (width, height) = (
                size(index, "width", *width, unit)?,
                size(index, "height", *height, unit)?,
            );
            let element = existing(index, &work.state.scene, id)?;
            if element.kind == ElementKind::Connector || element.shape == Some(ShapeKind::Path) {
                return Err(problem(
                    index,
                    "invalid-op",
                    format!(
                        "{id:?} is a line or connector; it has no size of its own. Remove it and add it again with new ends"
                    ),
                ));
            }
            let mut placement = work
                .state
                .scene
                .placement
                .get(id)
                .cloned()
                .unwrap_or_default();
            if placement.x.is_none() || placement.y.is_none() {
                // Pin the corner where the layout put it.
                let frame = work.frame(index, id)?;
                let parent = work.parent_of(id);
                let origin = work.origin(index, parent.as_deref())?;
                placement.x = Some(round(frame.x - origin.0));
                placement.y = Some(round(frame.y - origin.1));
            }
            placement.width = Some(width);
            placement.height = Some(height);
            work.change(
                index,
                &[Change::SetPlacement {
                    id: id.clone(),
                    placement,
                }],
            )
        }
        Op::Remove { id } => remove(work, index, id),
        Op::SetText { id, text: words } => {
            text(index, words)?;
            work.change(
                index,
                &[Change::SetText {
                    id: id.clone(),
                    text: words.clone(),
                }],
            )
        }
        Op::SetStyle { id, style } => work.change(
            index,
            &[Change::SetStyle {
                id: id.clone(),
                style: style.clone(),
            }],
        ),
        Op::Snapshot { name } => {
            if !valid_id(name) {
                return Err(problem(
                    index,
                    "invalid-id",
                    format!(
                        "{name:?} is not a valid snapshot name: use 1 to 128 letters, digits, _ or -"
                    ),
                ));
            }
            if !work.state.snapshots.contains_key(name)
                && work.state.snapshots.len() >= MAX_SNAPSHOTS
            {
                return Err(problem(
                    index,
                    "limit-exceeded",
                    format!("a workspace keeps at most {MAX_SNAPSHOTS} snapshots; replace one"),
                ));
            }
            work.state.snapshots.insert(
                name.clone(),
                Snapshot {
                    revision: work.revision,
                    scene: work.state.scene.clone(),
                },
            );
            work.diff.snapshots.push(name.clone());
            Ok(())
        }
        Op::Restore { name } => {
            let snapshot = work.state.snapshots.get(name).ok_or_else(|| {
                problem(
                    index,
                    "unknown-snapshot",
                    format!("there is no snapshot named {name:?}"),
                )
            })?;
            work.state.scene = snapshot.scene.clone();
            work.measured = None;
            work.diff.restored = Some(name.clone());
            Ok(())
        }
        Op::SetTask { task } => {
            work.state.task.clone_from(task);
            work.diff.task_changed = true;
            Ok(())
        }
        Op::Note { text: words, about } => {
            text(index, words)?;
            if words.trim().is_empty() {
                return Err(problem(index, "invalid-op", "a note needs text"));
            }
            if work.state.notes.len() >= MAX_NOTES {
                return Err(problem(
                    index,
                    "limit-exceeded",
                    format!("a workspace keeps at most {MAX_NOTES} notes; fork it to go on"),
                ));
            }
            for id in about {
                existing(index, &work.state.scene, id)?;
            }
            work.state.notes.push(Note {
                revision: work.revision,
                actor: work.actor,
                author: work.author.clone(),
                text: words.clone(),
                about: about.clone(),
            });
            work.diff.notes_added += 1;
            Ok(())
        }
    }
}

fn movable(work: &mut Working, index: usize, id: &str) -> Result<Frame, Diagnostic> {
    if existing(index, &work.state.scene, id)?.kind == ElementKind::Connector {
        return Err(problem(
            index,
            "invalid-op",
            format!("{id:?} is a connector; it follows the elements it joins, move those"),
        ));
    }
    work.frame(index, id)
}

/// Places `id`'s top-left corner at the canvas point `x, y`.
fn place_at(work: &mut Working, index: usize, id: &str, x: f64, y: f64) -> Result<(), Diagnostic> {
    let parent = work.parent_of(id);
    let origin = work.origin(index, parent.as_deref())?;
    let mut placement = work
        .state
        .scene
        .placement
        .get(id)
        .cloned()
        .unwrap_or_default();
    placement.x = Some(round(x - origin.0));
    placement.y = Some(round(y - origin.1));
    work.change(
        index,
        &[Change::SetPlacement {
            id: id.to_owned(),
            placement,
        }],
    )
}

fn group(
    work: &mut Working,
    index: usize,
    id: &str,
    children: &[String],
    style: Option<&Style>,
) -> Result<(), Diagnostic> {
    new_id(index, &work.state.scene, id)?;
    if children.is_empty() {
        return Err(problem(index, "invalid-op", "a group needs children"));
    }
    let unique: BTreeSet<&String> = children.iter().collect();
    if unique.len() != children.len() {
        return Err(problem(index, "invalid-op", "a child is named twice"));
    }
    let mut parents = BTreeSet::new();
    for child in children {
        if existing(index, &work.state.scene, child)?.kind == ElementKind::Connector {
            return Err(problem(
                index,
                "invalid-op",
                format!("{child:?} is a connector; connectors are not grouped"),
            ));
        }
        parents.insert(work.parent_of(child));
    }
    if parents.len() != 1 {
        return Err(problem(
            index,
            "invalid-op",
            "the children must share one parent: all at the top level or all in the same group",
        ));
    }
    let parent = parents.into_iter().next().expect("one parent");
    let origin = work.origin(index, parent.as_deref())?;
    let mut frames = Vec::new();
    for child in children {
        frames.push(work.frame(index, child)?);
    }
    let left = frames.iter().map(|f| f.x).fold(f64::INFINITY, f64::min);
    let top = frames.iter().map(|f| f.y).fold(f64::INFINITY, f64::min);
    let right = frames
        .iter()
        .map(|f| f.x + f.width)
        .fold(f64::NEG_INFINITY, f64::max);
    let bottom = frames
        .iter()
        .map(|f| f.y + f.height)
        .fold(f64::NEG_INFINITY, f64::max);
    let scene = &mut work.state.scene;
    let siblings = siblings_mut(scene, parent.as_deref());
    let at = siblings
        .iter()
        .position(|element| children.contains(&element.id))
        .expect("the children are siblings here");
    let mut moved = Vec::new();
    let mut kept = Vec::new();
    for element in siblings.drain(..) {
        if children.contains(&element.id) {
            moved.push(element);
        } else {
            kept.push(element);
        }
    }
    let mut group = Element::new(id, ElementKind::Group);
    group.style = Style {
        fill: Some("none".to_owned()),
        stroke: Some("none".to_owned()),
        ..Style::default()
    };
    if let Some(style) = style {
        group.style.merge(style);
    }
    group.children = moved;
    kept.insert(at.min(kept.len()), group);
    *siblings = kept;
    for (child, frame) in children.iter().zip(&frames) {
        let placement = scene.placement.entry(child.clone()).or_default();
        placement.x = Some(round(frame.x - left));
        placement.y = Some(round(frame.y - top));
    }
    scene.placement.insert(
        id.to_owned(),
        Placement {
            x: Some(round(left - origin.0)),
            y: Some(round(top - origin.1)),
            width: Some(round(right - left).max(LINE_FRAME_MINIMUM)),
            height: Some(round(bottom - top).max(LINE_FRAME_MINIMUM)),
            layout: None,
        },
    );
    work.measured = None;
    Ok(())
}

fn ungroup(work: &mut Working, index: usize, id: &str) -> Result<(), Diagnostic> {
    if existing(index, &work.state.scene, id)?.kind != ElementKind::Group {
        return Err(problem(
            index,
            "invalid-op",
            format!("{id:?} is not a group"),
        ));
    }
    let parent = work.parent_of(id);
    let origin = work.origin(index, parent.as_deref())?;
    let child_ids: Vec<(String, ElementKind)> = existing(index, &work.state.scene, id)?
        .children
        .iter()
        .map(|child| (child.id.clone(), child.kind))
        .collect();
    let mut frames = Vec::new();
    for (child, kind) in &child_ids {
        if *kind != ElementKind::Connector {
            frames.push((child.clone(), work.frame(index, child)?));
        }
    }
    let scene = &mut work.state.scene;
    let siblings = siblings_mut(scene, parent.as_deref());
    let at = siblings
        .iter()
        .position(|element| element.id == id)
        .expect("the group is a sibling here");
    let group = siblings.remove(at);
    for (offset, child) in group.children.into_iter().enumerate() {
        siblings.insert(at + offset, child);
    }
    scene.placement.remove(id);
    for (child, frame) in frames {
        let placement = scene.placement.entry(child).or_default();
        placement.x = Some(round(frame.x - origin.0));
        placement.y = Some(round(frame.y - origin.1));
    }
    work.measured = None;
    Ok(())
}

fn remove(work: &mut Working, index: usize, id: &str) -> Result<(), Diagnostic> {
    let element = existing(index, &work.state.scene, id)?;
    let mut gone: HashSet<String> = HashSet::new();
    let mut stack = vec![element];
    while let Some(next) = stack.pop() {
        gone.insert(next.id.clone());
        stack.extend(next.children.iter());
    }
    let mut changes = vec![Change::RemoveElement { id: id.to_owned() }];
    // Relations and connectors that point at what is removed go with it.
    let relations: HashSet<String> = work
        .state
        .scene
        .relations
        .iter()
        .filter(|relation| gone.contains(&relation.from) || gone.contains(&relation.to))
        .map(|relation| relation.id.clone())
        .collect();
    for (element, _) in work.state.scene.walk() {
        if element.kind != ElementKind::Connector || gone.contains(&element.id) {
            continue;
        }
        let ends = [element.from.as_ref(), element.to.as_ref()];
        let dangling = ends
            .iter()
            .flatten()
            .any(|end| gone.contains(end.element()))
            || element
                .relation
                .as_ref()
                .is_some_and(|relation| relations.contains(relation));
        if dangling {
            changes.push(Change::RemoveElement {
                id: element.id.clone(),
            });
        }
    }
    work.change(index, &changes)?;
    work.state
        .scene
        .relations
        .retain(|relation| !relations.contains(&relation.id));
    Ok(())
}

fn diff(
    from_revision: u64,
    to_revision: u64,
    before: (&VisualSpec, &Measured),
    after: (&VisualSpec, &Measured),
    mut diff: Diff,
) -> Diff {
    diff.from_revision = from_revision;
    diff.to_revision = to_revision;
    for shape in &after.1.shapes {
        let Ok(old) = before.1.get(&shape.id) else {
            diff.added.push(shape.id.clone());
            continue;
        };
        let mut fields = Vec::new();
        if old.kind != shape.kind || old.shape != shape.shape {
            fields.push("type");
        }
        if old.frame != shape.frame {
            fields.push("frame");
        }
        if old.info().points != shape.info().points {
            fields.push("points");
        }
        if old.text != shape.text {
            fields.push("text");
        }
        let style = |spec: &VisualSpec| spec.find(&shape.id).map(|element| element.style.clone());
        if style(before.0) != style(after.0) {
            fields.push("style");
        }
        if old.parent != shape.parent {
            fields.push("parent");
        }
        if old.from != shape.from || old.to != shape.to {
            fields.push("ends");
        }
        if !fields.is_empty() {
            diff.changed.push(ElementChange {
                id: shape.id.clone(),
                fields,
                before: old.frame,
                after: shape.frame,
            });
        }
    }
    for shape in &before.1.shapes {
        if after.1.get(&shape.id).is_err() {
            diff.removed.push(shape.id.clone());
        }
    }
    diff
}

impl Workspace {
    /// Applies a call: every operation in order, or none. The result is a
    /// new workspace one revision on, with the diff, warnings and the
    /// task's report; `self` is left as it was.
    ///
    /// # Errors
    ///
    /// [`ApplyError::Conflict`] when `request.expected_revision` is not the
    /// current revision; [`ApplyError::Rejected`] when an operation is not
    /// valid, names an element that does not exist, or would leave a scene
    /// that cannot be drawn.
    pub fn apply(&self, request: &ApplyRequest) -> Result<Applied, ApplyError> {
        if request.expected_revision != self.revision {
            return Err(ApplyError::Conflict(Conflict {
                expected_revision: request.expected_revision,
                revision: self.revision,
                since: self
                    .log
                    .iter()
                    .filter(|entry| entry.revision > request.expected_revision)
                    .map(|entry| {
                        let mut ids: Vec<String> = Vec::new();
                        for op in &entry.ops {
                            for id in op.ids() {
                                if !ids.iter().any(|known| known == id) {
                                    ids.push(id.to_owned());
                                }
                            }
                        }
                        ConflictEntry {
                            revision: entry.revision,
                            actor: entry.actor,
                            author: entry.author.clone(),
                            ops: entry.ops.iter().map(Op::name).collect(),
                            ids,
                        }
                    })
                    .collect(),
            }));
        }
        let limit = |message: String| {
            rejected(Diagnostic {
                severity: Severity::Error,
                code: "limit-exceeded",
                path: "/ops".into(),
                element: None,
                message,
                hint: None,
            })
        };
        if request.ops.is_empty() {
            return Err(rejected(Diagnostic {
                severity: Severity::Error,
                code: "invalid-op",
                path: "/ops".into(),
                element: None,
                message: "the call has no operations".into(),
                hint: None,
            }));
        }
        if request.ops.len() > MAX_OPS_PER_CALL {
            return Err(limit(format!(
                "the call has {} operations; at most {MAX_OPS_PER_CALL} are applied at once",
                request.ops.len()
            )));
        }
        if self.log.len() >= MAX_LOG_ENTRIES {
            return Err(limit(format!(
                "the log holds {MAX_LOG_ENTRIES} calls; fork the workspace to go on"
            )));
        }
        if request.units != self.scene.units {
            return Err(rejected(Diagnostic {
                severity: Severity::Error,
                code: "units-mismatch",
                path: "/units".into(),
                element: None,
                message: format!(
                    "the call is in {}, but the scene is in {}; give coordinates in {}",
                    request.units.name(),
                    self.scene.units.name(),
                    self.scene.units.name()
                ),
                hint: None,
            }));
        }
        let before = measure(&self.scene).map_err(|diagnostics| ApplyError::Rejected {
            diagnostics: diagnostics
                .into_iter()
                .filter(|diagnostic| diagnostic.severity == Severity::Error)
                .collect(),
        })?;
        let revision = self.revision + 1;
        let mut work = Working {
            state: self.clone(),
            measured: Some(before.clone()),
            revision,
            actor: request.actor,
            author: request.author.clone(),
            diff: Diff::default(),
        };
        for (index, op) in request.ops.iter().enumerate() {
            apply_op(&mut work, index, op).map_err(rejected)?;
        }
        let after = measure(&work.state.scene).map_err(|diagnostics| ApplyError::Rejected {
            diagnostics: diagnostics
                .into_iter()
                .filter(|diagnostic| diagnostic.severity == Severity::Error)
                .collect(),
        })?;
        let mut state = work.state;
        let diff = diff(
            self.revision,
            revision,
            (&self.scene, &before),
            (&state.scene, &after),
            work.diff,
        );
        state.revision = revision;
        state.log.push(LogEntry {
            revision,
            actor: request.actor,
            author: request.author.clone(),
            ops: request.ops.clone(),
            scene_sha256: scene_sha256(&state.scene),
        });
        let task = state
            .task
            .as_ref()
            .map(|task| evaluate_measured(&after, task));
        Ok(Applied {
            workspace: state,
            revision,
            diff,
            diagnostics: after.diagnostics,
            task,
        })
    }

    /// Answers `queries` about the current scene. A query about an id that
    /// does not exist is answered with an error, not refused.
    ///
    /// # Errors
    ///
    /// When there are more than [`MAX_QUERIES_PER_CALL`] queries or the
    /// scene cannot be laid out.
    pub fn query(&self, queries: &[Query]) -> Result<Vec<Measurement>, Vec<Diagnostic>> {
        if queries.len() > MAX_QUERIES_PER_CALL {
            return Err(vec![Diagnostic {
                severity: Severity::Error,
                code: "limit-exceeded",
                path: "/queries".into(),
                element: None,
                message: format!(
                    "{} queries; at most {MAX_QUERIES_PER_CALL} are answered at once",
                    queries.len()
                ),
                hint: None,
            }]);
        }
        let measured = measure(&self.scene)?;
        Ok(queries
            .iter()
            .map(|query| measured.answer(query, self.task.as_ref()))
            .collect())
    }
}

/// Reads queries from JSON: an array, or one query.
pub fn parse_queries(text: &str) -> Result<Vec<Query>, Vec<Diagnostic>> {
    let value: serde_json::Value = serde_json::from_str(text.trim()).map_err(|problem| {
        vec![super::model::schema_error(
            &problem,
            "queries are a JSON array of {\"query\": ...}",
        )]
    })?;
    let items = match value {
        serde_json::Value::Array(items) => items,
        single => vec![single],
    };
    items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            serde_json::from_value(item).map_err(|problem| {
                vec![Diagnostic {
                    severity: Severity::Error,
                    code: "schema",
                    path: format!("/queries/{index}"),
                    element: None,
                    message: problem.to_string(),
                    hint: Some(
                        "queries: bbox, distance, intersect, contains, angle, length, area, connected, overlaps, elements, task".into(),
                    ),
                }]
            })
        })
        .collect()
}

/// Where a replay went its own way.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Divergence {
    /// The revision whose call did not give the recorded scene.
    pub revision: u64,
    pub expected_scene_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_scene_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What replaying a workspace's log from its base gave.
#[derive(Clone, Debug, Serialize)]
pub struct ReplayReport {
    /// The replay reached the same revision, scene, snapshots, notes and
    /// task, and the same SVG byte for byte.
    pub matches: bool,
    pub steps: usize,
    pub revision: u64,
    pub scene_sha256: String,
    pub svg_sha256: String,
    pub recorded_svg_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub divergence: Option<Divergence>,
    /// The workspace the replay built.
    #[serde(skip)]
    pub workspace: Workspace,
}

/// Applies `workspace`'s log again, call by call, to its base, and checks
/// that every call gives the scene it recorded and that the end is the same
/// state and the same drawing.
#[must_use]
pub fn replay(workspace: &Workspace) -> ReplayReport {
    let mut current = workspace.at_base();
    let mut divergence = None;
    let mut steps = 0;
    for entry in &workspace.log {
        let request = ApplyRequest {
            expected_revision: current.revision,
            units: current.scene.units,
            actor: entry.actor,
            author: entry.author.clone(),
            ops: entry.ops.clone(),
        };
        match current.apply(&request) {
            Ok(applied) => {
                let actual = applied.workspace.scene_sha256();
                if actual != entry.scene_sha256 {
                    divergence = Some(Divergence {
                        revision: entry.revision,
                        expected_scene_sha256: entry.scene_sha256.clone(),
                        actual_scene_sha256: Some(actual),
                        error: None,
                    });
                    break;
                }
                current = applied.workspace;
                steps += 1;
            }
            Err(error) => {
                divergence = Some(Divergence {
                    revision: entry.revision,
                    expected_scene_sha256: entry.scene_sha256.clone(),
                    actual_scene_sha256: None,
                    error: Some(error.to_string()),
                });
                break;
            }
        }
    }
    let svg = |scene: &VisualSpec| {
        measure(scene)
            .map(|measured| crate::sdk::manifest::sha256_hex(measured.svg.as_bytes()))
            .unwrap_or_default()
    };
    let svg_sha256 = svg(&current.scene);
    let recorded_svg_sha256 = svg(&workspace.scene);
    let same_state = current.revision == workspace.revision
        && current.scene == workspace.scene
        && current.snapshots == workspace.snapshots
        && current.notes == workspace.notes
        && current.task == workspace.task;
    ReplayReport {
        matches: divergence.is_none() && same_state && svg_sha256 == recorded_svg_sha256,
        steps,
        revision: current.revision,
        scene_sha256: current.scene_sha256(),
        svg_sha256,
        recorded_svg_sha256,
        divergence,
        workspace: current,
    }
}
