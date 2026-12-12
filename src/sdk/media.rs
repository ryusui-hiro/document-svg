//! Experimental: layer and time anchors for SVG that moves and plays sound
//! as code (Qwen-SVG style).
//!
//! Built on [`crate::layers`] and [`crate::timeline`]. A [`LayerManifest`]
//! lists the four layers of such a file (image, language, motion, audio),
//! its captions with their seconds, and what a static preview of it loses.
//! [`resolve_time`] resolves a `TimeRangeSelector` or `LayerSelector`
//! against the SVG: the captions shown in the range, and where elements
//! named by id are at its start and end, measured on still frames drawn
//! without the file's script. Motion between those two moments is not
//! sampled, and audio is described, not played. Nothing here runs a
//! script.
//!
//! The API is experimental: its shape may change in a minor release.

use serde::{Deserialize, Serialize};

use resvg::usvg;

use super::SCHEMA_VERSION;
use super::geometry::Rect;
use super::resolve::ResolutionStatus;
use super::selector::Selector;

/// A caption and when it is shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimedCaption {
    /// `caption-1`, `caption-2`, ... in time order.
    pub id: String,
    pub text: String,
    pub start: f64,
    pub end: f64,
}

/// One layer of code-as-media SVG.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerSummary {
    /// `image`, `language`, `motion` or `audio`.
    pub layer: String,
    pub present: bool,
    pub count: usize,
    pub detail: String,
}

/// The layers of an SVG and what a still picture of it leaves out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerManifest {
    pub schema_version: String,
    /// Always true: this part of the contract may change.
    pub experimental: bool,
    pub layers: Vec<LayerSummary>,
    /// Seconds until the last animation ends, when it ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_seconds: Option<f64>,
    #[serde(default)]
    pub loops: bool,
    /// When sound is written for, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_span: Option<[f64; 2]>,
    pub captions: Vec<TimedCaption>,
    /// What a static preview (the PNG, PDF or Office copy, or the SVG shown
    /// without its script) does not show.
    pub static_preview_loses: Vec<String>,
    pub notes: Vec<String>,
}

/// The layer manifest of `svg`.
#[must_use]
pub fn layer_manifest(svg: &str) -> LayerManifest {
    let (layers, problems) = crate::layers::inspect(svg);
    let mut notes: Vec<String> = problems
        .iter()
        .map(|problem| problem.message.clone())
        .collect();
    let captions = timed_captions(svg, &layers, &mut notes);
    let mut loses = Vec::new();
    if layers.has_motion() {
        loses.push(match layers.motion_seconds {
            Some(seconds) => format!(
                "motion: {seconds:.1} s{} of animation; a still shows the first frame only",
                if layers.loops { ", looping" } else { "" }
            ),
            None => "motion: animation with no end; a still shows the first frame only".into(),
        });
    }
    if layers.has_audio() {
        loses.push(format!(
            "audio: {} window(s){}; a still has no sound",
            layers.audio_windows,
            match (layers.audio_start, layers.audio_end) {
                (Some(start), Some(end)) => format!(" from {start:.1} to {end:.1} s"),
                _ => String::new(),
            }
        ));
    }
    if !captions.is_empty() {
        loses.push(format!(
            "captions: {} timed caption(s); a still shows only those visible at 0 s",
            captions.len()
        ));
    }
    if layers.scripts > 0 {
        loses.push(format!(
            "scripts: {} script(s) are not run, so whatever they draw or play is missing",
            layers.scripts
        ));
    }
    let summaries = vec![
        LayerSummary {
            layer: "image".into(),
            present: layers.shapes + layers.images > 0,
            count: layers.shapes + layers.images,
            detail: format!(
                "{} shape(s), {} gradient(s), {} picture(s), {} named group(s)",
                layers.shapes, layers.gradients, layers.images, layers.named_groups
            ),
        },
        LayerSummary {
            layer: "language".into(),
            present: layers.text_elements > 0,
            count: layers.text_elements,
            detail: format!(
                "{} text element(s), {} timed caption(s)",
                layers.text_elements,
                captions.len()
            ),
        },
        LayerSummary {
            layer: "motion".into(),
            present: layers.has_motion(),
            count: layers.animations + layers.keyframes,
            detail: format!(
                "{} animation element(s), {} @keyframes rule(s)",
                layers.animations, layers.keyframes
            ),
        },
        LayerSummary {
            layer: "audio".into(),
            present: layers.has_audio(),
            count: layers.audio_windows + layers.noise_bands,
            detail: format!(
                "{} audio window(s), {} noise band(s){}",
                layers.audio_windows,
                layers.noise_bands,
                if layers.scripts > 0 {
                    ", played by the file's script"
                } else {
                    ""
                }
            ),
        },
    ];
    LayerManifest {
        schema_version: SCHEMA_VERSION.into(),
        experimental: true,
        layers: summaries,
        motion_seconds: layers.motion_seconds,
        loops: layers.loops,
        audio_span: layers
            .audio_start
            .zip(layers.audio_end)
            .map(|(start, end)| [start, end]),
        captions,
        static_preview_loses: loses,
        notes,
    }
}

