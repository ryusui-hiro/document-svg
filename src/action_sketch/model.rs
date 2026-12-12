//! The typed sketch contract: `RobotSketchDocument` 0.1.

use serde::{Deserialize, Serialize};

use crate::binding::model::ClockStatus;
use crate::ir::Matrix;

/// The `format` of a sketch.
pub const FORMAT: &str = "document-svg/robot-sketch";
/// The `format` of a sketch patch.
pub const PATCH_FORMAT: &str = "document-svg/robot-sketch-patch";
/// The `format` of a recording.
pub const RECORDING_FORMAT: &str = "document-svg/robot-sketch-recording";
/// The `schemaVersion` of sketches, patches and recordings this build reads
/// and writes.
pub const SCHEMA_VERSION: &str = "0.1";

/// Bounds a sketch is checked against. They are part of the contract: a
/// sketch that exceeds one is invalid, never truncated.
pub mod limits {
    /// Largest sketch, patch or recording read, in bytes.
    pub const MAX_DOCUMENT_BYTES: usize = 4 * 1024 * 1024;
    /// Most primitives in one sketch.
    pub const MAX_PRIMITIVES: usize = 512;
    /// Most relations in one sketch.
    pub const MAX_RELATIONS: usize = 1024;
    /// Most points of one path.
    pub const MAX_PATH_POINTS: usize = 1024;
    /// Longest id, in characters.
    pub const MAX_ID_CHARS: usize = 128;
    /// Longest label, in characters.
    pub const MAX_LABEL_CHARS: usize = 200;
    /// Longest instruction, in characters.
    pub const MAX_INSTRUCTION_CHARS: usize = 2000;
    /// Longest rationale summary, in characters.
    pub const MAX_RATIONALE_CHARS: usize = 500;
    /// Largest coordinate magnitude in any space.
    pub const MAX_COORDINATE: f64 = 1.0e7;
    /// Most operations in one patch.
    pub const MAX_PATCH_OPS: usize = 1024;
    /// Most events in one recording.
    pub const MAX_RECORDING_EVENTS: usize = 10_000;
}

/// A calibration or revision label written as a number or as text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RevisionLabel {
    Number(u64),
    Text(String),
}

impl RevisionLabel {
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            RevisionLabel::Number(number) => number.to_string(),
            RevisionLabel::Text(text) => text.clone(),
        }
    }
}

/// What the sketch was drawn on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceKind {
    /// A camera frame (an observation).
    CameraFrame,
    /// A frame rendered by a simulator.
    SimulatorFrame,
    /// A page of a document docsvg converted (work instructions, a
    /// procedure): background material, not an observation.
    DocumentPage,
    /// A drawing in its own user units (a floor plan, a layout).
    Drawing,
}

impl SourceKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            SourceKind::CameraFrame => "camera-frame",
            SourceKind::SimulatorFrame => "simulator-frame",
            SourceKind::DocumentPage => "document-page",
            SourceKind::Drawing => "drawing",
        }
    }

    /// Whether the source is an observation of the scene rather than a
    /// document about it.
    #[must_use]
    pub fn is_observation(self) -> bool {
        matches!(self, SourceKind::CameraFrame | SourceKind::SimulatorFrame)
    }
}

/// The bytes the sketch was drawn on, by content.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceRef {
    pub kind: SourceKind,
    /// `sha256:` and 64 lowercase hex digits of the image or document.
    pub content_hash: String,
    /// A file name, for people. Never used to identify the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// The SDK document id, for a document page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
    /// The SDK page id, for a document page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    /// The SDK display revision of the page, for a document page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_revision: Option<String>,
}

/// The fixed observation the plan refers to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservationRef {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_id: Option<String>,
    /// The optical frame of the camera (a name; resolving it is a frame
    /// adapter's job).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<String>,
    /// When the frame was captured, RFC 3339, in `clockDomain`.
    pub captured_at: String,
    /// When it was received by the recorder, RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received_at: Option<String>,
    /// The clock `capturedAt` was read from, such as a recording id or a
    /// host name. Times of different domains are not compared.
    pub clock_domain: String,
    #[serde(default)]
    pub clock_status: ClockStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u64>,
    /// Size of the source in the sketch's space: image pixels, page points
    /// or drawing units.
    pub width: f64,
    pub height: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration_revision: Option<RevisionLabel>,
}

