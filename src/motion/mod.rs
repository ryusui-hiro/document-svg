//! Editable motion for still SVG assets: a logo that assembles itself, an
//! icon with idle, success and error states, a caption bar that slides in.
//!
//! Three things are kept apart. The **asset** is a still SVG. The **motion**
//! ([`Motion`], written as JSON against `schemas/motion-1.0.schema.json`)
//! binds element ids of the asset to translate, rotate, scale and opacity
//! keyframes with easing. The **app states** (`idle`, `success`, ...) are
//! named clips of that motion between which the host moves with explicit
//! events ([`Player`]); nothing in the SVG is run to raise them. Recolouring
//! the asset ([`recolor`]) or replacing its text ([`replace_text`]) keeps the
//! ids, so the bindings hold; [`validate`] reports a binding whose id is gone
//! after an asset was swapped or its ids changed.
//!
//! One evaluation is used everywhere. [`export_svg`] writes the motion as
//! SMIL animation into a copy of the asset, which a browser plays; frames
//! ([`render_frames`]) are drawn from that same file by
//! [`crate::timeline::Scene`], the evaluator `docsvg media` and
//! `check --at` use, so a preview and a drawn frame agree. [`sample`] reads
//! the values directly from the keyframes with the same boundary rules and
//! easing curves. Nothing depends on the wall clock or on random numbers.
//!
//! [`export_lottie`] writes the supported subset as Lottie JSON. What either
//! export leaves out or turns into a still is listed in its report; neither
//! claims to reproduce the asset in full. Model-generated motion goes through
//! the [`adapter::MotionAdapter`] interface: the core only validates what an
//! adapter proposes.
//!
//! [`video`] answers a video reader's requests (an interval, a frame rate, a
//! size and a crop) with frames drawn at their exact seconds and the
//! interval's sound, without encoding a video.

pub mod adapter;
mod asset;
pub mod fit;
mod lottie;
mod smil;
pub mod video;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

pub(crate) use asset::{Action as TagAction, rewrite as rewrite_tags};
pub use asset::{AssetInfo, recolor, replace_text};
pub use lottie::export_lottie;
pub use smil::export_svg;

/// The version of the motion format this module reads and writes.
pub const VERSION: &str = "1.0";
/// Where the JSON Schema of [`VERSION`] is published.
pub const SCHEMA_ID: &str =
    "https://ryusui-hiro.github.io/document-svg/schemas/motion-1.0.schema.json";
/// The JSON Schema of [`VERSION`].
pub const SCHEMA: &str = include_str!("../../schemas/motion-1.0.schema.json");
/// The `schema` name of the frame index `docsvg motion frames --index` writes.
pub const FRAME_INDEX_SCHEMA_NAME: &str = "document-svg/motion-frame-index";
/// The `schema_version` of that frame index.
pub const FRAME_INDEX_VERSION: &str = "1.0";
/// The JSON Schema of that frame index (`frames.index.json`).
pub const FRAME_INDEX_SCHEMA: &str =
    include_str!("../../schemas/motion-frame-index-1.0.schema.json");

// ------------------------------------------------------------------ format

/// A motion document: bindings of asset element ids, and app states made of
/// keyframe tracks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Motion {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Always [`VERSION`].
    pub motion: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<AssetRef>,
    pub time_base: TimeBase,
    pub units: Units,
    /// Frames per second for drawn frames and Lottie.
    #[serde(default = "default_fps")]
    pub fps: f64,
    /// Element id to what moves about which point.
    pub bindings: BTreeMap<String, Binding>,
    pub initial: String,
    pub states: BTreeMap<String, State>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<Transition>,
}

