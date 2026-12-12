//! Measuring a decomposition: how it looks, how its layers separate, how
//! right its text is and how long it took to fix, each on its own.

use serde::Serialize;

use super::compose::{compose, extract, render_png, source_pixels};
use super::{
    DEFAULT_REVIEW_THRESHOLD, LayerKind, LayeredAsset, Limits, Review, RunSettings, Structure,
    review,
};
use crate::Result;

/// How a reference layer is matched in the candidate.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayerMatch {
    pub reference: String,
    /// The candidate layer that covers the same pixels best.
    pub candidate: Option<String>,
    /// Intersection over union of the two layers' opaque pixels.
    pub iou: f64,
}

/// How well the candidate's layers separate the same parts as the
/// reference's.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Separation {
    pub mean_iou: f64,
    pub matches: Vec<LayerMatch>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextMatch {
    pub reference: String,
    pub candidate: Option<String>,
    pub expected: String,
    pub found: Option<String>,
    /// One minus the edit distance over the expected length, from 0 to 1.
    pub accuracy: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextAccuracy {
    pub mean: f64,
    pub layers: Vec<TextMatch>,
}

/// The measures, kept apart: none is folded into another.
#[derive(Clone, Debug, Serialize)]
pub struct Evaluation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<RunSettings>,
    pub structure: Structure,
    pub layers: usize,
    /// The composed layers against the source picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visual_match: Option<crate::similarity::Similarity>,
    /// Against a reference decomposition, when one is given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub separation: Option<Separation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<TextAccuracy>,
    /// Seconds a person spent fixing the result, as the host measured it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editing_seconds: Option<f64>,
    pub review: Review,
    pub notes: Vec<String>,
}

/// The most layers drawn one by one for the separation measure.
const MAX_SEPARATED_LAYERS: usize = 64;

fn leaves(asset: &LayeredAsset) -> Vec<String> {
    asset
        .document
        .walk()
        .into_iter()
        .filter(|(ancestors, layer)| {
            layer.kind != LayerKind::Group
                && layer.visible
                && ancestors
                    .iter()
                    .all(|a| asset.document.layer(a).is_some_and(|l| l.visible))
        })
        .map(|(_, layer)| layer.id.clone())
        .collect()
}

fn coverage(asset: &LayeredAsset, id: &str, limits: &Limits) -> Result<Vec<bool>> {
    let canvas = &asset.document.canvas;
    let part = extract(asset, id, false, limits)?;
    let png = render_png(
        &part.svg,
        canvas.width.round().max(1.0) as u32,
        canvas.height.round().max(1.0) as u32,
        limits,
    )?;
    let image = crate::similarity::decode_reference(&png).map_err(crate::Error::InvalidInput)?;
    Ok(image.pixels().map(|p| p[3] >= 128).collect())
}

fn iou(a: &[bool], b: &[bool]) -> f64 {
    let (mut both, mut either) = (0usize, 0usize);
    for (x, y) in a.iter().zip(b) {
        both += usize::from(*x && *y);
        either += usize::from(*x || *y);
    }
    if either == 0 {
        1.0
    } else {
        both as f64 / either as f64
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let current = row[j + 1];
            row[j + 1] = (current + 1)
                .min(row[j] + 1)
                .min(previous + usize::from(ca != cb));
            previous = current;
        }
    }
    row[b.len()]
}

fn text_accuracy(expected: &str, found: &str) -> f64 {
    let length = expected.chars().count().max(1);
    (1.0 - edit_distance(expected, found) as f64 / length as f64).max(0.0)
}