/// One step of the display transform, applied in order to the canonical
/// image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ViewStep {
    /// Keep the rectangle `x, y, width, height` of the current picture.
    Crop {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    /// Stretch to `width` x `height`.
    Resize { width: f64, height: f64 },
    /// Fit inside `width` x `height` keeping the aspect ratio, centred, with
    /// bars on two sides.
    Letterbox { width: f64, height: f64 },
    /// Turn by quarter turns clockwise as shown (y down).
    Rotate { quarter_turns: i32 },
    /// Flip left-right (`horizontal`) or top-bottom (`vertical`).
    Mirror { axis: MirrorAxis },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MirrorAxis {
    Horizontal,
    Vertical,
}

/// How a preview is zoomed and panned: CSS pixels of the view times
/// `zoom`, minus `pan`, times `devicePixelRatio` are device pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ViewportState {
    pub zoom: f64,
    #[serde(default)]
    pub pan: [f64; 2],
    pub device_pixel_ratio: f64,
}

/// How the canonical source is shown. `displayAssetRevision` changes with
/// the background's content or its placement (crop, re-layout);
/// `viewportRevision` with zoom, pan and device pixel ratio only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DisplayState {
    pub display_asset_revision: u64,
    pub viewport_revision: u64,
    /// `[a, b, c, d, e, f]` from the sketch's space to view (CSS) pixels.
    pub image_to_view: Matrix,
    /// The steps `imageToView` was composed from, when recorded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<ViewStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<ViewportState>,
}

/// The coordinate space primitives are written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SpaceKind {
    /// Pixels of the canonical image, from its top-left corner, y down;
    /// `(0, 0)` is the corner of the first pixel, not its centre.
    ImagePixel,
    /// Points (1/72 inch) of an SDK page, top-left, y down.
    PagePt,
    /// The user units of a drawing (SVG), top-left, y down.
    DrawingUnit,
}

impl SpaceKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            SpaceKind::ImagePixel => "image-pixel",
            SpaceKind::PagePt => "page-pt",
            SpaceKind::DrawingUnit => "drawing-unit",
        }
    }

    /// The unit coordinates in this space are in.
    #[must_use]
    pub fn unit(self) -> &'static str {
        match self {
            SpaceKind::ImagePixel => "px",
            SpaceKind::PagePt => "pt",
            SpaceKind::DrawingUnit => "user-unit",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SpaceOrigin {
    #[default]
    TopLeft,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Space {
    pub kind: SpaceKind,
    #[serde(default)]
    pub origin: SpaceOrigin,
    /// When given, it must be the unit of `kind`: `px`, `pt` or
    /// `user-unit`. Metres are never a sketch space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// The type of a primitive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrimitiveKind {
    Box,
    Point,
    TranslationArrow,
    Path,
    RotationCue,
}

impl PrimitiveKind {
    pub const NAMES: [&'static str; 5] =
        ["box", "point", "translation-arrow", "path", "rotation-cue"];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            PrimitiveKind::Box => "box",
            PrimitiveKind::Point => "point",
            PrimitiveKind::TranslationArrow => "translation-arrow",
            PrimitiveKind::Path => "path",
            PrimitiveKind::RotationCue => "rotation-cue",
        }
    }

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "box" => PrimitiveKind::Box,
            "point" => PrimitiveKind::Point,
            "translation-arrow" => PrimitiveKind::TranslationArrow,
            "path" => PrimitiveKind::Path,
            "rotation-cue" => PrimitiveKind::RotationCue,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Axis::X => "x",
            Axis::Y => "y",
            Axis::Z => "z",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Turn {
    Cw,
    Ccw,
}

impl Turn {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Turn::Cw => "cw",
            Turn::Ccw => "ccw",
        }
    }
}

/// How far an object track across observations can be trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrackStatus {
    Tracked,
    /// The tracker cannot say this is the same object: the id is not
    /// carried over.
    Unresolved,
    Lost,
}

/// Who drew one primitive, when it differs from the sketch's provenance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrimitiveOrigin {
    Human,
    Model,
    Imported,
}

