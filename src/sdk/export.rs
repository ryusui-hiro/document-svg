//! Annotations in other formats: JSON Lines, the W3C Web Annotation data
//! model, COCO and YOLO.
//!
//! Formats that hold less than the sidecar lose it, and every export says
//! what it lost in its warnings: COCO and YOLO keep boxes and labels only,
//! not comments, review or provenance; YOLO has no polygons. The sidecar
//! stays the record.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};

use super::annotation::{Annotation, AnnotationSet};
use super::geometry::apply;
use super::manifest::DocumentManifest;
use super::resolve::{AnnotationResolution, ResolutionStatus};
use super::selector::Selector;

/// An export format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    /// One annotation per line.
    Jsonl,
    /// A W3C Web Annotation `AnnotationCollection` (JSON-LD).
    W3c,
    /// COCO object detection JSON: boxes and polygons in page points.
    Coco,
    /// YOLO: one text block per page of `class cx cy w h`, 0..1.
    Yolo,
}

impl ExportFormat {
    pub const NAMES: [&'static str; 4] = ["jsonl", "w3c", "coco", "yolo"];

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "jsonl" => Some(Self::Jsonl),
            "w3c" => Some(Self::W3c),
            "coco" => Some(Self::Coco),
            "yolo" => Some(Self::Yolo),
            _ => None,
        }
    }
}

/// An export and what it left out.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Export {
    pub format: String,
    /// The exported text: JSON, JSON Lines, or YOLO lines.
    pub content: String,
    /// For YOLO: the label file per page id, and the class names in order.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, String>,
    pub warnings: Vec<String>,
}

/// Exports `set` as `format`. COCO and YOLO need the resolutions, to know
/// where on the page each annotation is.
#[must_use]
pub fn export(
    set: &AnnotationSet,
    manifest: &DocumentManifest,
    resolutions: &[AnnotationResolution],
    format: ExportFormat,
) -> Export {
    match format {
        ExportFormat::Jsonl => Export {
            format: "jsonl".into(),
            content: set
                .annotations
                .iter()
                .filter_map(|annotation| serde_json::to_string(annotation).ok())
                .map(|line| line + "\n")
                .collect(),
            files: BTreeMap::new(),
            warnings: Vec::new(),
        },
        ExportFormat::W3c => {
            let (value, warnings) = to_w3c(set, manifest);
            Export {
                format: "w3c".into(),
                content: serde_json::to_string_pretty(&value).unwrap_or_default(),
                files: BTreeMap::new(),
                warnings,
            }
        }
        ExportFormat::Coco => {
            let (value, warnings) = to_coco(set, manifest, resolutions);
            Export {
                format: "coco".into(),
                content: serde_json::to_string_pretty(&value).unwrap_or_default(),
                files: BTreeMap::new(),
                warnings,
            }
        }
        ExportFormat::Yolo => to_yolo(set, manifest, resolutions),
    }
}

/// The W3C Web Annotation form of a sidecar, and what it could not say.
///
/// Rectangles become media-fragment `xywh` selectors in page points
/// (`conformsTo` the Media Fragments URI); polygons, polylines, quads and
/// points become `SvgSelector`s drawn in page points; text quote and
/// position selectors map one to one. Element, source, multi-region, time
/// and layer selectors have no W3C equivalent and are written with a
/// `docsvg:` type, which a W3C consumer will not understand. Only
/// page-point geometry is written as is; other spaces are noted.
#[must_use]
pub fn to_w3c(set: &AnnotationSet, manifest: &DocumentManifest) -> (Value, Vec<String>) {
    let mut warnings = Vec::new();
    let mut extensions = false;
    let items: Vec<Value> = set
        .annotations
        .iter()
        .map(|annotation| {
            let source = format!(
                "urn:sha256:{}#{}",
                annotation
                    .target
                    .source_sha256
                    .clone()
                    .unwrap_or_else(|| manifest.source_sha256.clone()),
                annotation.target.page_id
            );
            let selectors: Vec<Value> = annotation
                .target
                .selectors
                .iter()
                .map(|selector| w3c_selector(selector, &mut extensions, &mut warnings, &annotation.id))
                .collect();
            let selector = if selectors.len() == 1 {
                selectors.into_iter().next().unwrap_or(Value::Null)
            } else {
                // W3C reads several selectors of one target as alternatives
                // for the same segment, as the sidecar does.
                Value::Array(selectors)
            };
            let mut bodies = Vec::new();
            if let Some(comment) = &annotation.body.comment {
                bodies.push(json!({"type": "TextualBody", "value": comment, "purpose": "commenting", "format": "text/plain"}));
            }
            if let Some(label) = &annotation.body.label {
                bodies.push(json!({"type": "TextualBody", "value": label, "purpose": "tagging", "format": "text/plain"}));
            }
            let mut item = json!({
                "id": format!("urn:docsvg:annotation:{}:{}", annotation.target.document_id, annotation.id),
                "type": "Annotation",
                "motivation": motivation(annotation),
                "target": {"source": source, "selector": selector},
                "docsvg:origin": annotation.origin,
                "docsvg:review": annotation.review,
                "docsvg:revision": annotation.revision,
            });
            if !bodies.is_empty() {
                item["body"] = if bodies.len() == 1 { bodies.remove(0) } else { Value::Array(bodies) };
            }
            if let Some(created) = &annotation.created {
                item["created"] = json!(created);
            }
            if let Some(modified) = &annotation.modified {
                item["modified"] = json!(modified);
            }
            if let Some(author) = &annotation.origin.author {
                item["creator"] = json!({"type": "Person", "name": author});
            } else if let Some(model) = &annotation.origin.model {
                item["generator"] = json!({"type": "Software", "name": model});
            }
            item
        })
        .collect();
    if extensions {
        warnings.push(
            "element, source, multi-region, time and layer selectors are written as docsvg: extensions that W3C consumers do not read".into(),
        );
    }
    warnings.push(
        "origin, review and revision are kept under docsvg: keys; W3C has no field for them".into(),
    );
    (
        json!({
            "@context": ["http://www.w3.org/ns/anno.jsonld", {"docsvg": "https://ryusui-hiro.github.io/document-svg/ns/annotation#"}],
            "type": "AnnotationCollection",
            "label": manifest.source_name,
            "total": items.len(),
            "first": {"type": "AnnotationPage", "items": items},
        }),
        warnings,
    )
}

