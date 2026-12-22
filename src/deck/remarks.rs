//! From accepted annotations to revision requests, and back to the
//! annotations that are left.
//!
//! An annotation is made on a file of the finished deck, such as
//! `deck.pptx`. The page and the place it resolves to there are looked up
//! in the layout the deck was composed with, which gives the elements of
//! the page's spec a revision may change.

use std::collections::BTreeSet;
use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

use super::revise::{
    REVISION_FILE, REVISION_FORMAT, REVISION_VERSION, Revision, RevisionRequest, read_base_file,
    read_report,
};
use super::run::failure;
use crate::digest::sha256_hex;
use crate::sdk::locator::identifies_element;
use crate::sdk::resolve::{AnnotationResolution, ResolutionStatus, resolve};
use crate::sdk::{
    Annotation, AnnotationSet, DocumentManifest, ElementIndex, OriginType, Rect, ReviewStatus,
};
use crate::visual_spec::{ElementKind, Rejected};

/// An annotation that made no request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LeftAnnotation {
    pub id: String,
    /// `not-decided`, `rejected`, `no-name`, `no-remark`, `not-found`,
    /// `no-element` or `whole-page`.
    pub reason: &'static str,
    pub message: String,
}

impl LeftAnnotation {
    /// Whether a person accepted it, so that something is still to do
    /// before it is applied.
    #[must_use]
    pub fn accepted(&self) -> bool {
        !matches!(self.reason, "not-decided" | "rejected")
    }
}

/// What [`requests_from_annotations`] made of a sidecar.
#[derive(Clone, Debug, Serialize)]
pub struct AnnotationRequests {
    /// The accepted annotations as requests. A person can still edit them.
    pub revision: Revision,
    pub left: Vec<LeftAnnotation>,
}

/// A place in the deck's own layout, as parts of the page's width and
/// height, so that it can be compared with a page of any size.
struct Placed {
    id: String,
    frame: Rect,
}

struct Page {
    id: String,
    elements: Vec<Placed>,
}

/// Which page of the deck each page of the annotated file is: `None` when
/// the file holds the whole deck, or the index of the one page it holds.
fn annotated_file(
    finished: &Path,
    report: &Value,
    manifest: &DocumentManifest,
) -> Result<Option<usize>, Rejected> {
    let mut files: Vec<(String, Option<usize>)> = report["outputs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|output| Some((output["path"].as_str()?.to_owned(), None)))
        .collect();
    for (index, page) in report["pages"].as_array().into_iter().flatten().enumerate() {
        for kind in ["svg", "png"] {
            if let Some(file) = page["files"][kind].as_str() {
                files.push((file.to_owned(), Some(index)));
            }
        }
    }
    for (file, page) in &files {
        // The report is a file someone can edit: stay inside the folder.
        let inside = Path::new(file)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)));
        if !inside || !finished.join(file).is_file() {
            continue;
        }
        if sha256_hex(&read_base_file(&finished.join(file))?) == manifest.source_sha256 {
            return Ok(*page);
        }
    }
    Err(failure(
        "base-changed",
        format!(
            "{} (SHA-256 {}) is no file of the deck in {}: annotate a file of this deck, or carry the annotations over with docsvg annotate reanchor",
            manifest.source_name,
            manifest.source_sha256,
            finished.display()
        ),
    ))
}

fn read_page(finished: &Path, page: &Value) -> Result<Page, Rejected> {
    let bad = |what: &str| {
        failure(
            "invalid-base",
            format!("page {} of the finished deck {what}", page["id"]),
        )
    };
    let id = page["id"].as_str().ok_or_else(|| bad("has no id"))?;
    let number = page["number"]
        .as_u64()
        .ok_or_else(|| bad("has no number"))?;
    if !crate::visual_spec::valid_id(id) {
        return Err(bad("has an id that cannot be a file name"));
    }
    let path = finished
        .join("pages")
        .join(format!("{number:02}-{id}.sidecar.json"));
    let sidecar: Value = serde_json::from_slice(&read_base_file(&path)?)
        .map_err(|problem| bad(&format!("has a layout that is not JSON: {problem}")))?;
    let number_of = |value: &Value| value.as_f64().filter(|number| number.is_finite());
    let size = |key: &str| {
        number_of(&sidecar["canvas"][key])
            .filter(|size| *size > 0.0)
            .ok_or_else(|| bad("has no canvas size in its layout"))
    };
    let (width, height) = (size("width")?, size("height")?);
    let elements = sidecar["elements"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|element| element["type"] != ElementKind::Group.name())
        .filter_map(|element| {
            let frame = &element["frame"];
            Some(Placed {
                id: element["id"].as_str()?.to_owned(),
                frame: Rect {
                    x: number_of(&frame["x"])? / width,
                    y: number_of(&frame["y"])? / height,
                    width: number_of(&frame["width"])? / width,
                    height: number_of(&frame["height"])? / height,
                },
            })
        })
        .collect();
    Ok(Page {
        id: id.to_owned(),
        elements,
    })
}

