//! The workspace document, the calls that change it and their log.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::sdk::annotation::OriginType;
use crate::visual_spec::{
    Arrow, Canvas, Diagnostic, Routing, Severity, Style, Units, VisualSpec, parse_spec,
};

use super::task::Task;
use super::{FORMAT, MAX_WORKSPACE_BYTES, WORKSPACE_VERSION};

/// A scene, where it came from, and every call that changed it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    /// The JSON Schema the document follows; ignored when read.
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Always `document-svg/workspace`.
    pub format: String,
    /// Always `1.0`.
    pub version: String,
    /// Raised by one with every accepted call.
    pub revision: u64,
    /// The scene as it is now.
    pub scene: VisualSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<Task>,
    /// Named states to come back to, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub snapshots: BTreeMap<String, Snapshot>,
    /// Remarks and judgements a person or a model wrote down. They are not
    /// measurements: the core computed none of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
    /// The state the log starts from.
    pub base: Base,
    /// Every accepted call since `base`, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<LogEntry>,
}

/// The state before the first logged call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Base {
    pub revision: u64,
    pub scene: VisualSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<Task>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub snapshots: BTreeMap<String, Snapshot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
    /// Set when this workspace was forked from another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<ForkOrigin>,
}

/// Where a fork started.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkOrigin {
    /// The revision of the workspace it was forked from.
    pub revision: u64,
    /// The snapshot it started from, when it did not start from the
    /// current scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    /// SHA-256 of the scene it started from.
    pub scene_sha256: String,
}

/// A named state of the scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    /// The revision the snapshot was taken at.
    pub revision: u64,
    pub scene: VisualSpec,
}

/// A remark someone wrote down, with who wrote it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// The revision the note was written at.
    pub revision: u64,
    pub actor: OriginType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub text: String,
    /// The element ids it is about.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<String>,
}

/// One accepted call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogEntry {
    /// The revision this call produced.
    pub revision: u64,
    pub actor: OriginType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub ops: Vec<Op>,
    /// SHA-256 of the scene after the call, as compact JSON.
    pub scene_sha256: String,
}

/// A call that changes the workspace: operations applied in order, all or
/// none, on the revision the caller last read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyRequest {
    /// The revision the caller read. Any other is a conflict.
    pub expected_revision: u64,
    /// The units every coordinate and length in `ops` is in. It must be the
    /// scene's own.
    pub units: Units,
    /// Who makes the change.
    pub actor: OriginType,
    /// A name for the person, model or rule, kept in the log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub ops: Vec<Op>,
}

/// One typed operation. Coordinates are canvas coordinates in the scene's
/// units, top-left origin, y down, also for elements inside a group: the
/// core turns them into the group-relative placement the scene stores.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// Add a rectangle (a `shape` with `shape: rect`).
    AddRect {
        id: String,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        /// A group to add it to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        /// A label inside the rectangle.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<Style>,
    },
    /// Add a text element. Without a size, it is as large as its text.
    AddText {
        id: String,
        x: f64,
        y: f64,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<Style>,
    },
    /// Add a straight line from one point to another, such as an auxiliary
    /// line. It is a `shape` with `shape: path`.
    AddLine {
        id: String,
        from: [f64; 2],
        to: [f64; 2],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<Style>,
    },
    /// Add a connector between two elements; it follows them when they move.
    Connect {
        id: String,
        from: String,
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arrow: Option<Arrow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        routing: Option<Routing>,
    },
    /// Put elements that share a parent into a new group, without moving
    /// them on the canvas. The group is invisible unless `style` says
    /// otherwise.
    Group {
        id: String,
        children: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<Style>,
    },
    /// Remove a group and put its children where it was, without moving
    /// them on the canvas.
    Ungroup {
        id: String,
    },
    /// Move an element, and a group with everything in it, by an offset.
    MoveBy {
        id: String,
        dx: f64,
        dy: f64,
    },
    /// Move an element's top-left corner to a canvas point.
    MoveTo {
        id: String,
        x: f64,
        y: f64,
    },
    /// Give an element a new size, keeping its top-left corner.
    Resize {
        id: String,
        width: f64,
        height: f64,
    },
    /// Remove an element with its children, and the connectors and
    /// relations that point at any of them.
    Remove {
        id: String,
    },
    SetText {
        id: String,
        text: String,
    },
    /// Lay style fields over an element's style.
    SetStyle {
        id: String,
        style: Style,
    },
    /// Keep the scene as it is now under a name, replacing one of that name.
    Snapshot {
        name: String,
    },
    /// Make a snapshot's scene the current scene again.
    Restore {
        name: String,
    },
    /// Set or clear the task.
    SetTask {
        #[serde(default)]
        task: Option<Task>,
    },
    /// Write down a remark or judgement. It is kept with the actor; it is
    /// not a measurement.
    Note {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        about: Vec<String>,
    },
}