fn motivation(annotation: &Annotation) -> &'static str {
    match annotation.body.kind.as_str() {
        "label" | "tag" => "tagging",
        "highlight" => "highlighting",
        "question" => "questioning",
        "correction" => "editing",
        "bookmark" => "bookmarking",
        _ => "commenting",
    }
}

fn w3c_selector(
    selector: &Selector,
    extensions: &mut bool,
    warnings: &mut Vec<String>,
    id: &str,
) -> Value {
    let frame = selector.frame();
    if let Some(frame) = frame
        && frame.space != super::geometry::CoordinateSpace::PagePt
    {
        warnings.push(format!(
            "{id}: a {} selector in {} space is written in that space; W3C consumers read media fragments as pixels",
            selector.type_name(),
            frame.space.name()
        ));
    }
    let svg_points = |points: &[[f64; 2]]| {
        points
            .iter()
            .map(|[x, y]| format!("{x},{y}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    match selector {
        Selector::Rect(rect) => json!({
            "type": "FragmentSelector",
            "conformsTo": "http://www.w3.org/TR/media-frags/",
            "value": format!("xywh={},{},{},{}", rect.x, rect.y, rect.width, rect.height),
        }),
        Selector::Polygon(polygon) => {
            json!({"type": "SvgSelector", "value": format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><polygon points=\"{}\"/></svg>", svg_points(&polygon.points))})
        }
        Selector::Quad(quad) => {
            json!({"type": "SvgSelector", "value": format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><polygon points=\"{}\"/></svg>", svg_points(&quad.points))})
        }
        Selector::Polyline(line) => {
            json!({"type": "SvgSelector", "value": format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><polyline points=\"{}\"/></svg>", svg_points(&line.points))})
        }
        Selector::Point(point) => {
            json!({"type": "SvgSelector", "value": format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><circle cx=\"{}\" cy=\"{}\" r=\"1\"/></svg>", point.x, point.y)})
        }
        Selector::TextQuote(quote) => {
            let mut value = json!({"type": "TextQuoteSelector", "exact": quote.exact});
            if let Some(prefix) = &quote.prefix {
                value["prefix"] = json!(prefix);
            }
            if let Some(suffix) = &quote.suffix {
                value["suffix"] = json!(suffix);
            }
            value
        }
        Selector::TextPosition(position) => {
            json!({"type": "TextPositionSelector", "start": position.start, "end": position.end})
        }
        other => {
            *extensions = true;
            let mut value = serde_json::to_value(other).unwrap_or(Value::Null);
            if let Some(name) = value.get("type").and_then(Value::as_str).map(String::from) {
                value["type"] = json!(format!("docsvg:{name}"));
            }
            value
        }
    }
}

/// A warning naming the annotations no person has decided on, for a format
/// that cannot say so.
fn unconfirmed_warning(set: &AnnotationSet, format: &str) -> Option<String> {
    let unconfirmed: Vec<&str> = set
        .annotations
        .iter()
        .filter(|annotation| !annotation.review.status.is_decided())
        .map(|annotation| annotation.id.as_str())
        .collect();
    (!unconfirmed.is_empty()).then(|| {
        format!(
            "{} annotation(s) are unconfirmed (proposed or needs_review, no person has decided): {}; {format} has no review state, so they look like confirmed ones there",
            unconfirmed.len(),
            unconfirmed.join(", ")
        )
    })
}