/// One box, point, arrow, path or rotation cue. Which fields a kind needs
/// is checked by validation, so the reason for a missing one is a code:
///
/// - `box`: `xyxy` (`[x0, y0, x1, y1]`, x0 <= x1, y0 <= y1);
/// - `point`: `xy`;
/// - `translation-arrow`: `fromPointId` and `toPointId`, or `from` and
///   `to`;
/// - `path`: `points` (two or more), optionally `closed`;
/// - `rotation-cue`: `center` or `centerPointId`, `axis`, `axisFrame` (the
///   frame the axis belongs to) and `direction`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Primitive {
    /// The editing id: what a patch names. Not an object identity.
    pub id: String,
    pub kind: PrimitiveKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xyxy: Option<[f64; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xy: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_point_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_point_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<[f64; 2]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center_point_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<Axis>,
    /// The frame `axis` belongs to. An image axis is never taken as a
    /// robot base axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_frame: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Turn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle_deg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The identity of a tracked object across observations, apart from
    /// the editing id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_track_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_status: Option<TrackStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<PrimitiveOrigin>,
    /// As the producer gave it; not a probability unless it says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
}

impl Primitive {
    /// An empty primitive of `kind`, to fill in.
    #[must_use]
    pub fn new(id: impl Into<String>, kind: PrimitiveKind) -> Self {
        Self {
            id: id.into(),
            kind,
            xyxy: None,
            xy: None,
            from_point_id: None,
            to_point_id: None,
            from: None,
            to: None,
            points: None,
            closed: None,
            center: None,
            center_point_id: None,
            axis: None,
            axis_frame: None,
            direction: None,
            angle_deg: None,
            label: None,
            object_track_id: None,
            track_status: None,
            origin: None,
            confidence: None,
        }
    }

    #[must_use]
    pub fn boxed(id: impl Into<String>, xyxy: [f64; 4]) -> Self {
        Self {
            xyxy: Some(xyxy),
            ..Self::new(id, PrimitiveKind::Box)
        }
    }

    #[must_use]
    pub fn point(id: impl Into<String>, xy: [f64; 2]) -> Self {
        Self {
            xy: Some(xy),
            ..Self::new(id, PrimitiveKind::Point)
        }
    }

    /// An arrow between two point primitives.
    #[must_use]
    pub fn arrow_between(
        id: impl Into<String>,
        from: impl Into<String>,
        to: impl Into<String>,
    ) -> Self {
        Self {
            from_point_id: Some(from.into()),
            to_point_id: Some(to.into()),
            ..Self::new(id, PrimitiveKind::TranslationArrow)
        }
    }
}

/// The meaning layer between primitives. Which relations an executor may
/// act on is limited by the adapter's capability profile; none is guessed
/// from the drawing. An `avoid` region is not a guaranteed collision-free
/// area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RelationKind {
    PartOf,
    MoveTo,
    Avoid,
    Inspect,
}

impl RelationKind {
    pub const NAMES: [&'static str; 4] = ["part-of", "move-to", "avoid", "inspect"];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            RelationKind::PartOf => "part-of",
            RelationKind::MoveTo => "move-to",
            RelationKind::Avoid => "avoid",
            RelationKind::Inspect => "inspect",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Relation {
    pub id: String,
    pub kind: RelationKind,
    pub from: String,
    pub to: String,
}

/// Whether an intent has been resolved beyond the image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IntentResolution {
    /// Only image (or page) coordinates: enough for a policy that takes
    /// the image, never for a Cartesian executor.
    ImageOnly,
    /// A frame adapter resolved it to a physical frame.
    FrameResolved,
}

/// What the sketch asks for. Free text is an instruction to show and pass
/// on, never a command; the model's private reasoning is not part of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Intent {
    pub operation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_ref: Option<String>,
    pub resolution: IntentResolution,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction: Option<String>,
    /// A short summary of why, for review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
}

/// Who made this revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProvenanceKind {
    /// A person drew it.
    HumanDrawn,
    /// A person edited an earlier revision.
    HumanEdit,
    /// A model proposed it; a person has not confirmed it unless `review`
    /// says so.
    ModelProposed,
    /// Read back from a hand-edited SVG.
    ImportedSvg,
    /// Taken from a recording.
    Recorded,
    /// Produced by a simulator.
    Simulator,
}