/// The elements of the page's spec an annotation is about: by the names
/// the deck file keeps, or else by the place.
fn elements_at(
    page: &Page,
    resolution: &AnnotationResolution,
    manifest: &DocumentManifest,
    index: &ElementIndex,
) -> Vec<String> {
    // The exported shapes are named after the element: `note.text.0`. An id
    // holds no dot.
    let named: BTreeSet<&str> = resolution
        .element_ids
        .iter()
        .filter_map(|id| index.element(id)?.source_id.as_deref())
        .filter(|source| identifies_element(&manifest.source_format, source))
        .filter_map(|source| source.split('.').next())
        .collect();
    let mut found: Vec<String> = page
        .elements
        .iter()
        .filter(|element| named.contains(element.id.as_str()))
        .map(|element| element.id.clone())
        .collect();
    if !found.is_empty() || index.width <= 0.0 || index.height <= 0.0 {
        return found;
    }
    let Some(bbox) = resolution.bbox else {
        return found;
    };
    let region = Rect {
        x: bbox.x / index.width,
        y: bbox.y / index.height,
        width: bbox.width / index.width,
        height: bbox.height / index.height,
    };
    // What the region covers most of; otherwise the smallest box it is in,
    // which is the text and not the card behind it.
    found = page
        .elements
        .iter()
        .filter(|element| {
            element.frame.area() > 0.0
                && region
                    .intersection(&element.frame)
                    .is_some_and(|common| common.area() >= element.frame.area() / 2.0)
        })
        .map(|element| element.id.clone())
        .collect();
    if found.is_empty() {
        found.extend(
            page.elements
                .iter()
                .filter(|element| element.frame.contains_rect(&region, 0.002))
                .min_by(|a, b| a.frame.area().total_cmp(&b.frame.area()))
                .map(|element| element.id.clone()),
        );
    }
    found
}

/// Who accepted the annotation: the name with its last decision, or the
/// author of an annotation a person made as accepted.
fn accepted_by(annotation: &Annotation) -> Option<String> {
    let review = &annotation.review;
    review
        .history
        .iter()
        .rev()
        .find(|event| event.status == review.status)
        .and_then(|event| event.by.clone())
        .or_else(|| {
            (review.history.is_empty() && annotation.origin.origin_type == OriginType::Manual)
                .then(|| annotation.origin.author.clone())
                .flatten()
        })
        .filter(|name| !name.trim().is_empty())
}

/// Where the remark comes from, for the model and the change record. The
/// names of people stay out: the model does not need them.
fn source(annotation: &Annotation, resolution: &AnnotationResolution, text: &[&str]) -> Value {
    let accepted_at = annotation
        .review
        .history
        .iter()
        .rev()
        .find(|event| event.status == annotation.review.status)
        .and_then(|event| event.at.clone());
    let mut source = json!({
        "annotation": annotation.id,
        "annotation_revision": annotation.revision,
        "origin": annotation.origin.origin_type,
        "page_id": resolution.page_id,
        "text": text,
    });
    if let Some(at) = accepted_at {
        source["accepted_at"] = json!(at);
    }
    if !annotation.origin.evidence.is_empty() {
        source["evidence"] = json!(annotation.origin.evidence);
    }
    source
}