/// COCO detection JSON: one image per page (in points), one category per
/// label, one annotation per resolved annotation with its box and, for
/// regions, its polygon.
#[must_use]
pub fn to_coco(
    set: &AnnotationSet,
    manifest: &DocumentManifest,
    resolutions: &[AnnotationResolution],
) -> (Value, Vec<String>) {
    let mut warnings = vec![
        "COCO keeps boxes, polygons and labels; comments, review state and provenance stay in the sidecar".into(),
        "COCO coordinates are page points: scale by the rendering's pixels per point to match an image".into(),
    ];
    warnings.extend(unconfirmed_warning(set, "COCO"));
    let (categories, category_of) = categories(set);
    let images: Vec<Value> = manifest
        .pages
        .iter()
        .enumerate()
        .map(|(position, page)| {
            json!({"id": position + 1, "file_name": page.svg, "width": page.width, "height": page.height, "docsvg_page_id": page.page_id})
        })
        .collect();
    let mut annotations = Vec::new();
    for annotation in &set.annotations {
        let Some(resolution) = resolved(resolutions, &annotation.id) else {
            warnings.push(format!("{} is not resolved and is left out", annotation.id));
            continue;
        };
        let Some(bbox) = resolution.bbox else {
            warnings.push(format!("{} has no region and is left out", annotation.id));
            continue;
        };
        let image = manifest
            .pages
            .iter()
            .position(|page| page.page_id == resolution.page_id)
            .map_or(0, |position| position + 1);
        let segmentation: Vec<Vec<f64>> = resolution
            .selectors
            .iter()
            .find(|selector| selector.status == ResolutionStatus::Resolved)
            .filter(|selector| selector.closed && selector.outline.len() >= 3)
            .map(|selector| {
                vec![
                    selector
                        .outline
                        .iter()
                        .flat_map(|point| point.to_vec())
                        .collect(),
                ]
            })
            .unwrap_or_default();
        annotations.push(json!({
            "id": annotations.len() + 1,
            "image_id": image,
            "category_id": category_of(annotation),
            "bbox": [bbox.x, bbox.y, bbox.width, bbox.height],
            "area": bbox.area(),
            "segmentation": segmentation,
            "iscrowd": 0,
            "docsvg_annotation_id": annotation.id,
        }));
    }
    (
        json!({
            "info": {"description": format!("{} annotations", manifest.source_name), "version": set.revision.to_string()},
            "images": images,
            "categories": categories,
            "annotations": annotations,
        }),
        warnings,
    )
}

fn categories(set: &AnnotationSet) -> (Vec<Value>, impl Fn(&Annotation) -> usize) {
    let mut names: Vec<String> = Vec::new();
    for annotation in &set.annotations {
        let name = label_of(annotation);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let categories = names
        .iter()
        .enumerate()
        .map(|(position, name)| json!({"id": position + 1, "name": name}))
        .collect();
    let lookup = move |annotation: &Annotation| {
        let name = label_of(annotation);
        names
            .iter()
            .position(|known| *known == name)
            .map_or(0, |position| position + 1)
    };
    (categories, lookup)
}

fn label_of(annotation: &Annotation) -> String {
    annotation
        .body
        .label
        .clone()
        .unwrap_or_else(|| annotation.body.kind.clone())
}

fn resolved<'a>(
    resolutions: &'a [AnnotationResolution],
    id: &str,
) -> Option<&'a AnnotationResolution> {
    resolutions.iter().find(|resolution| {
        resolution.annotation_id == id && resolution.status == ResolutionStatus::Resolved
    })
}

/// YOLO labels: per page, `class cx cy w h` normalized to 0..1.
#[must_use]
pub fn to_yolo(
    set: &AnnotationSet,
    manifest: &DocumentManifest,
    resolutions: &[AnnotationResolution],
) -> Export {
    let mut warnings = vec![
        "YOLO keeps a class and a box; polygons, comments, review state and provenance stay in the sidecar".into(),
    ];
    warnings.extend(unconfirmed_warning(set, "YOLO"));
    let mut classes: Vec<String> = Vec::new();
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    for annotation in &set.annotations {
        let Some(resolution) = resolved(resolutions, &annotation.id) else {
            warnings.push(format!("{} is not resolved and is left out", annotation.id));
            continue;
        };
        let (Some(bbox), Some(page)) = (resolution.bbox, manifest.page(&resolution.page_id)) else {
            warnings.push(format!("{} has no region and is left out", annotation.id));
            continue;
        };
        let label = label_of(annotation);
        let class = classes
            .iter()
            .position(|known| *known == label)
            .unwrap_or_else(|| {
                classes.push(label);
                classes.len() - 1
            });
        let [cx, cy] = apply(
            page.transforms.page_to_normalized,
            [bbox.x + bbox.width / 2.0, bbox.y + bbox.height / 2.0],
        );
        let line = format!(
            "{class} {cx:.6} {cy:.6} {:.6} {:.6}\n",
            bbox.width / page.width,
            bbox.height / page.height
        );
        files
            .entry(format!("{}.txt", page.page_id))
            .or_default()
            .push_str(&line);
    }
    let names: String = classes.iter().map(|name| format!("{name}\n")).collect();
    files.insert("classes.txt".into(), names.clone());
    Export {
        format: "yolo".into(),
        content: names,
        files,
        warnings,
    }
}
