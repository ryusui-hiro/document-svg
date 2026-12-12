//! The seam to a sketch-conditioned policy: capability profiles, the
//! mapping to the Action-Sketcher answer JSON, the decoding rules, and the
//! recorded and fake backends. No model is run here.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::model::{
    Axis, Primitive, PrimitiveKind, PrimitiveOrigin, Provenance, ProvenanceKind, RelationKind,
    Review, RobotSketch, SpaceKind, Turn, ViewStep,
};
use super::transform::compose_steps;
use super::validate::{Issue, Severity, ValidateOptions, validate};
use crate::ir::Matrix;
use crate::sdk::geometry::{apply, invert};

/// The `format` of a policy input bundle.
pub const INPUT_FORMAT: &str = "document-svg/robot-sketch-policy-input";
/// The `format` of a policy decision.
pub const DECISION_FORMAT: &str = "document-svg/robot-sketch-policy-decision";

/// How an accepted result reaches an executor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutionMode {
    /// The policy takes the image (and state) and returns actions itself;
    /// image-only intents are enough when the profile accepts them.
    PolicyNativeAction,
    /// Coordinates are resolved to a physical frame and an external
    /// planner checks pose, grasp and limits before an executor.
    CartesianIntent,
}

/// How the policy picture is fitted to the model's input size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RasterFit {
    Stretch,
    Letterbox,
}

/// How sketches are drawn for the policy, apart from the editing overlay:
/// display colours never change this.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RasterProfile {
    pub profile_id: String,
    pub width: u32,
    pub height: u32,
    pub fit: RasterFit,
    pub box_color: String,
    pub point_color: String,
    pub arrow_color: String,
    #[serde(default = "default_cue_color")]
    pub cue_color: String,
    pub line_width: f64,
    pub point_radius: f64,
    /// Whether these colours, widths and symbols were checked against the
    /// conditions the policy was trained with. `false` for every profile
    /// shipped here.
    pub verified_against_training: bool,
}

fn default_cue_color() -> String {
    "#ff00ff".into()
}

/// Where a model's files came from and whether they were run here, kept
/// apart: publication is not reproduction.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Distribution {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokenizer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weights_license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_license: Option<String>,
    /// What was run here: `not-run` for everything this crate ships.
    pub reproduction: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reproduction_command: Option<String>,
}

/// What a policy accepts and returns: the capability manifest a sketch and
/// a response are checked against.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyProfile {
    pub adapter_id: String,
    /// Changes whenever anything below changes; receipts name it.
    pub capability_version: String,
    pub execution_mode: ExecutionMode,
    pub primitives: Vec<PrimitiveKind>,
    pub relations: Vec<RelationKind>,
    /// Intent operations accepted; empty accepts any name.
    #[serde(default)]
    pub operations: Vec<String>,
    pub image_width: u32,
    pub image_height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_dimension: Option<u32>,
    pub action_dimension: u32,
    pub action_horizon: u32,
    pub action_unit: String,
    pub normalization: String,
    pub embodiment: String,
    pub environment: String,
    /// How old the reference observation may be, in the recording's or
    /// runtime's clock, before a result is stale. Set by the adapter; no
    /// threshold is built in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freshness_budget_ms: Option<u64>,
    pub raster: RasterProfile,
    #[serde(default)]
    pub distribution: Distribution,
}

impl PolicyProfile {
    /// The matrix from canonical image pixels to the policy picture.
    ///
    /// # Errors
    ///
    /// A size that is not positive.
    pub fn image_to_policy(&self, width: f64, height: f64) -> Result<Matrix, String> {
        let (w, h) = (f64::from(self.raster.width), f64::from(self.raster.height));
        let step = match self.raster.fit {
            RasterFit::Stretch => ViewStep::Resize {
                width: w,
                height: h,
            },
            RasterFit::Letterbox => ViewStep::Letterbox {
                width: w,
                height: h,
            },
        };
        compose_steps(&[step], width, height).map(|(matrix, _)| matrix)
    }
}

/// One row of the mapping between this contract and the Action-Sketcher
/// answer JSON.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialMapping {
    pub primitive: &'static str,
    pub official_key: &'static str,
    pub value_shape: &'static str,
    pub status: &'static str,
    pub note: &'static str,
}