/// Turns the accepted annotations of `set`, made on a file of the finished
/// deck in the folder `finished`, into the requests
/// [`revise_deck`](super::revise_deck) takes.
///
/// `manifest` and `indexes` describe the annotated file: `deck.pptx`,
/// `deck.pdf`, or the SVG or PNG of one page. Nothing is accepted here. An
/// annotation without a decision, a name, a comment or a place on one or
/// more elements is left, with the reason.
pub fn requests_from_annotations(
    finished: &Path,
    set: &AnnotationSet,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
) -> Result<AnnotationRequests, Rejected> {
    let (report, _) = read_report(finished)?;
    let single = annotated_file(finished, &report, manifest)?;
    let pages = report["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|page| read_page(finished, page))
        .collect::<Result<Vec<_>, _>>()?;
    let mut requests = Vec::new();
    let mut left = Vec::new();
    for annotation in &set.annotations {
        let mut leave = |reason, message: String| {
            left.push(LeftAnnotation {
                id: annotation.id.clone(),
                reason,
                message,
            });
        };
        match annotation.review.status {
            ReviewStatus::Accepted | ReviewStatus::Corrected => {}
            ReviewStatus::Rejected => {
                leave("rejected", "a person rejected it".into());
                continue;
            }
            ReviewStatus::Proposed | ReviewStatus::NeedsReview => {
                leave("not-decided", "no person has decided on it yet".into());
                continue;
            }
        }
        let Some(accepted_by) = accepted_by(annotation) else {
            leave(
                "no-name",
                "it is accepted, but its review does not say by whom".into(),
            );
            continue;
        };
        let remark = annotation.body.comment.as_deref().unwrap_or("").trim();
        if remark.is_empty() {
            leave(
                "no-remark",
                "it has no comment saying what to change".into(),
            );
            continue;
        }
        let resolution = resolve(annotation, manifest, indexes);
        let index = indexes
            .iter()
            .find(|index| index.page_id == resolution.page_id);
        let (ResolutionStatus::Resolved, Some(index)) = (resolution.status, index) else {
            leave(
                "not-found",
                format!(
                    "its place on {} is {}: {}",
                    manifest.source_name,
                    json!(resolution.status).as_str().unwrap_or_default(),
                    resolution.notes.join("; ")
                ),
            );
            continue;
        };
        let page = single.unwrap_or(index.page_number.saturating_sub(1));
        let Some(page) = pages.get(page) else {
            leave(
                "not-found",
                format!("the deck has no page {}", index.page_number),
            );
            continue;
        };
        let elements = elements_at(page, &resolution, manifest, index);
        if elements.is_empty() {
            leave(
                "no-element",
                format!("there is no element of page {:?} at its place", page.id),
            );
            continue;
        }
        if elements.len() == page.elements.len() {
            leave(
                "whole-page",
                format!(
                    "it covers every element of page {:?}; write a request that names those to change",
                    page.id
                ),
            );
            continue;
        }
        let text: Vec<&str> = resolution
            .element_ids
            .iter()
            .filter_map(|id| index.element(id)?.text.as_deref())
            .collect();
        requests.push(RevisionRequest {
            id: annotation.id.clone(),
            page: page.id.clone(),
            elements,
            remark: remark.to_owned(),
            accepted_by,
            allow_field_changes: false,
            source: Some(source(annotation, &resolution, &text)),
        });
    }
    Ok(AnnotationRequests {
        revision: Revision {
            schema: None,
            revision_version: REVISION_VERSION.into(),
            deck: report["deck"].as_str().unwrap_or_default().to_owned(),
            requests,
        },
        left,
    })
}

/// The ids of the annotations the revision in the folder `revised` applied,
/// by its change record. `manifest` must describe a file of that deck: the
/// annotations that are left are carried over to it.
pub fn applied_annotations(
    revised: &Path,
    manifest: &DocumentManifest,
) -> Result<BTreeSet<String>, Rejected> {
    let (report, _) = read_report(revised)?;
    annotated_file(revised, &report, manifest)?;
    let record: Value = serde_json::from_slice(&read_base_file(&revised.join(REVISION_FILE))?)
        .map_err(|problem| {
            failure(
                "invalid-base",
                format!("{REVISION_FILE} is not JSON: {problem}"),
            )
        })?;
    if record["format"] != REVISION_FORMAT || record["complete"] != true {
        return Err(failure(
            "invalid-base",
            format!("{REVISION_FILE} is not the record of a finished revision"),
        ));
    }
    Ok(record["requests"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|request| request["status"] == "applied")
        .filter_map(|request| request["source"]["annotation"].as_str())
        .map(str::to_owned)
        .collect())
}
