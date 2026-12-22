//! Labelled pictures for a robot's eyes, made from a drawing and inspected.
//!
//! [`scenes`] changes the layout of a drawing one thing at a time (two parts
//! trade places, one is missing, something stands in the way) and draws each
//! scene's conditions with [`crate::condition`]: outline, masks and what every
//! mask value stands for. The caller's own model makes pictures from them.
//! [`picture`] lays the protected texts back over one and scales the mask to
//! it, [`context`] tells an inspector what to expect in each region, and
//! [`collect`] keeps the pictures every inspector let pass, with where they
//! come from. [`agreement`] says how often a model judges as a person does.
//!
//! No model is called and nothing is trained here.

mod model;
mod scene;

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

pub use model::*;
pub use scene::{MadeScene, scenes};

use crate::condition::{CompositeOptions, Manifest, composite, encode_png};
use crate::digest::sha256_hex;
use crate::{Error, Result};

pub const PLAN_SCHEMA: &str = "document-svg/labelled-plan";
pub const SCENES_SCHEMA: &str = "document-svg/labelled-scenes";
pub const IMAGES_SCHEMA: &str = "document-svg/labelled-images";
pub const PICTURES_SCHEMA: &str = "document-svg/labelled-pictures";
pub const INSPECTION_SCHEMA: &str = "document-svg/labelled-inspection";
pub const DATASET_SCHEMA: &str = "document-svg/labelled-dataset";
pub const AGREEMENT_SCHEMA: &str = "document-svg/labelled-agreement";
/// The version of all of them.
pub const SCHEMA_VERSION: &str = "1.0";

/// The JSON Schemas by the name `docsvg labelled schema` takes.
pub const JSON_SCHEMAS: [(&str, &str); 7] = [
    (
        "plan",
        include_str!("../../schemas/labelled-plan-1.0.schema.json"),
    ),
    (
        "scenes",
        include_str!("../../schemas/labelled-scenes-1.0.schema.json"),
    ),
    (
        "images",
        include_str!("../../schemas/labelled-images-1.0.schema.json"),
    ),
    (
        "pictures",
        include_str!("../../schemas/labelled-pictures-1.0.schema.json"),
    ),
    (
        "inspection",
        include_str!("../../schemas/labelled-inspection-1.0.schema.json"),
    ),
    (
        "dataset",
        include_str!("../../schemas/labelled-dataset-1.0.schema.json"),
    ),
    (
        "agreement",
        include_str!("../../schemas/labelled-agreement-1.0.schema.json"),
    ),
];

/// At most this many generated pictures at once.
pub const MAX_IMAGES: usize = 10_000;

/// The fixed instructions, sent with [`context`].
pub const INSTRUCTIONS: &str = "Inspect one generated picture before it is used as training data. For every region of the list, look at its box in the picture and say whether what is expected is there: match, wrong (something else is there), missing (nothing of it is there) or unclear (you cannot tell). A region with present false was left out on purpose: match means that the thing is not there, wrong that it is there after all. Say in seen what you see, not what you expect. Then list in extras every thing in the picture that no region explains, with its box in pixels; leave the background, light and shadows out. Answer every region exactly once. When in doubt, say unclear: a picture let pass wrongly teaches a robot something false, a picture refused costs only a new one.";

fn invalid(why: impl Into<String>) -> Error {
    Error::InvalidInput(why.into())
}

/// Refuses a file of another kind or version.
pub fn check_schema(found: (&str, &str), schema: &str) -> Result<()> {
    if found == (schema, SCHEMA_VERSION) {
        Ok(())
    } else {
        Err(invalid(format!(
            "it is {} {}, not {schema} {SCHEMA_VERSION}",
            found.0, found.1
        )))
    }
}