/// The mapping [`ActionSketcherLiberoAdapter`] uses. Keys are the ones
/// RFC #325 reports `draw_vp.py` (at 1fde314) reading from the second
/// `<answer>`; the value shapes were not checked against that code here.
pub const OFFICIAL_MAPPING: &[OfficialMapping] = &[
    OfficialMapping {
        primitive: "box",
        official_key: "bbox",
        value_shape: "[x0, y0, x1, y1] or a list of them, policy-image pixels",
        status: "described-unverified",
        note: "corners in the policy picture; taken back through the inverse raster fit",
    },
    OfficialMapping {
        primitive: "point",
        official_key: "point",
        value_shape: "[x, y] or a list of them, policy-image pixels",
        status: "described-unverified",
        note: "",
    },
    OfficialMapping {
        primitive: "translation-arrow",
        official_key: "arrow",
        value_shape: "[[x0, y0], [x1, y1]] or a list of them, policy-image pixels",
        status: "described-unverified",
        note: "an arrow fixes no depth, path, grasp, force or joint trajectory",
    },
    OfficialMapping {
        primitive: "rotation-cue",
        official_key: "rotation_x_cw",
        value_shape: "[x, y]: the cue's centre, policy-image pixels",
        status: "described-unverified",
        note: "only axis x, clockwise is named in the RFC; rotation_{x|y|z}_{cw|ccw} other than rotation_x_cw is unsupported until checked; the axis frame is the model's own",
    },
    OfficialMapping {
        primitive: "path",
        official_key: "",
        value_shape: "",
        status: "unsupported",
        note: "no official key; a sketch with a path is not encoded",
    },
    OfficialMapping {
        primitive: "relations, intent",
        official_key: "",
        value_shape: "",
        status: "text-only",
        note: "the instruction goes in the prompt text; relations are not encoded",
    },
];

/// One request to a policy, bound to the sketch revision and observation
/// it was made from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyRequest {
    pub request_id: String,
    pub session_id: String,
    pub sketch_id: String,
    pub plan_revision: u64,
    pub reference_observation_id: String,
    pub observation_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

impl PolicyRequest {
    /// The request for `sketch` as it is.
    #[must_use]
    pub fn for_sketch(sketch: &RobotSketch, request_id: impl Into<String>) -> Self {
        Self {
            request_id: request_id.into(),
            session_id: sketch.session_id.clone(),
            sketch_id: sketch.sketch_id.clone(),
            plan_revision: sketch.plan_revision,
            reference_observation_id: sketch.reference_observation_id.clone(),
            observation_hash: sketch.source.content_hash.clone(),
            at: None,
        }
    }
}

/// What is sent to a policy: the input picture, the reference picture,
/// the text and the state, each named, with the revision they came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyInputBundle {
    pub format: String,
    pub request: PolicyRequest,
    pub adapter_id: String,
    pub capability_version: String,
    pub content_hash: String,
    /// The observation picture: its hash and size, and the matrix to the
    /// policy picture.
    pub image: Value,
    /// The sketch drawn with the raster profile, as the reference picture
    /// (`ref_0_rgb` in the reference runner).
    pub reference_image: Value,
    pub text: String,
    /// The answer JSON in the official keys, policy-image pixels.
    pub answer: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<Value>,
    /// What the sketch has that the policy is not given.
    pub not_encoded: Vec<String>,
}

/// A recorded policy output.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyResponse {
    pub request_id: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sketch_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_revision: Option<u64>,
    pub reference_observation_id: String,
    /// The model's text, with `<BOR>`/`<EOR>`/`<BOA>` tokens and
    /// `<answer>` blocks.
    #[serde(default)]
    pub text: String,
    pub is_action: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Vec<Vec<f64>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embodiment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    /// The picture size the model was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received_at: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PolicyMode {
    Reasoning,
    Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DecisionStatus {
    /// A model-proposed sketch, waiting for a person.
    SketchProposed,
    /// An action that matches the profile, for the executor's own checks.
    ActionCandidate,
    /// Nothing usable (a reasoning step without an answer).
    NoResult,
    Rejected,
}

/// An action accepted as a candidate. It is not a command: the executor
/// checks reachability, collisions and the machine's limits, and a stop is
/// a separate contract.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionCandidate {
    pub horizon: usize,
    pub dimension: usize,
    pub unit: String,
    pub normalization: String,
    pub embodiment: String,
    pub environment: String,
    pub values: Vec<Vec<f64>>,
}

/// What a response means under the profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyDecision {
    pub format: String,
    pub request_id: String,
    pub status: DecisionStatus,
    pub mode: PolicyMode,
    pub issues: Vec<Issue>,
    /// True when an action array came with a reasoning step and was
    /// dropped. It is not a stop command.
    pub action_discarded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_sketch: Option<RobotSketch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ActionCandidate>,
}