fn timed_captions(
    svg: &str,
    layers: &crate::layers::Layers,
    notes: &mut Vec<String>,
) -> Vec<TimedCaption> {
    let mut captions: Vec<(String, f64, f64)> = layers
        .captions
        .iter()
        .map(|caption| (caption.text.clone(), caption.start, caption.end))
        .collect();
    if captions.is_empty() && layers.has_motion() {
        match crate::timeline::Scene::parse(svg) {
            Ok(scene) => {
                let end = layers.motion_seconds.unwrap_or(10.0).clamp(0.0, 600.0);
                captions = scene.captions(end);
            }
            Err(problem) => notes.push(format!("the timeline could not be read: {problem}")),
        }
    }
    captions.sort_by(|a, b| a.1.total_cmp(&b.1));
    captions
        .into_iter()
        .enumerate()
        .map(|(position, (text, start, end))| TimedCaption {
            id: format!("caption-{}", position + 1),
            text,
            start,
            end,
        })
        .collect()
}

/// Where an element named by id is at the start and end of a time range,
/// in the SVG's own canvas units (its width and height).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimedElement {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_start: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_end: Option<Rect>,
    /// True when it is somewhere else, or a different size, at the end.
    pub moves: bool,
}

/// What a time or layer selector resolves to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeResolution {
    pub status: ResolutionStatus,
    pub experimental: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    pub captions: Vec<TimedCaption>,
    pub elements: Vec<TimedElement>,
    pub static_preview_loses: Vec<String>,
    pub notes: Vec<String>,
}

/// Resolves a `TimeRangeSelector` or `LayerSelector` against `svg`, and
/// measures the elements named in `element_ids` at the range's start and
/// end. Other selectors are `unsupported` here.
#[must_use]
pub fn resolve_time(svg: &str, selector: &Selector, element_ids: &[String]) -> TimeResolution {
    let manifest = layer_manifest(svg);
    let mut result = TimeResolution {
        status: ResolutionStatus::Resolved,
        experimental: true,
        start: None,
        end: None,
        captions: Vec::new(),
        elements: Vec::new(),
        static_preview_loses: manifest.static_preview_loses.clone(),
        notes: manifest.notes.clone(),
    };
    let (start, end) = match selector {
        Selector::TimeRange(range) => {
            if !(range.start.is_finite() && range.end.is_finite())
                || range.start < 0.0
                || range.start > range.end
            {
                result.status = ResolutionStatus::Invalid;
                result
                    .notes
                    .push("a time range is 0 <= start <= end seconds".into());
                return result;
            }
            result.captions = manifest
                .captions
                .iter()
                .filter(|caption| {
                    caption.start < range.end.max(range.start + 1e-9) && range.start < caption.end
                })
                .cloned()
                .collect();
            if manifest.motion_seconds.is_none()
                && manifest.audio_span.is_none()
                && manifest.captions.is_empty()
            {
                result
                    .notes
                    .push("the SVG neither moves nor plays: every moment looks the same".into());
            }
            (range.start, range.end)
        }
        Selector::Layer(layer) => {
            let Some(summary) = manifest
                .layers
                .iter()
                .find(|summary| summary.layer == layer.layer)
            else {
                result.status = ResolutionStatus::Invalid;
                result
                    .notes
                    .push("the layer is image, language, motion or audio".into());
                return result;
            };
            if !summary.present {
                result.status = ResolutionStatus::Orphaned;
                result
                    .notes
                    .push(format!("the SVG has no {} layer", layer.layer));
                return result;
            }
            if layer.layer == "language" {
                result.captions = match &layer.id {
                    Some(id) => manifest
                        .captions
                        .iter()
                        .filter(|caption| caption.id == *id)
                        .cloned()
                        .collect(),
                    None => manifest.captions.clone(),
                };
                if layer.id.is_some() && result.captions.is_empty() {
                    result.status = ResolutionStatus::Orphaned;
                    result.notes.push("no caption has that id".into());
                    return result;
                }
            }
            let span = match layer.layer.as_str() {
                "audio" => manifest.audio_span.map(|[start, end]| (start, end)),
                "motion" => manifest.motion_seconds.map(|seconds| (0.0, seconds)),
                "language" => result
                    .captions
                    .iter()
                    .map(|caption| (caption.start, caption.end))
                    .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))),
                _ => None,
            };
            span.unwrap_or((0.0, 0.0))
        }
        _ => {
            result.status = ResolutionStatus::Unsupported;
            result.notes.push(format!(
                "{} is resolved by sdk::resolve, not by time",
                selector.type_name()
            ));
            return result;
        }
    };
    result.start = Some(start);
    result.end = Some(end);
    if !element_ids.is_empty() {
        let scene = crate::timeline::Scene::parse(svg);
        let (first, last) = match &scene {
            Ok(scene) => {
                let first = scene.frame(start);
                let last = scene.frame(end);
                for note in first.notes.iter().chain(&last.notes) {
                    if !result.notes.contains(note) {
                        result.notes.push(note.clone());
                    }
                }
                (first.svg, last.svg)
            }
            Err(problem) => {
                result.notes.push(format!(
                    "the timeline could not be read, so the drawing as written is used: {problem}"
                ));
                (svg.to_string(), svg.to_string())
            }
        };
        let first = boxes(&first, element_ids);
        let last = boxes(&last, element_ids);
        for (id, (at_start, at_end)) in element_ids.iter().zip(first.into_iter().zip(last)) {
            let moves = match (at_start, at_end) {
                (Some(a), Some(b)) => a.max_edge_distance(&b) > super::resolve::TOLERANCE,
                (a, b) => a.is_some() != b.is_some(),
            };
            result.elements.push(TimedElement {
                id: id.clone(),
                at_start,
                at_end,
                moves,
            });
        }
        if result
            .elements
            .iter()
            .all(|element| element.at_start.is_none() && element.at_end.is_none())
        {
            result.status = ResolutionStatus::Orphaned;
            result
                .notes
                .push("none of the elements was found by id".into());
        }
        result.notes.push(
            "elements are measured at the start and end only; motion in between is not sampled, and text needs fonts to be measured".into(),
        );
    }
    result
}