impl ProvenanceKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ProvenanceKind::HumanDrawn => "human-drawn",
            ProvenanceKind::HumanEdit => "human-edit",
            ProvenanceKind::ModelProposed => "model-proposed",
            ProvenanceKind::ImportedSvg => "imported-svg",
            ProvenanceKind::Recorded => "recorded",
            ProvenanceKind::Simulator => "simulator",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Provenance {
    pub kind: ProvenanceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

/// Whether a person has confirmed the plan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewStatus {
    #[default]
    Proposed,
    Confirmed,
    Rejected,
}

impl ReviewStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ReviewStatus::Proposed => "proposed",
            ReviewStatus::Confirmed => "confirmed",
            ReviewStatus::Rejected => "rejected",
        }
    }
}

/// A person's decision on one revision's content. It counts only while
/// `planRevision` and `contentHash` are the sketch's own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Review {
    #[serde(default)]
    pub status: ReviewStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The times kept apart from the observation's capture time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Times {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_requested_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_received_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_requested_at: Option<String>,
}

impl Times {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self == &Times::default()
    }
}

/// A `RobotSketchDocument` 0.1: what the sketch points at, on which
/// observation, in which space, by whom, at which plan revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RobotSketch {
    pub format: String,
    pub schema_version: String,
    pub session_id: String,
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    pub sketch_id: String,
    pub plan_revision: u64,
    /// The fixed observation the plan rests on; `observation.id`.
    pub reference_observation_id: String,
    pub source: SourceRef,
    pub observation: ObservationRef,
    pub display: DisplayState,
    pub space: Space,
    pub primitives: Vec<Primitive>,
    #[serde(default)]
    pub relations: Vec<Relation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<Intent>,
    pub provenance: Provenance,
    #[serde(default)]
    pub review: Review,
    #[serde(default, skip_serializing_if = "Times::is_empty")]
    pub times: Times,
}

impl RobotSketch {
    #[must_use]
    pub fn primitive(&self, id: &str) -> Option<&Primitive> {
        self.primitives.iter().find(|primitive| primitive.id == id)
    }

    #[must_use]
    pub fn relation(&self, id: &str) -> Option<&Relation> {
        self.relations.iter().find(|relation| relation.id == id)
    }

    /// The sketch as JSON with two-space indentation.
    ///
    /// # Errors
    ///
    /// Never for a sketch read by this crate.
    pub fn to_json(&self) -> serde_json::Result<String> {
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    /// Where the anchor of a primitive is: a box's centre, a point, an
    /// arrow's start, a path's first point, a cue's centre.
    #[must_use]
    pub fn anchor(&self, id: &str) -> Option<[f64; 2]> {
        let primitive = self.primitive(id)?;
        match primitive.kind {
            PrimitiveKind::Box => primitive
                .xyxy
                .map(|[x0, y0, x1, y1]| [(x0 + x1) / 2.0, (y0 + y1) / 2.0]),
            PrimitiveKind::Point => primitive.xy,
            PrimitiveKind::TranslationArrow => self.arrow_ends(primitive).map(|(from, _)| from),
            PrimitiveKind::Path => primitive
                .points
                .as_ref()
                .and_then(|points| points.first().copied()),
            PrimitiveKind::RotationCue => self.cue_center(primitive),
        }
    }

    /// The ends of an arrow: its own `from`/`to`, or the points it names.
    #[must_use]
    pub fn arrow_ends(&self, arrow: &Primitive) -> Option<([f64; 2], [f64; 2])> {
        let end = |literal: Option<[f64; 2]>, reference: &Option<String>| {
            literal.or_else(|| {
                reference
                    .as_deref()
                    .and_then(|id| self.primitive(id))
                    .filter(|point| point.kind == PrimitiveKind::Point)
                    .and_then(|point| point.xy)
            })
        };
        Some((
            end(arrow.from, &arrow.from_point_id)?,
            end(arrow.to, &arrow.to_point_id)?,
        ))
    }

    /// The centre of a rotation cue.
    #[must_use]
    pub fn cue_center(&self, cue: &Primitive) -> Option<[f64; 2]> {
        cue.center.or_else(|| {
            cue.center_point_id
                .as_deref()
                .and_then(|id| self.primitive(id))
                .and_then(|point| point.xy)
        })
    }
}