impl PolicyDecision {
    /// The codes found, in order, without repeats.
    #[must_use]
    pub fn codes(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for issue in &self.issues {
            if !out.contains(&issue.code) {
                out.push(issue.code.clone());
            }
        }
        out
    }
}

fn issue(code: &str, severity: Severity, path: &str, message: impl Into<String>) -> Issue {
    Issue {
        code: code.into(),
        severity,
        path: path.into(),
        primitive_id: None,
        message: message.into(),
    }
}

/// The seam to a sketch-conditioned policy.
pub trait PolicyAdapter {
    fn profile(&self) -> &PolicyProfile;

    /// What would be sent for `sketch`.
    ///
    /// # Errors
    ///
    /// Every reason the sketch cannot be given to this policy.
    fn encode(
        &self,
        sketch: &RobotSketch,
        request: &PolicyRequest,
    ) -> Result<PolicyInputBundle, Vec<Issue>>;

    /// What `response` to `request` (made from `base`) means.
    fn decode(
        &self,
        base: &RobotSketch,
        request: &PolicyRequest,
        response: &PolicyResponse,
    ) -> PolicyDecision;
}

/// Where responses come from: a model worker, a recording or a fake. One
/// worker serves one session until it is reset.
pub trait PolicyBackend {
    /// The response to one input.
    ///
    /// # Errors
    ///
    /// No response: a session the worker was not reset for, or nothing
    /// recorded for the request.
    fn infer(&mut self, input: &PolicyInputBundle) -> Result<PolicyResponse, String>;
    /// Forget every context and bind the worker to `session_id`.
    fn reset(&mut self, session_id: &str);
    /// Release the worker; it serves no session until reset.
    fn teardown(&mut self);
}

/// Responses read from a recording, by request id.
#[derive(Clone, Debug, Default)]
pub struct RecordedPolicy {
    responses: BTreeMap<String, PolicyResponse>,
    session: Option<String>,
}

impl RecordedPolicy {
    #[must_use]
    pub fn new(responses: impl IntoIterator<Item = PolicyResponse>) -> Self {
        Self {
            responses: responses
                .into_iter()
                .map(|response| (response.request_id.clone(), response))
                .collect(),
            session: None,
        }
    }
}

impl PolicyBackend for RecordedPolicy {
    fn infer(&mut self, input: &PolicyInputBundle) -> Result<PolicyResponse, String> {
        if self.session.as_deref() != Some(input.request.session_id.as_str()) {
            return Err(format!(
                "session_not_reset: the worker serves {:?}; reset it for {:?} first",
                self.session, input.request.session_id
            ));
        }
        self.responses
            .get(&input.request.request_id)
            .cloned()
            .ok_or_else(|| {
                format!(
                    "no recorded response for request {:?}",
                    input.request.request_id
                )
            })
    }

    fn reset(&mut self, session_id: &str) {
        self.session = Some(session_id.into());
    }

    fn teardown(&mut self) {
        self.session = None;
    }
}

/// A deterministic fake: per session it alternates a reasoning step (the
/// input's answer echoed between `<BOR>` and `<EOR>`, with the zero action
/// the reference inference returns in that mode) and an action step (zeros
/// of the profile's shape, with its contract). It proves the mode switch,
/// not any behaviour.
#[derive(Clone, Debug)]
pub struct FakePolicy {
    profile: PolicyProfile,
    session: Option<String>,
    calls: u64,
}

impl FakePolicy {
    #[must_use]
    pub fn new(profile: PolicyProfile) -> Self {
        Self {
            profile,
            session: None,
            calls: 0,
        }
    }
}

impl PolicyBackend for FakePolicy {
    fn infer(&mut self, input: &PolicyInputBundle) -> Result<PolicyResponse, String> {
        if self.session.as_deref() != Some(input.request.session_id.as_str()) {
            return Err(format!(
                "session_not_reset: the worker serves {:?}; reset it for {:?} first",
                self.session, input.request.session_id
            ));
        }
        let reasoning = self.calls.is_multiple_of(2);
        self.calls += 1;
        let zeros = vec![
            vec![0.0; self.profile.action_dimension as usize];
            self.profile.action_horizon as usize
        ];
        let request = &input.request;
        Ok(PolicyResponse {
            request_id: request.request_id.clone(),
            session_id: request.session_id.clone(),
            sketch_id: Some(request.sketch_id.clone()),
            plan_revision: Some(request.plan_revision),
            reference_observation_id: request.reference_observation_id.clone(),
            text: if reasoning {
                format!(
                    "<BOR>fake reasoning<EOR><answer>{{}}</answer><answer>{}</answer>",
                    serde_json::to_string(&input.answer).unwrap_or_default()
                )
            } else {
                "<BOA>".into()
            },
            is_action: !reasoning,
            action: Some(zeros),
            action_unit: (!reasoning).then(|| self.profile.action_unit.clone()),
            normalization: (!reasoning).then(|| self.profile.normalization.clone()),
            embodiment: (!reasoning).then(|| self.profile.embodiment.clone()),
            environment: (!reasoning).then(|| self.profile.environment.clone()),
            image_width: Some(self.profile.image_width),
            image_height: Some(self.profile.image_height),
            received_at: None,
        })
    }

