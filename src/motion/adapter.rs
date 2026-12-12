//! The interface for motion made by a model or an optimiser.
//!
//! Generating motion from a prompt, making a target video or fitting
//! geometry to one with a differentiable renderer happens outside this
//! crate, behind [`MotionAdapter`]. The core never trusts what comes back:
//! [`propose`] parses it as a motion document and [`super::validate`]s it
//! against the asset, so a proposal that binds ids the asset does not have,
//! breaks a limit or is not JSON is reported, not played. [`FakeAdapter`]
//! answers without a model, from keywords in the prompt, so tests and CI
//! run the whole path offline and deterministically.

use serde::Serialize;

use super::{
    AssetInfo, Binding, Easing, EasingName, KeyValue, Keyframe, Limits, Motion, Origin,
    OriginKeyword, Property, Track, Validation, validate,
};

/// What the host asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct MotionRequest {
    /// What should happen, in the host's words.
    pub prompt: String,
    /// The state to write, such as `idle` or `success`.
    pub state: String,
    pub duration: f64,
    pub looping: bool,
    /// The element ids that may move; empty lets the adapter choose among
    /// the asset's ids.
    pub ids: Vec<String>,
}

/// Something that turns a request and an asset into motion JSON: a model, a
/// research pipeline, or [`FakeAdapter`].
pub trait MotionAdapter {
    fn name(&self) -> &str;
    /// The motion document as JSON text, or why there is none.
    fn propose(&self, asset: &str, request: &MotionRequest) -> Result<String, String>;
}

/// Counts that compare adapters without a clock: how much the proposal
/// binds and writes. The host measures time.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ProposalMetrics {
    pub bytes: usize,
    pub bindings: usize,
    pub unresolved: usize,
    pub tracks: usize,
    pub keyframes: usize,
}

/// An adapter's answer, checked.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Proposal {
    pub adapter: String,
    /// The motion, when it parsed.
    #[serde(skip)]
    pub motion: Option<Motion>,
    pub validation: Validation,
    /// Why there is no motion: the adapter failed or its answer did not
    /// parse.
    pub error: Option<String>,
    pub metrics: ProposalMetrics,
}

impl Proposal {
    /// The motion, if it parsed and has no errors.
    pub fn accepted(&self) -> Option<&Motion> {
        self.motion.as_ref().filter(|_| self.validation.ok())
    }
}

/// Ask `adapter` for motion and check what it returns against `asset`.
pub fn propose(
    adapter: &dyn MotionAdapter,
    asset: &str,
    request: &MotionRequest,
    limits: &Limits,
) -> Proposal {
    let mut proposal = Proposal {
        adapter: adapter.name().to_string(),
        motion: None,
        validation: Validation::default(),
        error: None,
        metrics: ProposalMetrics::default(),
    };
    let text = match adapter.propose(asset, request) {
        Ok(text) => text,
        Err(why) => {
            proposal.error = Some(format!("the adapter failed: {why}"));
            return proposal;
        }
    };
    proposal.metrics.bytes = text.len();
    let motion = match Motion::from_json(&text) {
        Ok(motion) => motion,
        Err(why) => {
            proposal.error = Some(why.to_string());
            return proposal;
        }
    };
    proposal.validation = validate(&motion, asset, limits);
    proposal.metrics.bindings = motion.bindings.len();
    proposal.metrics.unresolved = proposal.validation.unresolved.len();
    for state in motion.states.values() {
        proposal.metrics.tracks += state.tracks.len();
        proposal.metrics.keyframes += state
            .tracks
            .iter()
            .map(|t| t.keyframes.len())
            .sum::<usize>();
    }
    proposal.motion = Some(motion);
    proposal
}

/// A stand-in for a motion model: it binds the requested ids (or the
/// asset's ids outside `<defs>`, up to three) and moves them by keywords in
/// the prompt: spin/回転 turns, slide/スライド slides in from the left,
/// pop/bounce/弾 scales up past 1 and back, wave/振 rocks, and anything else
/// fades in. Each part starts a little after the one before. Same input,
/// same output.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeAdapter;