/// Whether `name` can be a file name anywhere.
fn plain(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Checks the caller's list against the scenes.
///
/// # Errors
///
/// When an id is no file name or used twice, or a scene does not exist.
pub fn check_images(images: &GeneratedImages, set: &SceneSet) -> Result<()> {
    check_schema((&images.schema, &images.schema_version), IMAGES_SCHEMA)?;
    if images.images.len() > MAX_IMAGES {
        return Err(Error::LimitExceeded(format!(
            "at most {MAX_IMAGES} images at once"
        )));
    }
    let mut seen = BTreeSet::new();
    for image in &images.images {
        if !plain(&image.id) || !seen.insert(image.id.to_ascii_lowercase()) {
            return Err(invalid(format!(
                "image id {:?} has to be 1 to 64 letters, digits, '-', '_' or '.', and to be used once",
                image.id
            )));
        }
        if !set.scenes.iter().any(|scene| scene.id == image.scene) {
            return Err(invalid(format!(
                "image {:?} is of scene {:?}, which does not exist",
                image.id, image.scene
            )));
        }
    }
    Ok(())
}

/// A picture ready for inspection, and its files.
#[derive(Clone, Debug)]
pub struct MadePicture {
    pub record: Picture,
    pub png: Vec<u8>,
    pub mask: Vec<u8>,
}

/// Lays the protected elements of `scene` over a generated picture and scales
/// the scene's ID mask to it, nearest neighbour.
///
/// # Errors
///
/// When the picture cannot be read or has other proportions than the scene:
/// its mask would not lie where the things are.
pub fn picture(
    scene: &Scene,
    layout: &[u8],
    manifest: &Manifest,
    id_mask: &[u8],
    image: &GeneratedImage,
    generated: &[u8],
) -> Result<MadePicture> {
    let drawn = crate::similarity::decode_reference(generated).map_err(invalid)?;
    let (width, height) = drawn.dimensions();
    let (fw, fh) = (
        f64::from(manifest.frame.width),
        f64::from(manifest.frame.height),
    );
    let (gw, gh) = (f64::from(width), f64::from(height));
    if (fw * gh / fh - gw).abs() > 1.0 || (fh * gw / fw - gh).abs() > 1.0 {
        return Err(invalid(format!(
            "it is {width} x {height} and the scene is {fw} x {fh}: the mask would not fit"
        )));
    }
    let drawn = if manifest.foreground.is_some() {
        composite(layout, manifest, &drawn, &CompositeOptions::default())?.image
    } else {
        drawn
    };
    let mask = image::load_from_memory_with_format(id_mask, image::ImageFormat::Png)
        .map_err(|problem| invalid(format!("the ID mask cannot be read: {problem}")))?
        .into_luma8();
    let mask = image::imageops::resize(&mask, width, height, image::imageops::FilterType::Nearest);
    let (sx, sy) = (gw / fw, gh / fh);
    let regions = scene
        .regions
        .iter()
        .map(|region| {
            let [x, y, w, h] = region.bbox_pixels.map(f64::from);
            let (left, top) = ((x * sx).floor(), (y * sy).floor());
            let (right, bottom) = (((x + w) * sx).ceil().min(gw), ((y + h) * sy).ceil().min(gh));
            Region {
                bbox_pixels: [left, top, right - left, bottom - top].map(|v| v as u32),
                ..region.clone()
            }
        })
        .collect();
    let (png, mask) = (encode_png(&drawn)?, encode_png(&mask)?);
    Ok(MadePicture {
        record: Picture {
            id: image.id.clone(),
            scene: scene.id.clone(),
            changes: scene.changes.clone(),
            file: format!("images/{}.png", image.id),
            sha256: sha256_hex(&png),
            mask_file: format!("masks/{}.png", image.id),
            mask_sha256: sha256_hex(&mask),
            width,
            height,
            regions,
            conditions: scene.files.clone(),
            generated_sha256: sha256_hex(generated),
            generator: image.generator.clone(),
        },
        png,
        mask,
    })
}

/// The JSON an inspector gets beside the picture.
pub fn context(picture: &Picture) -> Value {
    let mut schema: Value = JSON_SCHEMAS
        .iter()
        .find(|(name, _)| *name == "inspection")
        .and_then(|(_, text)| serde_json::from_str(text).ok())
        .unwrap_or_default();
    let ids: Vec<&String> = picture.regions.iter().map(|one| &one.region_id).collect();
    let properties = &mut schema["properties"];
    properties["picture_id"]["const"] = json!(picture.id);
    properties["picture_sha256"]["const"] = json!(picture.sha256);
    properties["regions"]["items"]["properties"]["region_id"]["enum"] = json!(ids);
    json!({
        "schema": "document-svg/labelled-context",
        "schema_version": SCHEMA_VERSION,
        "instructions": INSTRUCTIONS,
        "picture": {
            "id": picture.id,
            "file": picture.file,
            "sha256": picture.sha256,
            "width": picture.width,
            "height": picture.height,
        },
        "mask_file": picture.mask_file,
        "regions": picture.regions,
        "answer_schema": schema,
    })
}

/// An answer that fits its picture.
struct Checked<'a> {
    answer: &'a Inspection,
    picture: &'a Picture,
    sha256: String,
}