    fn reset(&mut self, session_id: &str) {
        self.session = Some(session_id.into());
        self.calls = 0;
    }

    fn teardown(&mut self) {
        self.session = None;
        self.calls = 0;
    }
}

/// The `<answer>` blocks of a model's text, in order, and whether the last
/// one is unterminated.
#[must_use]
pub fn extract_answers(text: &str) -> (Vec<String>, bool) {
    let mut answers = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<answer>") {
        let after = &rest[start + "<answer>".len()..];
        match after.find("</answer>") {
            Some(end) => {
                answers.push(after[..end].trim().to_string());
                rest = &after[end + "</answer>".len()..];
            }
            None => return (answers, true),
        }
    }
    (answers, false)
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0 + 0.0
}

fn pair(value: &Value) -> Option<[f64; 2]> {
    let items = value.as_array()?;
    if items.len() != 2 {
        return None;
    }
    Some([items[0].as_f64()?, items[1].as_f64()?])
}

fn quad(value: &Value) -> Option<[f64; 4]> {
    let items = value.as_array()?;
    if items.len() != 4 {
        return None;
    }
    Some([
        items[0].as_f64()?,
        items[1].as_f64()?,
        items[2].as_f64()?,
        items[3].as_f64()?,
    ])
}

/// A value that is one item, or a list of them.
fn items<T>(value: &Value, one: impl Fn(&Value) -> Option<T>) -> Option<Vec<T>> {
    if let Some(item) = one(value) {
        return Some(vec![item]);
    }
    value.as_array()?.iter().map(one).collect()
}

/// Reads an answer JSON in the official keys into primitives in the
/// policy picture's pixels, with generated editing ids (`m-bbox-0`, ...).
/// Object track ids are never invented.
///
/// # Errors
///
/// `malformed_answer` for JSON that does not parse or a value of the wrong
/// shape, `unknown_symbol` for a key the mapping does not have or does not
/// support.
pub fn decode_answer(answer: &str) -> Result<Vec<Primitive>, Vec<Issue>> {
    let value: Value = serde_json::from_str(answer).map_err(|error| {
        vec![issue(
            "malformed_answer",
            Severity::Error,
            "$.text",
            format!("the answer is not JSON: {error}"),
        )]
    })?;
    let Some(map) = value.as_object() else {
        return Err(vec![issue(
            "malformed_answer",
            Severity::Error,
            "$.text",
            "the answer is not a JSON object of official keys",
        )]);
    };
    let mut primitives = Vec::new();
    let mut problems = Vec::new();
    let shape = |key: &str| {
        issue(
            "malformed_answer",
            Severity::Error,
            &format!("$.text.{key}"),
            format!("{key} does not have the shape the mapping expects"),
        )
    };
    for (key, entry) in map {
        match key.as_str() {
            "bbox" => match items(entry, quad) {
                Some(boxes) => {
                    for (index, xyxy) in boxes.into_iter().enumerate() {
                        primitives.push(Primitive::boxed(format!("m-bbox-{index}"), xyxy));
                    }
                }
                None => problems.push(shape(key)),
            },
            "point" => match items(entry, pair) {
                Some(points) => {
                    for (index, xy) in points.into_iter().enumerate() {
                        primitives.push(Primitive::point(format!("m-point-{index}"), xy));
                    }
                }
                None => problems.push(shape(key)),
            },
            "arrow" => {
                let arrow = |value: &Value| {
                    let ends = value.as_array()?;
                    (ends.len() == 2).then_some(())?;
                    Some((pair(&ends[0])?, pair(&ends[1])?))
                };
                match items(entry, arrow) {
                    Some(arrows) => {
                        for (index, (from, to)) in arrows.into_iter().enumerate() {
                            primitives.push(Primitive {
                                from: Some(from),
                                to: Some(to),
                                ..Primitive::new(
                                    format!("m-arrow-{index}"),
                                    PrimitiveKind::TranslationArrow,
                                )
                            });
                        }
                    }
                    None => problems.push(shape(key)),
                }
            }
            "rotation_x_cw" => match items(entry, pair) {
                Some(centers) => {
                    for (index, center) in centers.into_iter().enumerate() {
                        primitives.push(Primitive {
                            center: Some(center),
                            axis: Some(Axis::X),
                            direction: Some(Turn::Cw),
                            axis_frame: Some("policy-model".into()),
                            ..Primitive::new(
                                format!("m-rotation-{index}"),
                                PrimitiveKind::RotationCue,
                            )
                        });
                    }
                }
                None => problems.push(shape(key)),
            },
            other => problems.push(issue(
                "unknown_symbol",
                Severity::Error,
                &format!("$.text.{other}"),
                format!(
                    "{other:?} is not a key the mapping supports; it is not drawn or guessed at"
                ),
            )),
        }
    }
    if problems.is_empty() {
        Ok(primitives)
    } else {
        Err(problems)
    }
}