impl MotionAdapter for FakeAdapter {
    fn name(&self) -> &str {
        "fake"
    }

    fn propose(&self, asset: &str, request: &MotionRequest) -> Result<String, String> {
        let ids: Vec<String> = if request.ids.is_empty() {
            let info = AssetInfo::read(asset)?;
            info.elements
                .iter()
                .filter(|(_, e)| {
                    !e.in_defs
                        && e.depth > 0
                        && matches!(
                            e.name.as_str(),
                            "g" | "path"
                                | "text"
                                | "rect"
                                | "circle"
                                | "ellipse"
                                | "polygon"
                                | "use"
                        )
                })
                .map(|(id, _)| id.clone())
                .take(3)
                .collect()
        } else {
            request.ids.clone()
        };
        if ids.is_empty() {
            return Err("the asset has no element with an id to move".into());
        }
        if !(request.duration.is_finite() && request.duration > 0.0) {
            return Err("the duration is a number of seconds above 0".into());
        }
        let prompt = request.prompt.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| prompt.contains(w));
        let d = request.duration;
        let mut motion = Motion::new(&request.state, d, request.looping);
        for (i, id) in ids.iter().enumerate() {
            motion.bindings.insert(
                id.clone(),
                Binding {
                    origin: Origin::Keyword(OriginKeyword::Center),
                    label: None,
                },
            );
            let start = (d * 0.15 * i as f64).min(d * 0.5);
            let end = d;
            let key = |time: f64, value: KeyValue, easing: EasingName| Keyframe {
                time,
                value,
                easing: Easing::Named(easing),
            };
            let (property, keyframes) = if has(&["spin", "rotate", "回転", "回"]) {
                (
                    Property::Rotate,
                    vec![
                        key(start, KeyValue::Number(0.0), EasingName::EaseInOut),
                        key(end, KeyValue::Number(360.0), EasingName::Linear),
                    ],
                )
            } else if has(&["slide", "スライド", "入"]) {
                (
                    Property::Translate,
                    vec![
                        key(start, KeyValue::Pair([-40.0, 0.0]), EasingName::EaseOut),
                        key(
                            (start + end) / 2.0,
                            KeyValue::Pair([0.0, 0.0]),
                            EasingName::Linear,
                        ),
                    ],
                )
            } else if has(&["pop", "bounce", "弾", "成功", "success"]) {
                (
                    Property::Scale,
                    vec![
                        key(start, KeyValue::Number(0.8), EasingName::EaseOut),
                        key(
                            (start + end) / 2.0,
                            KeyValue::Number(1.1),
                            EasingName::EaseInOut,
                        ),
                        key(end, KeyValue::Number(1.0), EasingName::Linear),
                    ],
                )
            } else if has(&["wave", "振", "shake", "揺"]) {
                (
                    Property::Rotate,
                    vec![
                        key(start, KeyValue::Number(0.0), EasingName::EaseInOut),
                        key(
                            (start + end) / 2.0,
                            KeyValue::Number(15.0),
                            EasingName::EaseInOut,
                        ),
                        key(end, KeyValue::Number(0.0), EasingName::Linear),
                    ],
                )
            } else {
                (
                    Property::Opacity,
                    vec![
                        key(start, KeyValue::Number(0.0), EasingName::Ease),
                        key(
                            (start + end) / 2.0,
                            KeyValue::Number(1.0),
                            EasingName::Linear,
                        ),
                    ],
                )
            };
            if let Some(state) = motion.states.get_mut(&request.state) {
                state.tracks.push(Track {
                    target: id.clone(),
                    property,
                    keyframes,
                });
            }
        }
        Ok(motion.to_json())
    }
}

/// An adapter that answers with fixed text, to test how a bad or good
/// proposal is handled.
#[derive(Clone, Debug)]
pub struct FixedAdapter {
    pub name: String,
    pub answer: Result<String, String>,
}

impl MotionAdapter for FixedAdapter {
    fn name(&self) -> &str {
        &self.name
    }

    fn propose(&self, _asset: &str, _request: &MotionRequest) -> Result<String, String> {
        self.answer.clone()
    }
}