/// Measure `candidate`: how its composition matches its source picture,
/// and, against a `reference` decomposition of the same picture, how its
/// layers separate the same parts and how right its text is. The time a
/// person spent fixing it is the host's to measure and is recorded as given.
pub fn evaluate(
    candidate: &LayeredAsset,
    reference: Option<&LayeredAsset>,
    editing_seconds: Option<f64>,
    limits: &Limits,
) -> Result<Evaluation> {
    let mut notes = Vec::new();
    let composition = compose(candidate, limits)?;
    let mut visual_match = None;
    match (candidate.source.as_deref(), &candidate.document.source) {
        (Some(bytes), Some(source)) => {
            if let Some(target) = source_pixels(bytes, source.width, source.height, limits) {
                let png = render_png(&composition.svg, target.width(), target.height(), limits)?;
                let drawing = crate::similarity::decode_reference(&png)
                    .map_err(crate::Error::InvalidInput)?;
                visual_match = crate::similarity::compare(&drawing, &target);
            } else {
                notes.push(
                    "the source is not a picture or SVG; visual match is not measured".into(),
                );
            }
        }
        _ => notes.push("the source picture is not available; visual match is not measured".into()),
    }
    let mut separation = None;
    let mut text = None;
    if let Some(reference) = reference {
        let same_canvas = reference.document.canvas.width == candidate.document.canvas.width
            && reference.document.canvas.height == candidate.document.canvas.height;
        let wanted = leaves(reference);
        let found = leaves(candidate);
        if !same_canvas {
            notes.push(
                "the reference has another canvas size; layer separation is not measured".into(),
            );
        } else if wanted.len() > MAX_SEPARATED_LAYERS || found.len() > MAX_SEPARATED_LAYERS {
            notes.push(format!(
                "more than {MAX_SEPARATED_LAYERS} layers; layer separation is not measured"
            ));
        } else {
            let found_masks = found
                .iter()
                .map(|id| coverage(candidate, id, limits).map(|m| (id.clone(), m)))
                .collect::<Result<Vec<_>>>()?;
            let mut matches = Vec::new();
            for id in &wanted {
                let mask = coverage(reference, id, limits)?;
                let best = found_masks
                    .iter()
                    .map(|(cid, m)| (cid.clone(), iou(&mask, m)))
                    .max_by(|a, b| a.1.total_cmp(&b.1));
                matches.push(LayerMatch {
                    reference: id.clone(),
                    candidate: best.as_ref().map(|b| b.0.clone()),
                    iou: best.map_or(0.0, |b| b.1),
                });
            }
            let mean_iou = if matches.is_empty() {
                0.0
            } else {
                matches.iter().map(|m| m.iou).sum::<f64>() / matches.len() as f64
            };
            separation = Some(Separation { mean_iou, matches });
        }
        let texts = |asset: &LayeredAsset| -> Vec<(String, String)> {
            asset
                .document
                .walk()
                .into_iter()
                .filter_map(|(_, l)| l.text.as_ref().map(|t| (l.id.clone(), t.content.clone())))
                .collect()
        };
        let candidates = texts(candidate);
        let mut layers = Vec::new();
        for (id, expected) in texts(reference) {
            let best = candidates
                .iter()
                .find(|(cid, _)| *cid == id)
                .map(|(cid, t)| (cid.clone(), t.clone(), text_accuracy(&expected, t)))
                .or_else(|| {
                    candidates
                        .iter()
                        .map(|(cid, t)| (cid.clone(), t.clone(), text_accuracy(&expected, t)))
                        .max_by(|a, b| a.2.total_cmp(&b.2))
                });
            layers.push(TextMatch {
                reference: id,
                candidate: best.as_ref().map(|b| b.0.clone()),
                found: best.as_ref().map(|b| b.1.clone()),
                accuracy: best.map_or(0.0, |b| b.2),
                expected,
            });
        }
        if !layers.is_empty() {
            let mean = layers.iter().map(|l| l.accuracy).sum::<f64>() / layers.len() as f64;
            text = Some(TextAccuracy { mean, layers });
        }
    }
    if editing_seconds.is_none() {
        notes.push("editing time is measured by the host and was not given".into());
    }
    Ok(Evaluation {
        run: candidate.document.run.clone(),
        structure: candidate.document.structure,
        layers: candidate.document.walk().len(),
        visual_match,
        separation,
        text,
        editing_seconds,
        review: review(candidate, DEFAULT_REVIEW_THRESHOLD),
        notes,
    })
}