/// The adapter for the Action-Sketcher PI0-LIBERO answer format. It maps
/// and checks; it runs nothing.
#[derive(Clone, Debug)]
pub struct ActionSketcherLiberoAdapter {
    profile: PolicyProfile,
}

impl ActionSketcherLiberoAdapter {
    #[must_use]
    pub fn new(profile: PolicyProfile) -> Self {
        Self { profile }
    }

    /// A profile for fixtures and demos: 256 x 256 stretched pictures, a
    /// 7 x 10 action chunk in normalized units, nothing verified.
    #[must_use]
    pub fn demo_profile() -> PolicyProfile {
        PolicyProfile {
            adapter_id: "action-sketcher-libero-demo".into(),
            capability_version: "0.1-demo".into(),
            execution_mode: ExecutionMode::PolicyNativeAction,
            primitives: vec![
                PrimitiveKind::Box,
                PrimitiveKind::Point,
                PrimitiveKind::TranslationArrow,
            ],
            relations: vec![RelationKind::PartOf, RelationKind::MoveTo],
            operations: Vec::new(),
            image_width: 256,
            image_height: 256,
            state_dimension: Some(8),
            action_dimension: 7,
            action_horizon: 10,
            action_unit: "normalized".into(),
            normalization: "demo-norm-stats".into(),
            embodiment: "demo-arm-7dof".into(),
            environment: "demo-tabletop".into(),
            freshness_budget_ms: Some(2_000),
            raster: RasterProfile {
                profile_id: "demo-raster".into(),
                width: 256,
                height: 256,
                fit: RasterFit::Stretch,
                box_color: "#00ff00".into(),
                point_color: "#ff0000".into(),
                arrow_color: "#0000ff".into(),
                cue_color: default_cue_color(),
                line_width: 2.0,
                point_radius: 3.0,
                verified_against_training: false,
            },
            distribution: Distribution {
                code_url: Some("https://github.com/FlagOpen/Action-Sketcher".into()),
                code_sha: Some("1fde31463d3cfdcc41adb08af820261a46cf720b".into()),
                code_license: Some("Apache-2.0".into()),
                model_repository: Some("petersonco/action_sketcher-pi0-libero".into()),
                model_revision: None,
                artifact_sha256: None,
                tokenizer: None,
                weights_license: None,
                dataset_license: None,
                reproduction: "not-run".into(),
                reproduction_command: None,
            },
        }
    }

    fn matrix(&self, sketch: &RobotSketch) -> Result<Matrix, String> {
        self.profile
            .image_to_policy(sketch.observation.width, sketch.observation.height)
    }
}

impl PolicyAdapter for ActionSketcherLiberoAdapter {
    fn profile(&self) -> &PolicyProfile {
        &self.profile
    }

