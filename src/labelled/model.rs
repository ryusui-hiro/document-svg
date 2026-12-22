//! The files of `docsvg labelled`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::motion::video::FindingsOrigin;

/// What to make scenes of; written by a person.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub schema: String,
    pub schema_version: String,
    pub drawing: DrawingRef,
    /// Size of the condition pictures in pixels.
    pub width: u32,
    pub height: u32,
    /// The things to label, in the order of their mask values.
    pub regions: Vec<RegionSpec>,
    /// Elements laid over the generated picture exactly as drawn.
    #[serde(default)]
    pub protect: Vec<String>,
    /// Scenes with one change each.
    #[serde(default)]
    pub vary: Vary,
    #[serde(default)]
    pub scenes: Vec<SceneSpec>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DrawingRef {
    /// Relative to the plan.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RegionSpec {
    /// The element's id in the drawing.
    pub id: String,
    /// What should be seen there, in words.
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Vary {
    /// Every two of these change places, one pair a scene.
    #[serde(default)]
    pub swap: Vec<String>,
    /// Each of these is left out, one a scene.
    #[serde(default)]
    pub remove: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SceneSpec {
    pub id: String,
    pub changes: Vec<Change>,
}

/// One change from the drawing. Lengths are in the drawing's user units.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Move {
        id: String,
        by: [f64; 2],
    },
    /// The two trade the centres of their boxes.
    Swap {
        a: String,
        b: String,
    },
    Remove {
        id: String,
    },
    /// A rectangle over everything else, such as an obstacle.
    Add {
        id: String,
        name: String,
        rect: [f64; 4],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<String>,
    },
}

/// A row of a mask's table, and what an inspector is asked about.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub region_id: String,
    pub name: String,
    /// The mask's pixel value, the same in every scene.
    pub value: u8,
    /// False when the scene leaves it out: its old place must not show it,
    /// and the mask does not have its value.
    pub present: bool,
    /// Left, top, width, height.
    pub bbox_pixels: [u32; 4],
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DrawingInfo {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub sha256: String,
}

/// `scenes.json`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SceneSet {
    pub schema: String,
    pub schema_version: String,
    pub plan_sha256: String,
    pub drawing: DrawingInfo,
    pub scenes: Vec<Scene>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub id: String,
    pub changes: Vec<Change>,
    pub regions: Vec<Region>,
    /// SHA-256 of the files in the folder `id`.
    pub files: BTreeMap<String, String>,
}

/// The pictures a caller's model made; written by the caller.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GeneratedImages {
    pub schema: String,
    pub schema_version: String,
    pub images: Vec<GeneratedImage>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GeneratedImage {
    pub id: String,
    /// Relative to this file.
    pub file: String,
    pub scene: String,
    pub generator: ImageGenerator,
}

/// As the caller recorded it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ImageGenerator {
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The name of the terms its pictures are used under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms: Option<String>,
}

/// `pictures.json`: the pictures ready to be inspected.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PictureSet {
    pub schema: String,
    pub schema_version: String,
    pub plan_sha256: String,
    pub scenes_sha256: String,
    pub drawing: DrawingInfo,
    pub pictures: Vec<Picture>,
    pub unusable: Vec<Unusable>,
    pub notes: Vec<String>,
}

/// A generated picture with its mask and where both come from.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Picture {
    pub id: String,
    pub scene: String,
    pub changes: Vec<Change>,
    /// The generated picture with the protected elements laid over it.
    pub file: String,
    pub sha256: String,
    pub mask_file: String,
    pub mask_sha256: String,
    pub width: u32,
    pub height: u32,
    pub regions: Vec<Region>,
    /// SHA-256 of the scene's layout and condition pictures.
    pub conditions: BTreeMap<String, String>,
    /// SHA-256 of the picture as the model made it.
    pub generated_sha256: String,
    pub generator: ImageGenerator,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Unusable {
    pub id: String,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Inspector {
    Model,
    Person,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// What is expected is there, or nothing is where nothing should be.
    Match,
    /// Something else is there.
    Wrong,
    /// It is not there.
    Missing,
    /// It cannot be told.
    Unclear,
}

/// What an inspector, a model or a person, says about one picture.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Inspection {
    pub schema: String,
    pub schema_version: String,
    pub picture_id: String,
    pub picture_sha256: String,
    pub inspector: Inspector,
    #[serde(default)]
    pub origin: FindingsOrigin,
    /// One per region, those left out included.
    pub regions: Vec<Judgement>,
    /// Things nobody asked for.
    pub extras: Vec<Extra>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Judgement {
    pub region_id: String,
    pub verdict: Verdict,
    /// What is seen there.
    pub seen: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Extra {
    pub what: String,
    /// Left, top, width, height in pixels.
    pub bbox_pixels: [f64; 4],
}

/// `dataset.json`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DatasetRecord {
    pub schema: String,
    pub schema_version: String,
    pub plan_sha256: String,
    pub pictures_sha256: String,
    pub drawing: DrawingInfo,
    pub counts: Counts,
    pub images: Vec<Labelled>,
    pub rejected: Vec<Rejected>,
    /// Pictures nobody inspected; not in the dataset.
    pub uninspected: Vec<String>,
    pub unusable: Vec<Unusable>,
    /// Images whose generator's terms were not recorded.
    pub without_terms: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub generated: usize,
    pub accepted: usize,
    pub rejected: usize,
    pub uninspected: usize,
    pub unusable: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Labelled {
    pub picture: Picture,
    pub inspections: Vec<InspectedBy>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct InspectedBy {
    pub inspector: Inspector,
    pub origin: FindingsOrigin,
    pub answer_sha256: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rejected {
    pub picture: Picture,
    pub inspections: Vec<InspectedBy>,
    pub reasons: Vec<Reason>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Reason {
    pub inspector: Inspector,
    /// Absent for a thing nobody asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    pub seen: String,
}

/// How often models judge as a person does.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Agreement {
    pub schema: String,
    pub schema_version: String,
    pub pictures_sha256: String,
    /// Pictures a person inspected.
    pub person_inspected: usize,
    pub models: Vec<ModelAgreement>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModelAgreement {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub prompt_version: Option<String>,
    /// Region by region: passed or not.
    pub regions: Tally,
    /// Picture by picture, things nobody asked for included.
    pub pictures: Tally,
    pub disagreements: Vec<Disagreement>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Tally {
    pub compared: usize,
    pub agreed: usize,
    /// The person refused it and the model let it pass.
    pub passed_wrongly: usize,
    /// The person let it pass and the model refused it.
    pub refused_wrongly: usize,
    /// `agreed` of `compared`; null when nothing was compared.
    pub rate: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Disagreement {
    pub picture_id: String,
    pub region_id: String,
    pub person: Verdict,
    pub model: Verdict,
}