fn default_fps() -> f64 {
    30.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimeBase {
    Seconds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeUnit {
    #[serde(rename = "s")]
    Seconds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LengthUnit {
    #[serde(rename = "user")]
    User,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AngleUnit {
    #[serde(rename = "deg")]
    Degrees,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Units {
    pub time: TimeUnit,
    pub length: LengthUnit,
    pub angle: AngleUnit,
}

impl Default for Units {
    fn default() -> Self {
        Self {
            time: TimeUnit::Seconds,
            length: LengthUnit::User,
            angle: AngleUnit::Degrees,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    #[serde(default, skip_serializing_if = "Origin::is_zero")]
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// The point an element turns and scales about.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Origin {
    Point([f64; 2]),
    Keyword(OriginKeyword),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OriginKeyword {
    Center,
}

impl Default for Origin {
    fn default() -> Self {
        Self::Point([0.0, 0.0])
    }
}

impl Origin {
    fn is_zero(&self) -> bool {
        *self == Self::Point([0.0, 0.0])
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub duration: f64,
    #[serde(default, rename = "loop")]
    pub looping: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Track {
    pub target: String,
    pub property: Property,
    pub keyframes: Vec<Keyframe>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Property {
    Translate,
    Rotate,
    Scale,
    Opacity,
}

impl Property {
    pub fn name(self) -> &'static str {
        match self {
            Self::Translate => "translate",
            Self::Rotate => "rotate",
            Self::Scale => "scale",
            Self::Opacity => "opacity",
        }
    }

    fn is_transform(self) -> bool {
        self != Self::Opacity
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keyframe {
    pub time: f64,
    pub value: KeyValue,
    #[serde(default, skip_serializing_if = "Easing::is_linear")]
    pub easing: Easing,
}

/// A keyframe value: one number, or an x, y pair.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum KeyValue {
    Number(f64),
    Pair([f64; 2]),
}

impl KeyValue {
    /// The value as an x, y pair: a number stands for both (scale), and
    /// rotate and opacity read the first.
    fn pair(self) -> [f64; 2] {
        match self {
            Self::Number(n) => [n, n],
            Self::Pair(p) => p,
        }
    }
}

/// How a value moves from one keyframe to the next.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Easing {
    Named(EasingName),
    Curve(CubicBezier),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EasingName {
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    Hold,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CubicBezier {
    pub cubic_bezier: [f64; 4],
}

impl Default for Easing {
    fn default() -> Self {
        Self::Named(EasingName::Linear)
    }
}

impl Easing {
    fn is_linear(&self) -> bool {
        *self == Self::Named(EasingName::Linear)
    }

    /// The curve as x1, y1, x2, y2, or `None` for hold.
    pub fn curve(&self) -> Option<[f64; 4]> {
        Some(match self {
            Self::Named(EasingName::Linear) => [0.0, 0.0, 1.0, 1.0],
            Self::Named(EasingName::Ease) => [0.25, 0.1, 0.25, 1.0],
            Self::Named(EasingName::EaseIn) => [0.42, 0.0, 1.0, 1.0],
            Self::Named(EasingName::EaseOut) => [0.0, 0.0, 0.58, 1.0],
            Self::Named(EasingName::EaseInOut) => [0.42, 0.0, 0.58, 1.0],
            Self::Named(EasingName::Hold) => return None,
            Self::Curve(c) => c.cubic_bezier,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    pub from: String,
    pub event: String,
    pub to: String,
}

impl Motion {
    /// Read a motion document. Only the shape is checked here; [`validate`]
    /// checks it against an asset and the limits.
    pub fn from_json(text: &str) -> Result<Self, MotionError> {
        if text.len() > Limits::default().max_motion_bytes {
            return Err(MotionError::Limit(format!(
                "the motion is {} bytes; at most {} are read",
                text.len(),
                Limits::default().max_motion_bytes
            )));
        }
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| MotionError::Format(e.to_string()))?;
        match value.get("motion").and_then(|v| v.as_str()) {
            Some(VERSION) => {}
            Some(other) => {
                return Err(MotionError::Format(format!(
                    "motion version {other:?} is not read; this build reads {VERSION}"
                )));
            }
            None => {
                return Err(MotionError::Format(
                    "a motion document names its version in \"motion\": \"1.0\"".into(),
                ));
            }
        }
        serde_json::from_value(value).map_err(|e| MotionError::Format(e.to_string()))
    }

    /// The document as indented JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// An empty motion for the given bindings, with one state.
    pub fn new(initial: &str, duration: f64, looping: bool) -> Self {
        let mut states = BTreeMap::new();
        states.insert(
            initial.to_string(),
            State {
                duration,
                looping,
                next: None,
                tracks: Vec::new(),
            },
        );
        Self {
            schema: Some(SCHEMA_ID.into()),
            motion: VERSION.into(),
            asset: None,
            time_base: TimeBase::Seconds,
            units: Units::default(),
            fps: default_fps(),
            bindings: BTreeMap::new(),
            initial: initial.into(),
            states,
            transitions: Vec::new(),
        }
    }

    /// The state named `name`, or the initial state for `None`.
    pub fn state(&self, name: Option<&str>) -> Result<(&str, &State), MotionError> {
        let name = name.unwrap_or(&self.initial);
        self.states
            .get_key_value(name)
            .map(|(k, v)| (k.as_str(), v))
            .ok_or_else(|| {
                MotionError::Invalid(format!(
                    "no state {name:?}; the motion has {}",
                    self.states.keys().cloned().collect::<Vec<_>>().join(", ")
                ))
            })
    }

    // ------------------------------------------------------------ edits

    /// Play `factor` times as fast: every duration and keyframe time is
    /// divided by it. The keyframe values stay.
    pub fn set_speed(&mut self, factor: f64) -> Result<(), MotionError> {
        if !(factor.is_finite() && factor > 0.0) {
            return Err(MotionError::Invalid(
                "speed is a factor above 0, such as 0.5 or 2".into(),
            ));
        }
        for state in self.states.values_mut() {
            state.duration /= factor;
            for track in &mut state.tracks {
                for key in &mut track.keyframes {
                    key.time /= factor;
                }
            }
        }
        Ok(())
    }

    /// Make the motion `factor` times as large: translations and rotations
    /// are multiplied by it and scales move `factor` times as far from 1.
    /// Opacity is not a motion and stays. `targets` limits the change to
    /// those bindings; empty means all.
    pub fn set_amplitude(&mut self, factor: f64, targets: &[&str]) -> Result<(), MotionError> {
        if !factor.is_finite() || factor < 0.0 {
            return Err(MotionError::Invalid(
                "amplitude is a factor of 0 or more, such as 0.5 or 2".into(),
            ));
        }
        for state in self.states.values_mut() {
            for track in &mut state.tracks {
                if !targets.is_empty() && !targets.contains(&track.target.as_str()) {
                    continue;
                }
                for key in &mut track.keyframes {
                    key.value = match (track.property, key.value) {
                        (Property::Translate | Property::Rotate, KeyValue::Number(n)) => {
                            KeyValue::Number(n * factor)
                        }
                        (Property::Translate | Property::Rotate, KeyValue::Pair([x, y])) => {
                            KeyValue::Pair([x * factor, y * factor])
                        }
                        (Property::Scale, KeyValue::Number(n)) => {
                            KeyValue::Number(1.0 + (n - 1.0) * factor)
                        }
                        (Property::Scale, KeyValue::Pair([x, y])) => {
                            KeyValue::Pair([1.0 + (x - 1.0) * factor, 1.0 + (y - 1.0) * factor])
                        }
                        (Property::Opacity, value) => value,
                    };
                }
            }
        }
        Ok(())
    }

    /// The id of a bound element changed in the asset: move its binding and
    /// tracks to the new id.
    pub fn rename_target(&mut self, from: &str, to: &str) -> Result<(), MotionError> {
        let binding = self
            .bindings
            .remove(from)
            .ok_or_else(|| MotionError::Invalid(format!("no binding {from:?}")))?;
        self.bindings.insert(to.to_string(), binding);
        for state in self.states.values_mut() {
            for track in &mut state.tracks {
                if track.target == from {
                    track.target = to.to_string();
                }
            }
        }
        Ok(())
    }
}

/// Changes made for one export or set of frames, without editing files:
/// speed and amplitude of the motion, colours and text of the asset.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edits {
    pub speed: Option<f64>,
    pub amplitude: Option<f64>,
    /// Colour pairs, from and to.
    pub recolor: Vec<(String, String)>,
    /// Element id and the words it should say.
    pub text: Vec<(String, String)>,
}

impl Edits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `motion` and `asset` with the edits made, and what each changed.
    pub fn apply(
        &self,
        motion: &Motion,
        asset: &str,
    ) -> Result<(Motion, String, Vec<String>), MotionError> {
        let mut motion = motion.clone();
        let mut asset = asset.to_string();
        let mut notes = Vec::new();
        if let Some(speed) = self.speed {
            motion.set_speed(speed)?;
            notes.push(format!("played {speed} times as fast"));
        }
        if let Some(amplitude) = self.amplitude {
            motion.set_amplitude(amplitude, &[])?;
            notes.push(format!("moves {amplitude} times as far"));
        }
        for (from, to) in &self.recolor {
            let (recoloured, count) = recolor(&asset, from, to)?;
            asset = recoloured;
            notes.push(format!("{count} use(s) of {from} recoloured {to}"));
        }
        for (id, text) in &self.text {
            asset = replace_text(&asset, id, text)?;
            notes.push(format!("#{id} now says {text:?}"));
        }
        Ok((motion, asset, notes))
    }
}

// ------------------------------------------------------------------ errors

#[derive(Debug, PartialEq)]
pub enum MotionError {
    /// The JSON is not a motion document.
    Format(String),
    /// The document or a request breaks a rule of the format.
    Invalid(String),
    /// A limit on duration, frames, size or memory.
    Limit(String),
    /// The caller cancelled.
    Cancelled,
    /// The asset or a frame could not be read or drawn.
    Render(String),
}

impl std::fmt::Display for MotionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Format(why) => write!(f, "not a motion document: {why}"),
            Self::Invalid(why) | Self::Limit(why) | Self::Render(why) => f.write_str(why),
            Self::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for MotionError {}

// ------------------------------------------------------------------ limits

/// Caps on what one call reads, evaluates and draws.
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    /// Longest state, in seconds.
    pub max_duration: f64,
    pub max_fps: f64,
    /// Most frames one call draws.
    pub max_frames: usize,
    pub max_tracks: usize,
    /// Most keyframes in all tracks together.
    pub max_keyframes: usize,
    /// Largest frame side, in pixels.
    pub max_dimension: u32,
    /// Most pixels in one frame.
    pub max_pixels: u64,
    /// Estimated memory one frame may take: its pixels and the SVG drawn.
    pub max_memory_bytes: u64,
    pub max_asset_bytes: usize,
    pub max_motion_bytes: usize,
    /// Largest export written.
    pub max_output_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_duration: 600.0,
            max_fps: 120.0,
            max_frames: 3_600,
            max_tracks: 4_096,
            max_keyframes: 100_000,
            max_dimension: 8_192,
            max_pixels: 16_777_216,
            max_memory_bytes: 512 * 1024 * 1024,
            max_asset_bytes: 32 * 1024 * 1024,
            max_motion_bytes: 4 * 1024 * 1024,
            max_output_bytes: 64 * 1024 * 1024,
        }
    }
}

/// A flag another thread can set to stop a long call between frames or
/// steps. Clones share the flag.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    fn check(&self) -> Result<(), MotionError> {
        if self.is_cancelled() {
            Err(MotionError::Cancelled)
        } else {
            Ok(())
        }
    }
}

// -------------------------------------------------------------- validation

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// One finding about a motion and its asset.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Issue {
    pub severity: Severity,
    /// A short code such as `unresolved-id`.
    pub code: &'static str,
    /// Where in the motion, as a JSON pointer.
    pub path: String,
    pub message: String,
}

/// What [`validate`] found.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Validation {
    /// Bindings whose id is in the asset.
    pub resolved: Vec<String>,
    /// Bindings whose id is not: renamed or removed in the asset, or a
    /// different asset.
    pub unresolved: Vec<String>,
    pub issues: Vec<Issue>,
}

impl Validation {
    /// No errors (warnings may remain).
    pub fn ok(&self) -> bool {
        !self.issues.iter().any(|i| i.severity == Severity::Error)
    }

    fn error(&mut self, code: &'static str, path: impl Into<String>, message: impl Into<String>) {
        self.issues.push(Issue {
            severity: Severity::Error,
            code,
            path: path.into(),
            message: message.into(),
        });
    }

    fn warn(&mut self, code: &'static str, path: impl Into<String>, message: impl Into<String>) {
        self.issues.push(Issue {
            severity: Severity::Warning,
            code,
            path: path.into(),
            message: message.into(),
        });
    }

    /// The errors as one message, for refusing to go on.
    pub fn summary(&self) -> String {
        self.issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .map(|i| format!("{} {}: {}", i.code, i.path, i.message))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Elements a transform or opacity cannot move.
const UNMOVABLE: &[&str] = &[
    "defs",
    "linearGradient",
    "radialGradient",
    "stop",
    "pattern",
    "clipPath",
    "mask",
    "filter",
    "marker",
    "symbol",
    "style",
    "script",
    "title",
    "desc",
    "metadata",
    "tspan",
    "textPath",
];

/// Check `motion` against the SVG `asset` and `limits`: the version, every
/// time and value, the states and transitions, and that every bound id is in
/// the asset as something that can move. Scripts and event handlers in the
/// asset are reported; they are never run, and exports leave them out.
pub fn validate(motion: &Motion, asset: &str, limits: &Limits) -> Validation {
    let mut report = Validation::default();
    validate_motion(motion, limits, &mut report);
    if asset.len() > limits.max_asset_bytes {
        report.error(
            "limit",
            "",
            format!(
                "the asset is {} bytes; at most {} are read",
                asset.len(),
                limits.max_asset_bytes
            ),
        );
        return report;
    }
    let info = match AssetInfo::read(asset) {
        Ok(info) => info,
        Err(why) => {
            report.error("asset", "", format!("the asset does not parse: {why}"));
            return report;
        }
    };
    for id in &info.duplicate_ids {
        if motion.bindings.contains_key(id) {
            report.error(
                "duplicate-id",
                format!("/bindings/{}", pointer(id)),
                format!("the asset uses the id {id:?} more than once, so the binding is ambiguous"),
            );
        }
    }
    for (id, binding) in &motion.bindings {
        let path = format!("/bindings/{}", pointer(id));
        match info.elements.get(id) {
            None => {
                report.unresolved.push(id.clone());
                report.error(
                    "unresolved-id",
                    path,
                    format!(
                        "no element has the id {id:?}: it was renamed or removed, or this is a different asset{}",
                        suggestion(id, info.elements.keys())
                    ),
                );
            }
            Some(element) => {
                report.resolved.push(id.clone());
                if UNMOVABLE.contains(&element.name.as_str()) {
                    report.error(
                        "unmovable",
                        path.clone(),
                        format!(
                            "#{id} is a <{}>, which transform and opacity do not move; bind the shape or group that draws it",
                            element.name
                        ),
                    );
                } else if element.in_defs {
                    report.warn(
                        "in-defs",
                        path.clone(),
                        format!("#{id} is inside <defs>: it moves wherever it is used"),
                    );
                } else if element.name == "svg" && element.depth == 0 {
                    report.warn(
                        "root",
                        path.clone(),
                        "the root <svg> is bound; bind a group inside it, which every player moves",
                    );
                }
                if binding.origin == Origin::Keyword(OriginKeyword::Center) && element.has_text {
                    report.warn(
                        "origin-text",
                        format!("{path}/origin"),
                        format!(
                            "#{id} holds text, so its centre depends on the fonts present when it is exported; give the origin as numbers for the same result everywhere"
                        ),
                    );
                }
            }
        }
    }
    if info.scripts > 0 || !info.handlers.is_empty() {
        report.warn(
            "asset-script",
            "",
            format!(
                "the asset has {} script(s) and {} event handler attribute(s){}: they are never run, and exports leave them out. Host events drive state changes",
                info.scripts,
                info.handlers.len(),
                if info.handlers.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", info.handlers.join(", "))
                }
            ),
        );
    }
    if info.animations > 0 {
        report.warn(
            "asset-animation",
            "",
            format!(
                "the asset carries {} SMIL animation element(s) of its own; exports replace them with this motion",
                info.animations
            ),
        );
    }
    if info.css_keyframes {
        report.warn(
            "asset-css-animation",
            "",
            "the asset animates with CSS @keyframes, which keep playing beside this motion in a browser; Lottie leaves them out",
        );
    }
    if let Some(expected) = motion.asset.as_ref().and_then(|a| a.sha256.as_deref()) {
        let actual = sha256_hex(asset.as_bytes());
        if !expected.eq_ignore_ascii_case(&actual) {
            report.warn(
                "asset-swapped",
                "/asset/sha256",
                format!(
                    "the asset is not the file the motion was written for (sha256 {actual}); {} of {} binding(s) resolve",
                    report.resolved.len(),
                    motion.bindings.len()
                ),
            );
        }
    }
    report
}

fn validate_motion(motion: &Motion, limits: &Limits, report: &mut Validation) {
    if motion.motion != VERSION {
        report.error(
            "version",
            "/motion",
            format!(
                "version {:?} is not read; this build reads {VERSION}",
                motion.motion
            ),
        );
    }
    if !(motion.fps.is_finite() && motion.fps > 0.0 && motion.fps <= limits.max_fps) {
        report.error(
            "limit",
            "/fps",
            format!("fps is above 0 and at most {}", limits.max_fps),
        );
    }
    if motion.bindings.is_empty() {
        report.error("bindings", "/bindings", "nothing is bound to move");
    }
    for (id, binding) in &motion.bindings {
        if id.is_empty() || id.contains(char::is_whitespace) || id.starts_with('#') {
            report.error(
                "bindings",
                format!("/bindings/{}", pointer(id)),
                "a binding is an element id as written in the asset, without # or spaces",
            );
        }
        if let Origin::Point(p) = binding.origin
            && p.iter().any(|n| !n.is_finite())
        {
            report.error(
                "value",
                format!("/bindings/{}/origin", pointer(id)),
                "the origin is two finite numbers",
            );
        }
    }
    if !motion.states.contains_key(&motion.initial) {
        report.error(
            "state",
            "/initial",
            format!("the initial state {:?} is not in states", motion.initial),
        );
    }
    let mut tracks = 0usize;
    let mut keyframes = 0usize;
    for (name, state) in &motion.states {
        let base = format!("/states/{}", pointer(name));
        if !(state.duration.is_finite() && state.duration > 0.0) {
            report.error(
                "time",
                format!("{base}/duration"),
                "the duration is a number of seconds above 0",
            );
        } else if state.duration > limits.max_duration {
            report.error(
                "limit",
                format!("{base}/duration"),
                format!(
                    "the state runs {} s; at most {} s",
                    state.duration, limits.max_duration
                ),
            );
        }
        if let Some(next) = &state.next {
            if state.looping {
                report.warn(
                    "state",
                    format!("{base}/next"),
                    "a looping state never ends, so next is not reached",
                );
            }
            if !motion.states.contains_key(next) {
                report.error(
                    "state",
                    format!("{base}/next"),
                    format!("no state {next:?}"),
                );
            }
        }
        let mut seen: BTreeMap<(&str, Property), usize> = BTreeMap::new();
        for (t, track) in state.tracks.iter().enumerate() {
            tracks += 1;
            keyframes += track.keyframes.len();
            let path = format!("{base}/tracks/{t}");
            if !motion.bindings.contains_key(&track.target) {
                report.error(
                    "target",
                    format!("{path}/target"),
                    format!(
                        "{:?} is not in bindings; bind the element id first",
                        track.target
                    ),
                );
            }
            if let Some(first) = seen.insert((track.target.as_str(), track.property), t) {
                report.error(
                    "track",
                    path.clone(),
                    format!(
                        "#{} already has a {} track ({base}/tracks/{first}); one track per property",
                        track.target,
                        track.property.name()
                    ),
                );
            }
            if track.keyframes.is_empty() {
                report.error("keyframes", format!("{path}/keyframes"), "no keyframes");
            }
            let mut last = f64::NEG_INFINITY;
            for (k, key) in track.keyframes.iter().enumerate() {
                let kpath = format!("{path}/keyframes/{k}");
                if !key.time.is_finite() || key.time < 0.0 || key.time > state.duration {
                    report.error(
                        "time",
                        format!("{kpath}/time"),
                        format!(
                            "a keyframe time is from 0 to the duration ({} s)",
                            state.duration
                        ),
                    );
                } else if key.time <= last {
                    report.error(
                        "time",
                        format!("{kpath}/time"),
                        "keyframe times rise strictly; two keyframes at one time are one keyframe",
                    );
                }
                last = key.time;
                check_value(track.property, key.value, &kpath, report);
                if let Easing::Curve(c) = key.easing
                    && c.cubic_bezier
                        .iter()
                        .any(|n| !(n.is_finite() && (0.0..=1.0).contains(n)))
                {
                    report.error(
                        "easing",
                        format!("{kpath}/easing"),
                        "cubicBezier is four numbers from 0 to 1; SMIL cannot carry a curve that overshoots",
                    );
                }
            }
        }
    }
    if tracks > limits.max_tracks {
        report.error(
            "limit",
            "/states",
            format!("{tracks} tracks; at most {}", limits.max_tracks),
        );
    }
    if keyframes > limits.max_keyframes {
        report.error(
            "limit",
            "/states",
            format!("{keyframes} keyframes; at most {}", limits.max_keyframes),
        );
    }
    for (i, transition) in motion.transitions.iter().enumerate() {
        let path = format!("/transitions/{i}");
        if transition.from != "*" && !motion.states.contains_key(&transition.from) {
            report.error(
                "state",
                format!("{path}/from"),
                format!("no state {:?}", transition.from),
            );
        }
        if !motion.states.contains_key(&transition.to) {
            report.error(
                "state",
                format!("{path}/to"),
                format!("no state {:?}", transition.to),
            );
        }
        if transition.event.trim().is_empty() {
            report.error("state", format!("{path}/event"), "an event has a name");
        }
    }
}

fn check_value(property: Property, value: KeyValue, path: &str, report: &mut Validation) {
    let finite = match value {
        KeyValue::Number(n) => n.is_finite(),
        KeyValue::Pair([x, y]) => x.is_finite() && y.is_finite(),
    };
    if !finite {
        report.error(
            "value",
            format!("{path}/value"),
            "values are finite numbers",
        );
        return;
    }
    match (property, value) {
        (Property::Translate, KeyValue::Number(_)) => report.error(
            "value",
            format!("{path}/value"),
            "translate is an [x, y] pair",
        ),
        (Property::Rotate | Property::Opacity, KeyValue::Pair(_)) => report.error(
            "value",
            format!("{path}/value"),
            format!("{} is one number", property.name()),
        ),
        (Property::Opacity, KeyValue::Number(n)) if !(0.0..=1.0).contains(&n) => {
            report.error("value", format!("{path}/value"), "opacity is from 0 to 1")
        }
        _ => {}
    }
}

/// `text` escaped for a JSON pointer.
fn pointer(text: &str) -> String {
    text.replace('~', "~0").replace('/', "~1")
}

/// ", did you mean #x?" for the asset id closest to `id`, if one is close.
fn suggestion<'a>(id: &str, ids: impl Iterator<Item = &'a String>) -> String {
    let best = ids
        .map(|other| (edit_distance(id, other), other))
        .filter(|(d, other)| *d <= (id.len().max(other.len()) / 3).max(2))
        .min();
    match best {
        Some((_, other)) => format!("; did you mean {other:?}?"),
        None => String::new(),
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let current = row[j + 1];
            row[j + 1] = (previous + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(current + 1);
            previous = current;
        }
    }
    row[b.len()]
}

/// The lowercase hex SHA-256 of `bytes`, to record which asset a motion was
/// written for.
pub fn sha256_hex(bytes: &[u8]) -> String {
    crate::digest::sha256_hex(bytes)
}

// -------------------------------------------------------------- evaluation

/// One keyframe in the form both exports and [`sample`] read: where it lies
/// as a fraction of the state's duration, its value as a pair, and how it
/// moves to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Key {
    pub at: f64,
    pub value: [f64; 2],
    /// `None` holds the value until the next key.
    pub curve: Option<[f64; 4]>,
}

/// The keyframes of `track` over a state of `duration` seconds, from 0 to 1:
/// the first value is held from 0 and the last up to 1, so every track
/// covers the whole state.
pub(crate) fn keys(track: &Track, duration: f64) -> Vec<Key> {
    let mut keys: Vec<Key> = track
        .keyframes
        .iter()
        .map(|k| Key {
            at: k.time / duration,
            value: k.value.pair(),
            curve: k.easing.curve(),
        })
        .collect();
    if let Some(first) = keys.first().copied()
        && first.at > 0.0
    {
        keys.insert(
            0,
            Key {
                at: 0.0,
                value: first.value,
                curve: Some([0.0, 0.0, 1.0, 1.0]),
            },
        );
    }
    if let Some(last) = keys.last().copied()
        && last.at < 1.0
    {
        let index = keys.len() - 1;
        keys[index].curve = Some([0.0, 0.0, 1.0, 1.0]);
        keys.push(Key {
            at: 1.0,
            value: last.value,
            curve: Some([0.0, 0.0, 1.0, 1.0]),
        });
    }
    keys
}

/// The fraction of a state's duration shown `seconds` after it starts, as
/// SMIL computes it: a looping state starts over at each multiple of its
/// duration, and one that does not loop holds its end.
pub(crate) fn fraction(state: &State, seconds: f64) -> f64 {
    if seconds <= 0.0 {
        return 0.0;
    }
    if state.looping {
        (seconds / state.duration).fract()
    } else if seconds >= state.duration {
        1.0
    } else {
        (seconds / state.duration).fract()
    }
}

/// The value of `keys` at fraction `at`: at a key's own place its value,
/// between two keys the eased mix.
pub(crate) fn value_at(keys: &[Key], at: f64) -> [f64; 2] {
    let Some(after) = keys.iter().position(|k| k.at > at) else {
        return keys.last().map(|k| k.value).unwrap_or([0.0, 0.0]);
    };
    if after == 0 {
        return keys[0].value;
    }
    let (a, b) = (keys[after - 1], keys[after]);
    let Some(curve) = a.curve else {
        return a.value;
    };
    let span = b.at - a.at;
    let local = if span > 0.0 {
        ((at - a.at) / span).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let eased = crate::timeline::cubic_bezier(curve, local);
    [
        a.value[0] + (b.value[0] - a.value[0]) * eased,
        a.value[1] + (b.value[1] - a.value[1]) * eased,
    ]
}

/// Where one bound element is at a moment.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sample {
    pub target: String,
    pub translate: [f64; 2],
    /// Degrees.
    pub rotate: f64,
    pub scale: [f64; 2],
    /// `None` when the state does not animate it: the element's own
    /// opacity shows.
    pub opacity: Option<f64>,
}

/// Every bound element of `state` (or the initial state) at `seconds`.
/// Elements the state does not move are at rest: no translation or
/// rotation, scale 1.
pub fn sample(
    motion: &Motion,
    state: Option<&str>,
    seconds: f64,
) -> Result<Vec<Sample>, MotionError> {
    if !seconds.is_finite() || seconds < 0.0 {
        return Err(MotionError::Invalid(
            "a time is a number of seconds from 0".into(),
        ));
    }
    let (_, state) = motion.state(state)?;
    if !(state.duration.is_finite() && state.duration > 0.0) {
        return Err(MotionError::Invalid(
            "the duration is a number of seconds above 0".into(),
        ));
    }
    let at = fraction(state, seconds);
    let mut out = Vec::new();
    for target in motion.bindings.keys() {
        let mut sample = Sample {
            target: target.clone(),
            translate: [0.0, 0.0],
            rotate: 0.0,
            scale: [1.0, 1.0],
            opacity: None,
        };
        for track in state.tracks.iter().filter(|t| &t.target == target) {
            let value = value_at(&keys(track, state.duration), at);
            match track.property {
                Property::Translate => sample.translate = value,
                Property::Rotate => sample.rotate = value[0],
                Property::Scale => sample.scale = value,
                Property::Opacity => sample.opacity = Some(value[0]),
            }
        }
        out.push(sample);
    }
    Ok(out)
}

// ------------------------------------------------------------------- player

/// App states driven by the host: the host passes events and time in, and
/// reads which state shows and how far into it. Nothing in the asset is run.
#[derive(Clone, Debug)]
pub struct Player<'a> {
    motion: &'a Motion,
    state: String,
    /// Seconds into the current state.
    elapsed: f64,
}

impl<'a> Player<'a> {
    /// Start in the initial state at 0 s.
    pub fn new(motion: &'a Motion) -> Result<Self, MotionError> {
        motion.state(None)?;
        Ok(Self {
            motion,
            state: motion.initial.clone(),
            elapsed: 0.0,
        })
    }

    pub fn state(&self) -> &str {
        &self.state
    }

    pub fn elapsed(&self) -> f64 {
        self.elapsed
    }

    /// Pass a host event. A transition from this state (or from `*`) on it
    /// moves to its target at 0 s and returns true; any other event changes
    /// nothing.
    pub fn send(&mut self, event: &str) -> bool {
        let found = self
            .motion
            .transitions
            .iter()
            .find(|t| t.event == event && t.from == self.state)
            .or_else(|| {
                self.motion
                    .transitions
                    .iter()
                    .find(|t| t.event == event && t.from == "*")
            });
        match found {
            Some(transition) => {
                self.state = transition.to.clone();
                self.elapsed = 0.0;
                true
            }
            None => false,
        }
    }

    /// Move `seconds` on. A state that does not loop and names `next` hands
    /// over to it when it ends, carrying the time left over.
    pub fn advance(&mut self, seconds: f64) -> Result<(), MotionError> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(MotionError::Invalid(
                "time only moves forward, in finite seconds".into(),
            ));
        }
        self.elapsed += seconds;
        // Bounded: each hand-over uses up at least a state's duration.
        for _ in 0..10_000 {
            let (_, state) = self.motion.state(Some(&self.state))?;
            match &state.next {
                Some(next) if !state.looping && self.elapsed >= state.duration => {
                    self.elapsed -= state.duration;
                    self.state = next.clone();
                }
                _ => return Ok(()),
            }
        }
        Ok(())
    }

    /// The bound elements as they are now.
    pub fn sample(&self) -> Result<Vec<Sample>, MotionError> {
        sample(self.motion, Some(&self.state), self.elapsed)
    }
}

// ------------------------------------------------------------------- frames

/// What frames to draw and how large.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameOptions {
    /// The state to draw; the initial one when `None`.
    pub state: Option<String>,
    /// Seconds to draw. Empty: every 1/fps from 0 to the end of the state
    /// (a looping state stops before its end, which shows its start again).
    pub times: Vec<f64>,
    /// Frame width in pixels; the height follows the asset's shape. `None`:
    /// the asset's own size.
    pub width: Option<u32>,
}