impl Checked<'_> {
    fn verdict(&self, region: &str) -> Option<Verdict> {
        self.answer
            .regions
            .iter()
            .find(|one| one.region_id == region)
            .map(|one| one.verdict)
    }

    fn passes(&self) -> bool {
        self.answer.extras.is_empty()
            && self
                .answer
                .regions
                .iter()
                .all(|one| one.verdict == Verdict::Match)
    }

    fn by(&self) -> InspectedBy {
        InspectedBy {
            inspector: self.answer.inspector,
            origin: self.answer.origin.clone(),
            answer_sha256: self.sha256.clone(),
        }
    }
}

/// Checks every answer: about a picture of the set as it is, and about all of
/// its regions, each once.
fn check_answers<'a>(
    set: &'a PictureSet,
    answers: &'a [(String, Inspection)],
) -> Result<Vec<Checked<'a>>> {
    check_schema((&set.schema, &set.schema_version), PICTURES_SCHEMA)?;
    let mut seen = BTreeSet::new();
    answers
        .iter()
        .map(|(sha256, answer)| {
            let bad =
                |why: &str| invalid(format!("the inspection of {:?} {why}", answer.picture_id));
            check_schema((&answer.schema, &answer.schema_version), INSPECTION_SCHEMA)?;
            let picture = set
                .pictures
                .iter()
                .find(|one| one.id == answer.picture_id)
                .ok_or_else(|| bad("is of no picture here"))?;
            if picture.sha256 != answer.picture_sha256 {
                return Err(bad("is of another version of the picture"));
            }
            let asked: BTreeSet<&str> = picture
                .regions
                .iter()
                .map(|r| r.region_id.as_str())
                .collect();
            let told: BTreeSet<&str> = answer
                .regions
                .iter()
                .map(|r| r.region_id.as_str())
                .collect();
            if asked != told || answer.regions.len() != told.len() {
                return Err(bad("does not judge every region exactly once"));
            }
            if !seen.insert(sha256) {
                return Err(bad("is given twice"));
            }
            Ok(Checked {
                answer,
                picture,
                sha256: sha256.clone(),
            })
        })
        .collect()
}

/// Sorts the pictures by their inspections, given with the SHA-256 of their
/// files. A picture is kept when every inspection of it lets everything pass;
/// one nobody inspected is not.
///
/// # Errors
///
/// When an inspection does not fit its picture.
pub fn collect(
    set: &PictureSet,
    pictures_sha256: &str,
    answers: &[(String, Inspection)],
) -> Result<DatasetRecord> {
    let checked = check_answers(set, answers)?;
    let mut record = DatasetRecord {
        schema: DATASET_SCHEMA.into(),
        schema_version: SCHEMA_VERSION.into(),
        plan_sha256: set.plan_sha256.clone(),
        pictures_sha256: pictures_sha256.into(),
        drawing: set.drawing.clone(),
        counts: Counts::default(),
        images: Vec::new(),
        rejected: Vec::new(),
        uninspected: Vec::new(),
        unusable: set.unusable.clone(),
        without_terms: Vec::new(),
        notes: vec![
            "The masks are drawn from the layout, not measured in the pictures: an image is only as well labelled as its inspectors looked.".into(),
        ],
    };
    for picture in &set.pictures {
        let mine: Vec<&Checked<'_>> = checked
            .iter()
            .filter(|one| one.picture.id == picture.id)
            .collect();
        if mine.is_empty() {
            record.uninspected.push(picture.id.clone());
            continue;
        }
        let inspections = mine.iter().map(|one| one.by()).collect();
        if mine.iter().all(|one| one.passes()) {
            if picture.generator.terms.is_none() {
                record.without_terms.push(picture.id.clone());
            }
            record.images.push(Labelled {
                picture: picture.clone(),
                inspections,
            });
            continue;
        }
        let reasons = mine
            .iter()
            .flat_map(|one| {
                let inspector = one.answer.inspector;
                let wrong = one
                    .answer
                    .regions
                    .iter()
                    .filter(|r| r.verdict != Verdict::Match);
                wrong
                    .map(move |r| Reason {
                        inspector,
                        region_id: Some(r.region_id.clone()),
                        verdict: Some(r.verdict),
                        seen: r.seen.clone(),
                    })
                    .chain(one.answer.extras.iter().map(move |extra| Reason {
                        inspector,
                        region_id: None,
                        verdict: None,
                        seen: extra.what.clone(),
                    }))
            })
            .collect();
        record.rejected.push(Rejected {
            picture: picture.clone(),
            inspections,
            reasons,
        });
    }
    record.counts = Counts {
        generated: set.pictures.len() + set.unusable.len(),
        accepted: record.images.len(),
        rejected: record.rejected.len(),
        uninspected: record.uninspected.len(),
        unusable: record.unusable.len(),
    };
    Ok(record)
}