    fn encode(
        &self,
        sketch: &RobotSketch,
        request: &PolicyRequest,
    ) -> Result<PolicyInputBundle, Vec<Issue>> {
        let mut problems: Vec<Issue> = validate(
            sketch,
            &ValidateOptions {
                profile: Some(&self.profile),
            },
        )
        .issues
        .into_iter()
        .filter(Issue::is_error)
        .collect();
        if sketch.space.kind != SpaceKind::ImagePixel || !sketch.source.kind.is_observation() {
            problems.push(issue(
                "unsupported_space",
                Severity::Error,
                "$.space.kind",
                "the policy takes camera or simulator pictures; a document or drawing sketch is not encoded",
            ));
        }
        for (field, ours, theirs) in [
            ("sessionId", &sketch.session_id, &request.session_id),
            ("sketchId", &sketch.sketch_id, &request.sketch_id),
            (
                "referenceObservationId",
                &sketch.reference_observation_id,
                &request.reference_observation_id,
            ),
            (
                "contentHash",
                &sketch.source.content_hash,
                &request.observation_hash,
            ),
        ] {
            if ours != theirs {
                problems.push(issue(
                    "request_mismatch",
                    Severity::Error,
                    &format!("$.request.{field}"),
                    format!("the request names {theirs:?}, the sketch {ours:?}"),
                ));
            }
        }
        if request.plan_revision != sketch.plan_revision {
            problems.push(issue(
                "stale_plan",
                Severity::Error,
                "$.request.planRevision",
                format!(
                    "the request is for plan revision {}, the sketch is at {}",
                    request.plan_revision, sketch.plan_revision
                ),
            ));
        }
        let matrix = match self.matrix(sketch) {
            Ok(matrix) => matrix,
            Err(problem) => {
                problems.push(issue(
                    "invalid_transform",
                    Severity::Error,
                    "$.observation",
                    problem,
                ));
                return Err(problems);
            }
        };
        if !problems.is_empty() {
            return Err(problems);
        }
        let map = |point: [f64; 2]| {
            let [x, y] = apply(matrix, point);
            json!([round2(x), round2(y)])
        };
        let mut answer = serde_json::Map::new();
        let mut push = |key: &str, value: Value| {
            answer
                .entry(key.to_string())
                .or_insert_with(|| Value::Array(Vec::new()))
                .as_array_mut()
                .into_iter()
                .for_each(|list| list.push(value.clone()));
        };
        for primitive in &sketch.primitives {
            match primitive.kind {
                PrimitiveKind::Box => {
                    if let Some([x0, y0, x1, y1]) = primitive.xyxy {
                        let a = apply(matrix, [x0, y0]);
                        let b = apply(matrix, [x1, y1]);
                        push(
                            "bbox",
                            json!([
                                round2(a[0].min(b[0])),
                                round2(a[1].min(b[1])),
                                round2(a[0].max(b[0])),
                                round2(a[1].max(b[1]))
                            ]),
                        );
                    }
                }
                PrimitiveKind::Point => {
                    if let Some(xy) = primitive.xy {
                        push("point", map(xy));
                    }
                }
                PrimitiveKind::TranslationArrow => {
                    if let Some((from, to)) = sketch.arrow_ends(primitive) {
                        push("arrow", json!([map(from), map(to)]));
                    }
                }
                PrimitiveKind::RotationCue => {
                    if let Some(center) = sketch.cue_center(primitive) {
                        push("rotation_x_cw", map(center));
                    }
                }
                PrimitiveKind::Path => {}
            }
        }
        let mut not_encoded: Vec<String> = sketch
            .relations
            .iter()
            .map(|relation| format!("relation {} ({})", relation.id, relation.kind.name()))
            .collect();
        if sketch
            .primitives
            .iter()
            .any(|p| p.object_track_id.is_some())
        {
            not_encoded.push("object track ids".into());
        }
        let text = sketch
            .intent
            .as_ref()
            .map(|intent| {
                intent
                    .instruction
                    .clone()
                    .unwrap_or_else(|| intent.operation.clone())
            })
            .unwrap_or_default();
        Ok(PolicyInputBundle {
            format: INPUT_FORMAT.into(),
            request: request.clone(),
            adapter_id: self.profile.adapter_id.clone(),
            capability_version: self.profile.capability_version.clone(),
            content_hash: super::content_hash(sketch),
            image: json!({
                "observationId": sketch.observation.id,
                "contentHash": sketch.source.content_hash,
                "width": sketch.observation.width,
                "height": sketch.observation.height,
                "policyWidth": self.profile.image_width,
                "policyHeight": self.profile.image_height,
                "imageToPolicy": matrix,
            }),
            reference_image: json!({
                "role": "ref_0_rgb",
                "rasterProfile": self.profile.raster.profile_id,
                "width": self.profile.raster.width,
                "height": self.profile.raster.height,
                "verifiedAgainstTraining": self.profile.raster.verified_against_training,
            }),
            text,
            answer: Value::Object(answer),
            state: None,
            not_encoded,
        })
    }