/// One drawn moment.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawnFrame {
    pub index: usize,
    pub seconds: f64,
    /// The still SVG of the moment, with every animated value written in.
    pub svg: String,
    /// A PNG with a transparent background where the asset has none.
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// What [`render_frames`] did.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct FramesReport {
    pub state: String,
    pub frames: usize,
    pub width: u32,
    pub height: u32,
    pub notes: Vec<String>,
}

/// The seconds [`render_frames`] draws for `options` when none are given.
pub fn frame_times(
    motion: &Motion,
    options: &FrameOptions,
    limits: &Limits,
) -> Result<Vec<f64>, MotionError> {
    let (_, state) = motion.state(options.state.as_deref())?;
    let times = if options.times.is_empty() {
        let step = 1.0 / motion.fps;
        let span = state.duration * motion.fps;
        if !span.is_finite() || span > limits.max_frames as f64 {
            return Err(MotionError::Limit(format!(
                "{} s at {} fps is {} frames; at most {} are drawn",
                state.duration,
                motion.fps,
                span.ceil(),
                limits.max_frames
            )));
        }
        let mut count = (span + 1e-9).floor() as usize;
        if !state.looping {
            count += 1;
        }
        (0..count.max(1)).map(|i| i as f64 * step).collect()
    } else {
        options.times.clone()
    };
    if times.len() > limits.max_frames {
        return Err(MotionError::Limit(format!(
            "{} frames asked for; at most {} are drawn",
            times.len(),
            limits.max_frames
        )));
    }
    if times.iter().any(|t| !t.is_finite() || *t < 0.0) {
        return Err(MotionError::Invalid(
            "frame times are seconds from 0".into(),
        ));
    }
    Ok(times)
}