impl Tally {
    fn add(&mut self, person: bool, model: bool) {
        self.compared += 1;
        match (person, model) {
            (false, true) => self.passed_wrongly += 1,
            (true, false) => self.refused_wrongly += 1,
            _ => self.agreed += 1,
        }
        self.rate = Some((self.agreed as f64 / self.compared as f64 * 1e4).round() / 1e4);
    }
}

/// Compares each model's inspections with a person's of the same pictures,
/// region by region.
///
/// # Errors
///
/// When an inspection does not fit its picture, or a picture was inspected
/// twice by a person or by the same model.
pub fn agreement(
    set: &PictureSet,
    pictures_sha256: &str,
    answers: &[(String, Inspection)],
) -> Result<Agreement> {
    let checked = check_answers(set, answers)?;
    let mut people: BTreeMap<&str, &Checked<'_>> = BTreeMap::new();
    let mut models: BTreeMap<[Option<String>; 3], Vec<&Checked<'_>>> = BTreeMap::new();
    for one in &checked {
        let id = one.picture.id.as_str();
        let twice = match one.answer.inspector {
            Inspector::Person => people.insert(id, one).is_some(),
            Inspector::Model => {
                let origin = &one.answer.origin;
                let same = models
                    .entry([
                        origin.provider.clone(),
                        origin.model.clone(),
                        origin.prompt_version.clone(),
                    ])
                    .or_default();
                let twice = same.iter().any(|other| other.picture.id == id);
                same.push(one);
                twice
            }
        };
        if twice {
            return Err(invalid(format!(
                "{id:?} was inspected twice by a person or by the same model"
            )));
        }
    }
    let models = models
        .into_iter()
        .map(|([provider, model, prompt_version], inspected)| {
            let mut row = ModelAgreement {
                provider,
                model,
                prompt_version,
                regions: Tally::default(),
                pictures: Tally::default(),
                disagreements: Vec::new(),
            };
            for one in inspected {
                let Some(person) = people.get(one.picture.id.as_str()) else {
                    continue;
                };
                row.pictures.add(person.passes(), one.passes());
                for region in &one.picture.regions {
                    let (Some(says), Some(told)) = (
                        person.verdict(&region.region_id),
                        one.verdict(&region.region_id),
                    ) else {
                        continue;
                    };
                    row.regions
                        .add(says == Verdict::Match, told == Verdict::Match);
                    if says != told {
                        row.disagreements.push(Disagreement {
                            picture_id: one.picture.id.clone(),
                            region_id: region.region_id.clone(),
                            person: says,
                            model: told,
                        });
                    }
                }
            }
            row
        })
        .collect();
    Ok(Agreement {
        schema: AGREEMENT_SCHEMA.into(),
        schema_version: SCHEMA_VERSION.into(),
        pictures_sha256: pictures_sha256.into(),
        person_inspected: people.len(),
        models,
        notes: vec![
            "The rates hold for the pictures compared; a person who looks only at pictures the model let pass never finds what it refused wrongly.".into(),
        ],
    })
}