    fn decode(
        &self,
        base: &RobotSketch,
        request: &PolicyRequest,
        response: &PolicyResponse,
    ) -> PolicyDecision {
        let mut issues = Vec::new();
        let mode = if response.is_action {
            PolicyMode::Action
        } else {
            PolicyMode::Reasoning
        };
        let mut decision = PolicyDecision {
            format: DECISION_FORMAT.into(),
            request_id: request.request_id.clone(),
            status: DecisionStatus::Rejected,
            mode,
            issues: Vec::new(),
            action_discarded: false,
            proposed_sketch: None,
            action: None,
        };
        let error =
            |code: &str, path: &str, message: String| issue(code, Severity::Error, path, message);
        if response.session_id != request.session_id {
            issues.push(error(
                "session_mismatch",
                "$.sessionId",
                format!(
                    "the response is for session {:?}, the request was {:?}: another session's output is never used",
                    response.session_id, request.session_id
                ),
            ));
        }
        if response.request_id != request.request_id {
            issues.push(error(
                "request_mismatch",
                "$.requestId",
                format!("the response answers {:?}", response.request_id),
            ));
        }
        if response.reference_observation_id != request.reference_observation_id {
            issues.push(error(
                "stale_observation",
                "$.referenceObservationId",
                format!(
                    "the response was made on observation {:?}, the request on {:?}; equal timestamps do not make them the same",
                    response.reference_observation_id, request.reference_observation_id
                ),
            ));
        }
        if let Some(sketch) = &response.sketch_id
            && sketch != &request.sketch_id
        {
            issues.push(error(
                "request_mismatch",
                "$.sketchId",
                format!("the response is for sketch {sketch:?}"),
            ));
        }
        if let Some(revision) = response.plan_revision
            && revision != request.plan_revision
        {
            issues.push(error(
                "stale_plan",
                "$.planRevision",
                format!(
                    "the response is for plan revision {revision}, the request for {}",
                    request.plan_revision
                ),
            ));
        }
        if let (Some(w), Some(h)) = (response.image_width, response.image_height)
            && (w, h) != (self.profile.image_width, self.profile.image_height)
        {
            issues.push(error(
                "image_shape_mismatch",
                "$.imageWidth",
                format!(
                    "the model was given {w} x {h}, the profile is {} x {}",
                    self.profile.image_width, self.profile.image_height
                ),
            ));
        }
        let text = &response.text;
        let has = |token: &str| text.contains(token);
        if has("<BOR>") != has("<EOR>") {
            issues.push(error(
                "partial_answer",
                "$.text",
                "a reasoning block is opened or closed without the other".into(),
            ));
        }
        if issues.iter().any(Issue::is_error) {
            decision.issues = issues;
            return decision;
        }
        match mode {
            PolicyMode::Reasoning => {
                if has("<BOA>") {
                    issues.push(issue(
                        "mode_token_ignored",
                        Severity::Warning,
                        "$.text",
                        "<BOA> appears in text while isAction is false; a token in text grants nothing",
                    ));
                }
                if response.action.is_some() {
                    decision.action_discarded = true;
                    issues.push(issue(
                        "action_discarded",
                        Severity::Warning,
                        "$.action",
                        "a reasoning step returned an action array; it is discarded and is not a command to stop",
                    ));
                }
                let (answers, unterminated) = extract_answers(text);
                if unterminated {
                    issues.push(error(
                        "partial_answer",
                        "$.text",
                        "an <answer> block is not closed".into(),
                    ));
                } else if let Some(answer) = answers.last() {
                    match decode_answer(answer) {
                        Err(problems) => issues.extend(problems),
                        Ok(primitives) if primitives.is_empty() => {
                            issues.push(error(
                                "empty_sketch",
                                "$.text",
                                "the answer names no primitive".into(),
                            ));
                        }
                        Ok(primitives) => match self.proposed(base, response, primitives) {
                            Ok(sketch) => {
                                let report = validate(
                                    &sketch,
                                    &ValidateOptions {
                                        profile: Some(&self.profile),
                                    },
                                );
                                issues.extend(report.issues.into_iter().filter(Issue::is_error));
                                decision.proposed_sketch = Some(sketch);
                            }
                            Err(problem) => issues.push(error("invalid_transform", "$", problem)),
                        },
                    }
                } else if !text.trim().is_empty() {
                    decision.status = DecisionStatus::NoResult;
                }
                if issues.iter().any(Issue::is_error) {
                    decision.proposed_sketch = None;
                    decision.status = DecisionStatus::Rejected;
                } else if decision.proposed_sketch.is_some() {
                    decision.status = DecisionStatus::SketchProposed;
                } else {
                    decision.status = DecisionStatus::NoResult;
                }
            }
            PolicyMode::Action => {
                if self.profile.execution_mode != ExecutionMode::PolicyNativeAction {
                    issues.push(error(
                        "unsupported_mode",
                        "$.isAction",
                        "this profile is cartesian-intent; it takes no policy actions".into(),
                    ));
                }
                match &response.action {
                    None => issues.push(error(
                        "action_shape_mismatch",
                        "$.action",
                        "isAction is true but no action came".into(),
                    )),
                    Some(values) => {
                        let horizon = values.len();
                        let dimension = values.first().map_or(0, Vec::len);
                        if horizon != self.profile.action_horizon as usize
                            || values
                                .iter()
                                .any(|row| row.len() != self.profile.action_dimension as usize)
                        {
                            issues.push(error(
                                "action_shape_mismatch",
                                "$.action",
                                format!(
                                    "the action is {horizon} x {dimension}, the profile {} x {}",
                                    self.profile.action_horizon, self.profile.action_dimension
                                ),
                            ));
                        }
                        if values.iter().flatten().any(|value| !value.is_finite()) {
                            issues.push(error(
                                "non_finite_number",
                                "$.action",
                                "an action value is not finite".into(),
                            ));
                        }
                    }
                }
                for (code, field, given, expected) in [
                    (
                        "unit_mismatch",
                        "actionUnit",
                        &response.action_unit,
                        &self.profile.action_unit,
                    ),
                    (
                        "normalization_mismatch",
                        "normalization",
                        &response.normalization,
                        &self.profile.normalization,
                    ),
                    (
                        "embodiment_mismatch",
                        "embodiment",
                        &response.embodiment,
                        &self.profile.embodiment,
                    ),
                    (
                        "environment_mismatch",
                        "environment",
                        &response.environment,
                        &self.profile.environment,
                    ),
                ] {
                    match given {
                        None => issues.push(error(
                            "action_contract_unknown",
                            &format!("$.{field}"),
                            format!("the response does not say its {field}; an action of unknown {field} is not a candidate"),
                        )),
                        Some(given) if given != expected => issues.push(error(
                            code,
                            &format!("$.{field}"),
                            format!("{field} {given:?}, the profile says {expected:?}"),
                        )),
                        Some(_) => {}
                    }
                }
                if !issues.iter().any(Issue::is_error)
                    && let Some(values) = &response.action
                {
                    decision.action = Some(ActionCandidate {
                        horizon: values.len(),
                        dimension: values.first().map_or(0, Vec::len),
                        unit: self.profile.action_unit.clone(),
                        normalization: self.profile.normalization.clone(),
                        embodiment: self.profile.embodiment.clone(),
                        environment: self.profile.environment.clone(),
                        values: values.clone(),
                    });
                    decision.status = DecisionStatus::ActionCandidate;
                }
            }
        }
        decision.issues = issues;
        decision
    }
}