impl Op {
    /// The `op` name, as in JSON.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::AddRect { .. } => "add_rect",
            Self::AddText { .. } => "add_text",
            Self::AddLine { .. } => "add_line",
            Self::Connect { .. } => "connect",
            Self::Group { .. } => "group",
            Self::Ungroup { .. } => "ungroup",
            Self::MoveBy { .. } => "move_by",
            Self::MoveTo { .. } => "move_to",
            Self::Resize { .. } => "resize",
            Self::Remove { .. } => "remove",
            Self::SetText { .. } => "set_text",
            Self::SetStyle { .. } => "set_style",
            Self::Snapshot { .. } => "snapshot",
            Self::Restore { .. } => "restore",
            Self::SetTask { .. } => "set_task",
            Self::Note { .. } => "note",
        }
    }

    /// The element ids the operation names.
    #[must_use]
    pub fn ids(&self) -> Vec<&str> {
        match self {
            Self::AddRect { id, .. }
            | Self::AddText { id, .. }
            | Self::AddLine { id, .. }
            | Self::Ungroup { id }
            | Self::MoveBy { id, .. }
            | Self::MoveTo { id, .. }
            | Self::Resize { id, .. }
            | Self::Remove { id }
            | Self::SetText { id, .. }
            | Self::SetStyle { id, .. } => vec![id],
            Self::Connect { id, from, to, .. } => vec![id, from, to],
            Self::Group { id, children, .. } => std::iter::once(id.as_str())
                .chain(children.iter().map(String::as_str))
                .collect(),
            Self::Note { about, .. } => about.iter().map(String::as_str).collect(),
            Self::Snapshot { .. } | Self::Restore { .. } | Self::SetTask { .. } => Vec::new(),
        }
    }
}

fn error(code: &'static str, path: impl Into<String>, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        severity: Severity::Error,
        code,
        path: path.into(),
        element: None,
        message: message.into(),
        hint: None,
    }
}

pub(crate) fn schema_error(problem: &serde_json::Error, hint: &'static str) -> Diagnostic {
    let mut diagnostic = error(
        "schema",
        format!("line {} column {}", problem.line(), problem.column()),
        problem.to_string(),
    );
    diagnostic.hint = Some(hint.to_owned());
    diagnostic
}

/// Reads a workspace document and checks that it is one: the format and
/// version, that the revision is the base's plus the number of logged
/// calls, and that the log's revisions follow each other.
pub fn parse_workspace(text: &str) -> Result<Workspace, Vec<Diagnostic>> {
    if text.len() > MAX_WORKSPACE_BYTES {
        return Err(vec![error(
            "limit-exceeded",
            "",
            format!(
                "the workspace is {} bytes; at most {MAX_WORKSPACE_BYTES} are read",
                text.len()
            ),
        )]);
    }
    let workspace: Workspace = serde_json::from_str(text.trim()).map_err(|problem| {
        vec![schema_error(
            &problem,
            "the document must follow schemas/workspace-1.0.schema.json",
        )]
    })?;
    let problems = workspace.check();
    if problems.is_empty() {
        Ok(workspace)
    } else {
        Err(problems)
    }
}

/// Reads a call: an [`ApplyRequest`] as JSON.
pub fn parse_request(text: &str) -> Result<ApplyRequest, Vec<Diagnostic>> {
    serde_json::from_str(text.trim()).map_err(|problem| {
        vec![schema_error(
            &problem,
            "a call is {\"expected_revision\": N, \"units\": \"px\", \"actor\": \"ai\", \"ops\": [{\"op\": ...}]}; see schemas/workspace-1.0.schema.json",
        )]
    })
}

impl Workspace {
    /// A workspace at revision 0 around `scene`, with an empty log.
    #[must_use]
    pub fn new(scene: VisualSpec, task: Option<Task>) -> Self {
        Self {
            schema: None,
            format: FORMAT.to_owned(),
            version: WORKSPACE_VERSION.to_owned(),
            revision: 0,
            scene: scene.clone(),
            task: task.clone(),
            snapshots: BTreeMap::new(),
            notes: Vec::new(),
            base: Base {
                revision: 0,
                scene,
                task,
                snapshots: BTreeMap::new(),
                notes: Vec::new(),
                forked_from: None,
            },
            log: Vec::new(),
        }
    }