/// Draw `motion` on `asset` at the seconds `options` gives, one PNG each,
/// passing every frame to `sink` as it is drawn (so only one is held at a
/// time). The frames are drawn from the SVG [`export_svg`] writes, as
/// [`crate::timeline::Scene`] plays it, with the renderer PNG output uses.
/// `cancel` is checked before each frame.
pub fn render_frames(
    motion: &Motion,
    asset: &str,
    options: &FrameOptions,
    limits: &Limits,
    cancel: &Cancel,
    mut sink: impl FnMut(DrawnFrame) -> Result<(), MotionError>,
) -> Result<FramesReport, MotionError> {
    cancel.check()?;
    let times = frame_times(motion, options, limits)?;
    let export = export_svg(motion, asset, options.state.as_deref(), limits)?;
    let scene = crate::timeline::Scene::parse(&export.text)
        .map_err(|e| MotionError::Render(e.to_string()))?;
    let (width, height) = frame_size(&export.text, options.width, limits)?;
    let mut report = FramesReport {
        state: export.report.state.clone(),
        frames: 0,
        width,
        height,
        notes: export.report.notes.clone(),
    };
    for note in &export.report.dropped {
        push_note(&mut report.notes, note.clone());
    }
    for note in scene.notes() {
        push_note(&mut report.notes, note.clone());
    }
    for (index, seconds) in times.into_iter().enumerate() {
        cancel.check()?;
        let frame = scene.frame(seconds);
        for note in frame.notes {
            push_note(&mut report.notes, note);
        }
        let (still, _) = crate::layers::still_frame(&frame.svg);
        let estimate = u64::from(width) * u64::from(height) * 4 + still.len() as u64 * 8;
        if estimate > limits.max_memory_bytes {
            return Err(MotionError::Limit(format!(
                "a frame would take about {estimate} bytes; at most {} are used",
                limits.max_memory_bytes
            )));
        }
        let png = crate::reverse::draw_still_png(still.as_bytes(), width, height)
            .map_err(|e| MotionError::Render(format!("the frame at {seconds} s: {e}")))?;
        sink(DrawnFrame {
            index,
            seconds,
            svg: still,
            png,
            width,
            height,
        })?;
        report.frames += 1;
    }
    Ok(report)
}