impl ActionSketcherLiberoAdapter {
    /// The model's primitives as a proposed next revision of `base`.
    fn proposed(
        &self,
        base: &RobotSketch,
        response: &PolicyResponse,
        primitives: Vec<Primitive>,
    ) -> Result<RobotSketch, String> {
        let matrix = self.matrix(base)?;
        let back = invert(matrix).ok_or("the raster fit cannot be inverted")?;
        let take = |point: [f64; 2]| {
            let [x, y] = apply(back, point);
            [round2(x), round2(y)]
        };
        let primitives = primitives
            .into_iter()
            .map(|mut primitive| {
                primitive.xyxy = primitive.xyxy.map(|[x0, y0, x1, y1]| {
                    let a = take([x0, y0]);
                    let b = take([x1, y1]);
                    [a[0], a[1], b[0], b[1]]
                });
                primitive.xy = primitive.xy.map(take);
                primitive.from = primitive.from.map(take);
                primitive.to = primitive.to.map(take);
                primitive.center = primitive.center.map(take);
                primitive.origin = Some(PrimitiveOrigin::Model);
                primitive
            })
            .collect();
        let mut sketch = base.clone();
        sketch.plan_revision = base.plan_revision + 1;
        sketch.primitives = primitives;
        sketch.relations = Vec::new();
        if let Some(intent) = &mut sketch.intent {
            intent.target_ref = None;
            intent.destination_ref = None;
        }
        sketch.provenance = Provenance {
            kind: ProvenanceKind::ModelProposed,
            parent_revision: Some(base.plan_revision),
            actor: None,
            model: Some(self.profile.adapter_id.clone()),
            run_id: Some(response.request_id.clone()),
            patch_id: None,
            at: response.received_at.clone(),
        };
        sketch.review = Review::default();
        sketch.times.model_received_at = response.received_at.clone();
        Ok(sketch)
    }
}