/// Each element's box in a still frame, by id.
fn boxes(svg: &str, ids: &[String]) -> Vec<Option<Rect>> {
    let (still, _) = crate::layers::still_frame(svg);
    let Ok(tree) = usvg::Tree::from_str(&still, &usvg::Options::default()) else {
        return vec![None; ids.len()];
    };
    ids.iter()
        .map(|id| {
            tree.node_by_id(id).map(|node| {
                let rect = node.abs_bounding_box();
                Rect {
                    x: f64::from(rect.x()),
                    y: f64::from(rect.y()),
                    width: f64::from(rect.width()),
                    height: f64::from(rect.height()),
                }
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk::selector::{LayerSelector, TimeRangeSelector};

    const SCENE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100">
<rect id="kite" x="10" y="10" width="20" height="20" fill="#c33"><animateTransform attributeName="transform" type="translate" from="0 0" to="100 0" dur="4s" fill="freeze"/></rect>
<text x="10" y="90" font-size="10" opacity="0">Hello<set attributeName="opacity" to="1" begin="1s" end="2s"/></text>
</svg>"##;

    #[test]
    fn a_time_range_finds_its_captions_and_where_things_move() {
        let manifest = layer_manifest(SCENE);
        assert!(manifest.experimental);
        assert!(
            manifest
                .layers
                .iter()
                .any(|layer| layer.layer == "motion" && layer.present)
        );
        assert!(
            manifest
                .static_preview_loses
                .iter()
                .any(|line| line.starts_with("motion"))
        );
        let range = Selector::TimeRange(TimeRangeSelector {
            start: 0.0,
            end: 4.0,
        });
        let resolved = resolve_time(SCENE, &range, &["kite".into()]);
        assert_eq!(resolved.status, ResolutionStatus::Resolved);
        let kite = &resolved.elements[0];
        assert!(kite.moves, "{kite:?}");
        assert!((kite.at_end.unwrap().x - 110.0).abs() < 0.5, "{kite:?}");
        let caption_range = Selector::TimeRange(TimeRangeSelector {
            start: 1.2,
            end: 1.5,
        });
        let captions = resolve_time(SCENE, &caption_range, &[]).captions;
        assert_eq!(captions.len(), 1, "{captions:?}");
        assert_eq!(captions[0].text, "Hello");
        let audio = Selector::Layer(LayerSelector {
            layer: "audio".into(),
            id: None,
        });
        assert_eq!(
            resolve_time(SCENE, &audio, &[]).status,
            ResolutionStatus::Orphaned
        );
    }
}