/// The pixel size of frames of `svg`, `width` wide if given.
fn frame_size(svg: &str, width: Option<u32>, limits: &Limits) -> Result<(u32, u32), MotionError> {
    let (w, h) = crate::reverse::still_png_size(svg.as_bytes())
        .map_err(|e| MotionError::Render(e.to_string()))?;
    let (w, h) = match width {
        Some(0) => {
            return Err(MotionError::Invalid(
                "a frame is at least 1 pixel wide".into(),
            ));
        }
        Some(target) => {
            let height = (f64::from(h) * f64::from(target) / f64::from(w.max(1)))
                .round()
                .max(1.0);
            (target, height.min(f64::from(u32::MAX)) as u32)
        }
        None => (w, h),
    };
    if w > limits.max_dimension
        || h > limits.max_dimension
        || u64::from(w) * u64::from(h) > limits.max_pixels
    {
        return Err(MotionError::Limit(format!(
            "a {w} × {h} frame is larger than {} pixels a side or {} pixels",
            limits.max_dimension, limits.max_pixels
        )));
    }
    Ok((w, h))
}

pub(crate) fn push_note(notes: &mut Vec<String>, note: String) {
    if !notes.contains(&note) {
        notes.push(note);
    }
}

/// What an export wrote and what it could not carry.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ExportReport {
    pub format: &'static str,
    pub state: String,
    /// Bindings the export moves.
    pub moved: Vec<String>,
    /// Effects left out or drawn as a still, each in a sentence.
    pub dropped: Vec<String>,
    /// Other things the reader should know.
    pub notes: Vec<String>,
}

/// An export: the file's text and its report.
#[derive(Clone, Debug, PartialEq)]
pub struct Export {
    pub text: String,
    pub report: ExportReport,
}

/// A valid motion for `asset`, or the errors that stop an export.
fn checked(motion: &Motion, asset: &str, limits: &Limits) -> Result<Validation, MotionError> {
    let validation = validate(motion, asset, limits);
    if validation.ok() {
        Ok(validation)
    } else {
        Err(MotionError::Invalid(validation.summary()))
    }
}

#[cfg(test)]
mod tests;