    /// An empty scene of the given canvas size and units.
    #[must_use]
    pub fn blank(width: f64, height: f64, units: Units) -> Self {
        Self::new(
            VisualSpec {
                schema: None,
                version: crate::visual_spec::SPEC_VERSION.to_owned(),
                units,
                canvas: Canvas {
                    width,
                    height,
                    background: None,
                },
                theme: crate::visual_spec::Theme::default(),
                meta: crate::visual_spec::Meta::default(),
                assets: BTreeMap::new(),
                elements: Vec::new(),
                relations: Vec::new(),
                placement: BTreeMap::new(),
                data: None,
                extensions: BTreeMap::new(),
            },
            None,
        )
    }

    /// A workspace around a visual spec given as JSON text.
    pub fn from_scene_json(text: &str, task: Option<Task>) -> Result<Self, Vec<Diagnostic>> {
        Ok(Self::new(parse_spec(text)?, task))
    }

    /// The workspace as pretty-printed JSON, the form the command writes.
    pub fn to_json(&self) -> crate::Result<String> {
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    /// SHA-256 of the current scene as compact JSON.
    #[must_use]
    pub fn scene_sha256(&self) -> String {
        scene_sha256(&self.scene)
    }

    /// Problems that make the document unusable.
    fn check(&self) -> Vec<Diagnostic> {
        let mut problems = Vec::new();
        if self.format != FORMAT {
            problems.push(error(
                "schema",
                "/format",
                format!("format is {:?}, not {FORMAT:?}", self.format),
            ));
        }
        if self.version != WORKSPACE_VERSION {
            problems.push(error(
                "schema",
                "/version",
                format!(
                    "version {:?} is not read by this build; it reads {WORKSPACE_VERSION:?}",
                    self.version
                ),
            ));
        }
        let mut expected = self.base.revision;
        for (index, entry) in self.log.iter().enumerate() {
            expected += 1;
            if entry.revision != expected {
                problems.push(error(
                    "inconsistent-log",
                    format!("/log/{index}/revision"),
                    format!(
                        "log entry {index} says revision {}, but it follows revision {}",
                        entry.revision,
                        expected - 1
                    ),
                ));
            }
        }
        if self.revision != expected {
            problems.push(error(
                "inconsistent-log",
                "/revision",
                format!(
                    "the workspace says revision {}, but the base is at {} and the log holds {} call(s)",
                    self.revision,
                    self.base.revision,
                    self.log.len()
                ),
            ));
        }
        if let Some(last) = self.log.last()
            && last.scene_sha256 != self.scene_sha256()
        {
            problems.push(error(
                "inconsistent-log",
                "/scene",
                "the scene is not the one the last logged call produced; it was edited outside the workspace. Fork it to start a new log from it",
            ));
        }
        problems
    }

    /// A new workspace whose log starts here, from the current scene or
    /// from a snapshot, keeping the task, snapshots and notes. Its revision
    /// goes on from this one's.
    pub fn fork(&self, snapshot: Option<&str>) -> Result<Workspace, Diagnostic> {
        let scene = match snapshot {
            None => self.scene.clone(),
            Some(name) => self
                .snapshots
                .get(name)
                .ok_or_else(|| {
                    error(
                        "unknown-snapshot",
                        "/snapshots",
                        format!("there is no snapshot named {name:?}"),
                    )
                })?
                .scene
                .clone(),
        };
        let mut fork = Workspace::new(scene.clone(), self.task.clone());
        fork.revision = self.revision;
        fork.snapshots = self.snapshots.clone();
        fork.notes = self.notes.clone();
        fork.base = Base {
            revision: self.revision,
            scene: scene.clone(),
            task: self.task.clone(),
            snapshots: self.snapshots.clone(),
            notes: self.notes.clone(),
            forked_from: Some(ForkOrigin {
                revision: self.revision,
                snapshot: snapshot.map(str::to_owned),
                scene_sha256: scene_sha256(&scene),
            }),
        };
        Ok(fork)
    }

    /// The workspace as it was before its first logged call.
    #[must_use]
    pub fn at_base(&self) -> Workspace {
        Workspace {
            schema: self.schema.clone(),
            format: self.format.clone(),
            version: self.version.clone(),
            revision: self.base.revision,
            scene: self.base.scene.clone(),
            task: self.base.task.clone(),
            snapshots: self.base.snapshots.clone(),
            notes: self.base.notes.clone(),
            base: self.base.clone(),
            log: Vec::new(),
        }
    }
}

pub(crate) fn scene_sha256(scene: &VisualSpec) -> String {
    let text = serde_json::to_string(scene).unwrap_or_default();
    crate::sdk::manifest::sha256_hex(text.as_bytes())
}
