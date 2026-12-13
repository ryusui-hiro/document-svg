//! Turning selectors into places on a page, finding what is under a point,
//! and carrying annotations to a new revision.
//!
//! Resolution never guesses. A selector that finds nothing is `orphaned`; one
//! that finds several equally good places is `ambiguous` and lists them as
//! candidates; alternatives that point at different places make the
//! annotation `ambiguous` too. A person decides those.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::annotation::{Annotation, AnnotationSet, ReanchorRecord};
use super::geometry::{Point, Rect, apply, point_in_polygon, space_to_page};
use super::manifest::{DocumentManifest, ElementEntry, ElementIndex, NodeType, PageManifest};
use super::selector::{
    ElementSelector, Frame, PolygonSelector, RectSelector, Selector, SourceSelector,
    TextPositionSelector, TextQuoteSelector,
};

/// How well a selector or an annotation was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResolutionStatus {
    /// Found in one place.
    Resolved,
    /// Not found.
    Orphaned,
    /// Found in more than one place; see the candidates.
    Ambiguous,
    /// Made on another revision or rendition: re-anchor it first.
    Stale,
    /// Malformed, or not resolvable on this page.
    Invalid,
    /// A selector this resolver does not handle (extension or experimental
    /// selectors outside [`super::media`]).
    Unsupported,
}

/// One place a selector could mean.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_range: Option<[usize; 2]>,
}

/// What one selector resolved to, in page points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectorResolution {
    pub selector_type: String,
    pub status: ResolutionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    /// The outline in page points: a polygon, a quad, or a polyline's
    /// points (see `closed`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outline: Vec<Point>,
    #[serde(default)]
    pub closed: bool,
    /// Elements the selector names, or that lie inside its region.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_range: Option<[usize; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<Candidate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<SelectorResolution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl SelectorResolution {
    fn new(selector: &Selector, status: ResolutionStatus) -> Self {
        Self {
            selector_type: selector.type_name().into(),
            status,
            bbox: None,
            outline: Vec::new(),
            closed: false,
            element_ids: Vec::new(),
            text_range: None,
            candidates: Vec::new(),
            parts: Vec::new(),
            message: None,
        }
    }

    fn failed(selector: &Selector, status: ResolutionStatus, message: impl Into<String>) -> Self {
        let mut resolution = Self::new(selector, status);
        resolution.message = Some(message.into());
        resolution
    }
}

/// What one annotation resolved to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationResolution {
    pub annotation_id: String,
    pub page_id: String,
    pub status: ResolutionStatus,
    /// The region of the first resolved selector, in page points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
    pub selectors: Vec<SelectorResolution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// Points this close are the same place: half a point, the round-trip
/// tolerance the SDK is held to.
pub const TOLERANCE: f64 = 0.5;

/// Resolves every annotation of a sidecar.
#[must_use]
pub fn resolve_all(
    set: &AnnotationSet,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
) -> Vec<AnnotationResolution> {
    set.annotations
        .iter()
        .map(|annotation| resolve(annotation, manifest, indexes))
        .collect()
}

/// Resolves one annotation on the revision and rendition `manifest`
/// describes.
#[must_use]
pub fn resolve(
    annotation: &Annotation,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
) -> AnnotationResolution {
    let target = &annotation.target;
    let mut result = AnnotationResolution {
        annotation_id: annotation.id.clone(),
        page_id: target.page_id.clone(),
        status: ResolutionStatus::Invalid,
        bbox: None,
        element_ids: Vec::new(),
        selectors: Vec::new(),
        notes: Vec::new(),
    };
    if target.document_id != manifest.document_id {
        result.notes.push(format!(
            "the annotation is for {}, the manifest for {}",
            target.document_id, manifest.document_id
        ));
        return result;
    }
    let stale_source = target
        .source_sha256
        .as_ref()
        .is_some_and(|sha| *sha != manifest.source_sha256);
    let stale_rendition = target
        .rendition_id
        .as_ref()
        .is_some_and(|rendition| *rendition != manifest.rendition_id);
    if stale_source || stale_rendition {
        result.status = ResolutionStatus::Stale;
        result.notes.push(if stale_source {
            "made on another revision of the source; re-anchor it".into()
        } else {
            "made on another rendition of the source; re-anchor it".into()
        });
        return result;
    }
    let Some(page) = manifest.page(&target.page_id) else {
        result
            .notes
            .push(format!("the document has no page {}", target.page_id));
        return result;
    };
    let Some(index) = indexes.iter().find(|index| index.page_id == target.page_id) else {
        result
            .notes
            .push(format!("no element index for {} was given", target.page_id));
        return result;
    };
    result.selectors = target
        .selectors
        .iter()
        .map(|selector| resolve_selector(selector, page, index))
        .collect();
    let resolved: Vec<&SelectorResolution> = result
        .selectors
        .iter()
        .filter(|selector| selector.status == ResolutionStatus::Resolved)
        .collect();
    result.status = if let Some(first) = resolved.first() {
        result.bbox = first.bbox;
        result.element_ids = first.element_ids.clone();
        // Alternatives that land in different places cannot all be right.
        let disagree = resolved
            .iter()
            .skip(1)
            .any(|other| match (first.bbox, other.bbox) {
                (Some(a), Some(b)) => !regions_agree(&a, &b),
                _ => false,
            });
        if disagree {
            result
                .notes
                .push("the selectors point at different places on the page".into());
            ResolutionStatus::Ambiguous
        } else {
            ResolutionStatus::Resolved
        }
    } else {
        let statuses: Vec<ResolutionStatus> = result
            .selectors
            .iter()
            .map(|selector| selector.status)
            .collect();
        [
            ResolutionStatus::Ambiguous,
            ResolutionStatus::Orphaned,
            ResolutionStatus::Unsupported,
        ]
        .into_iter()
        .find(|status| statuses.contains(status))
        .unwrap_or(ResolutionStatus::Invalid)
    };
    result
}

/// Two boxes for the same thing: one holds the other, or they overlap.
fn regions_agree(a: &Rect, b: &Rect) -> bool {
    a.contains_rect(b, TOLERANCE)
        || b.contains_rect(a, TOLERANCE)
        || a.intersection(b)
            .is_some_and(|overlap| overlap.area() > 0.0)
        || a.max_edge_distance(b) <= TOLERANCE
}

/// Resolves one selector on one page.
#[must_use]
pub fn resolve_selector(
    selector: &Selector,
    page: &PageManifest,
    index: &ElementIndex,
) -> SelectorResolution {
    match selector {
        Selector::Element(ElementSelector { id }) => {
            let elements = index.subtree(id);
            let Some(root) = elements.first() else {
                return SelectorResolution::failed(
                    selector,
                    ResolutionStatus::Orphaned,
                    format!("{} has no element {id}", index.page_id),
                );
            };
            let mut resolution = SelectorResolution::new(selector, ResolutionStatus::Resolved);
            resolution.bbox = root.bbox;
            if let Some(quad) = root.quad {
                resolution.outline = quad.to_vec();
                resolution.closed = true;
            }
            resolution.element_ids = vec![root.element_id.clone()];
            resolution.text_range = text_range_of(&elements);
            resolution
        }
        Selector::Source(SourceSelector { source_id }) => {
            let elements: Vec<&ElementEntry> = index
                .elements
                .iter()
                .filter(|element| element.source_id.as_deref() == Some(source_id.as_str()))
                .collect();
            if elements.is_empty() {
                return SelectorResolution::failed(
                    selector,
                    ResolutionStatus::Orphaned,
                    format!(
                        "no element on {} carries source id {source_id}",
                        index.page_id
                    ),
                );
            }
            let mut resolution = SelectorResolution::new(selector, ResolutionStatus::Resolved);
            resolution.bbox = union(elements.iter().filter_map(|element| element.bbox));
            resolution.element_ids = top_level(&elements);
            resolution.text_range = text_range_of(&elements);
            resolution
        }
        Selector::Rect(RectSelector {
            frame,
            x,
            y,
            width,
            height,
        }) => {
            let corners = Rect {
                x: *x,
                y: *y,
                width: *width,
                height: *height,
            }
            .corners();
            region(selector, frame, &corners, true, page, index)
        }
        Selector::Polygon(PolygonSelector { frame, points }) => {
            if points.len() < 3 {
                return SelectorResolution::failed(
                    selector,
                    ResolutionStatus::Invalid,
                    "a polygon needs 3 points",
                );
            }
            region(selector, frame, points, true, page, index)
        }
        Selector::Quad(quad) => region(selector, &quad.frame, &quad.points, true, page, index),
        Selector::Polyline(line) => {
            if line.points.len() < 2 {
                return SelectorResolution::failed(
                    selector,
                    ResolutionStatus::Invalid,
                    "a polyline needs 2 points",
                );
            }
            region(selector, &line.frame, &line.points, false, page, index)
        }
        Selector::Point(point) => {
            let matrix = match space_to_page(page, point.frame.space, point.frame.viewport.as_ref())
            {
                Ok(matrix) => matrix,
                Err(message) => {
                    return SelectorResolution::failed(
                        selector,
                        ResolutionStatus::Invalid,
                        message,
                    );
                }
            };
            let at = apply(matrix, [point.x, point.y]);
            if !on_page(&[at], page) {
                return SelectorResolution::failed(
                    selector,
                    ResolutionStatus::Invalid,
                    "the point is off the page",
                );
            }
            let mut resolution = SelectorResolution::new(selector, ResolutionStatus::Resolved);
            resolution.bbox = Some(Rect {
                x: at[0],
                y: at[1],
                width: 0.0,
                height: 0.0,
            });
            resolution.outline = vec![at];
            resolution.element_ids = hit_test(index, at, &HitTestOptions::default())
                .into_iter()
                .take(1)
                .map(|hit| hit.element_id)
                .collect();
            resolution
        }
        Selector::TextQuote(quote) => resolve_quote(selector, quote, index),
        Selector::TextPosition(TextPositionSelector { start, end }) => {
            if start > end || *end > index.text.chars().count() {
                return SelectorResolution::failed(
                    selector,
                    ResolutionStatus::Invalid,
                    "the range is outside the page text",
                );
            }
            let mut resolution = SelectorResolution::new(selector, ResolutionStatus::Resolved);
            fill_text_range(&mut resolution, [*start, *end], index);
            resolution
        }
        Selector::MultiRegion(multi) => {
            let parts: Vec<SelectorResolution> = multi
                .selectors
                .iter()
                .map(|inner| resolve_selector(inner, page, index))
                .collect();
            let status = [
                ResolutionStatus::Invalid,
                ResolutionStatus::Unsupported,
                ResolutionStatus::Orphaned,
                ResolutionStatus::Ambiguous,
            ]
            .into_iter()
            .find(|status| parts.iter().any(|part| part.status == *status))
            .unwrap_or(ResolutionStatus::Resolved);
            let mut resolution = SelectorResolution::new(selector, status);
            if parts.is_empty() {
                resolution.status = ResolutionStatus::Invalid;
                resolution.message = Some("a multi-region selector needs regions".into());
            }
            resolution.bbox = union(parts.iter().filter_map(|part| part.bbox));
            let mut ids = BTreeSet::new();
            resolution.element_ids = parts
                .iter()
                .flat_map(|part| part.element_ids.iter().cloned())
                .filter(|id| ids.insert(id.clone()))
                .collect();
            resolution.parts = parts;
            resolution
        }
        Selector::TimeRange(_) | Selector::Layer(_) => SelectorResolution::failed(
            selector,
            ResolutionStatus::Unsupported,
            "time and layer selectors are experimental and resolve against the SVG with sdk::media",
        ),
        Selector::Extension(_) => SelectorResolution::failed(
            selector,
            ResolutionStatus::Unsupported,
            format!(
                "{} is not a selector this version reads",
                selector.type_name()
            ),
        ),
    }
}

fn region(
    selector: &Selector,
    frame: &Frame,
    points: &[Point],
    closed: bool,
    page: &PageManifest,
    index: &ElementIndex,
) -> SelectorResolution {
    let matrix = match space_to_page(page, frame.space, frame.viewport.as_ref()) {
        Ok(matrix) => matrix,
        Err(message) => {
            return SelectorResolution::failed(selector, ResolutionStatus::Invalid, message);
        }
    };
    if !points
        .iter()
        .all(|point| point[0].is_finite() && point[1].is_finite())
    {
        return SelectorResolution::failed(
            selector,
            ResolutionStatus::Invalid,
            "coordinates must be finite",
        );
    }
    let outline: Vec<Point> = points.iter().map(|point| apply(matrix, *point)).collect();
    let Some(bbox) = Rect::around(&outline) else {
        return SelectorResolution::failed(selector, ResolutionStatus::Invalid, "no points");
    };
    if !on_page(&outline, page) {
        return SelectorResolution::failed(
            selector,
            ResolutionStatus::Invalid,
            "the region is off the page",
        );
    }
    let mut resolution = SelectorResolution::new(selector, ResolutionStatus::Resolved);
    resolution.bbox = Some(bbox);
    if closed {
        let inside: Vec<&ElementEntry> = index
            .elements
            .iter()
            .filter(|element| element.visible)
            .filter(|element| {
                element.bbox.is_some_and(|rect| {
                    rect.corners()
                        .iter()
                        .all(|corner| point_in_polygon(*corner, &outline, TOLERANCE))
                })
            })
            .collect();
        resolution.element_ids = top_level(&inside);
    }
    resolution.outline = outline;
    resolution.closed = closed;
    resolution
}

fn on_page(points: &[Point], page: &PageManifest) -> bool {
    let sheet = Rect {
        x: 0.0,
        y: 0.0,
        width: page.width,
        height: page.height,
    };
    match Rect::around(points) {
        Some(bbox) => {
            sheet.intersection(&bbox).is_some()
                || points
                    .iter()
                    .any(|point| sheet.contains_point(*point, TOLERANCE))
        }
        None => false,
    }
}

fn resolve_quote(
    selector: &Selector,
    quote: &TextQuoteSelector,
    index: &ElementIndex,
) -> SelectorResolution {
    let matches = find_quote(&index.text, quote);
    match matches.len() {
        0 => SelectorResolution::failed(
            selector,
            ResolutionStatus::Orphaned,
            format!("{:?} is not in the text of {}", quote.exact, index.page_id),
        ),
        1 => {
            let mut resolution = SelectorResolution::new(selector, ResolutionStatus::Resolved);
            fill_text_range(&mut resolution, matches[0], index);
            resolution
        }
        _ => {
            let mut resolution = SelectorResolution::new(selector, ResolutionStatus::Ambiguous);
            resolution.message = Some(format!(
                "{:?} occurs {} times on {}; add a prefix or suffix",
                quote.exact,
                matches.len(),
                index.page_id
            ));
            resolution.candidates = matches
                .iter()
                .map(|range| {
                    let mut candidate =
                        SelectorResolution::new(selector, ResolutionStatus::Resolved);
                    fill_text_range(&mut candidate, *range, index);
                    Candidate {
                        bbox: candidate.bbox,
                        element_ids: candidate.element_ids,
                        text_range: Some(*range),
                    }
                })
                .collect();
            resolution
        }
    }
}

/// Every place `quote` occurs in `text`, as code-point ranges, narrowed by
/// its prefix and suffix where they tell occurrences apart.
#[must_use]
pub fn find_quote(text: &str, quote: &TextQuoteSelector) -> Vec<[usize; 2]> {
    if quote.exact.is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let exact: Vec<char> = quote.exact.chars().collect();
    let mut found = Vec::new();
    if exact.len() <= chars.len() {
        for start in 0..=chars.len() - exact.len() {
            if chars[start..start + exact.len()] == exact[..] {
                found.push([start, start + exact.len()]);
            }
        }
    }
    if found.len() <= 1 {
        return found;
    }
    let prefix: Vec<char> = quote.prefix.as_deref().unwrap_or("").chars().collect();
    let suffix: Vec<char> = quote.suffix.as_deref().unwrap_or("").chars().collect();
    let narrowed: Vec<[usize; 2]> = found
        .iter()
        .copied()
        .filter(|[start, end]| {
            (prefix.is_empty()
                || (*start >= prefix.len() && chars[start - prefix.len()..*start] == prefix[..]))
                && (suffix.is_empty()
                    || (end + suffix.len() <= chars.len()
                        && chars[*end..end + suffix.len()] == suffix[..]))
        })
        .collect();
    if narrowed.is_empty() { found } else { narrowed }
}

fn fill_text_range(resolution: &mut SelectorResolution, range: [usize; 2], index: &ElementIndex) {
    resolution.text_range = Some(range);
    let elements: Vec<&ElementEntry> = index
        .elements
        .iter()
        .filter(|element| {
            element
                .text_range
                .is_some_and(|[start, end]| start < range[1] && range[0] < end.max(start + 1))
        })
        .collect();
    resolution.bbox = union(elements.iter().filter_map(|element| element.bbox));
    resolution.element_ids = elements
        .iter()
        .map(|element| element.element_id.clone())
        .collect();
}

fn text_range_of(elements: &[&ElementEntry]) -> Option<[usize; 2]> {
    let ranges: Vec<[usize; 2]> = elements
        .iter()
        .filter_map(|element| element.text_range)
        .collect();
    let start = ranges.iter().map(|range| range[0]).min()?;
    let end = ranges.iter().map(|range| range[1]).max()?;
    Some([start, end])
}

fn union(rects: impl Iterator<Item = Rect>) -> Option<Rect> {
    rects.reduce(|a, b| a.union(&b))
}

/// The elements of `elements` whose parent is not also in it.
fn top_level(elements: &[&ElementEntry]) -> Vec<String> {
    let ids: BTreeSet<&str> = elements
        .iter()
        .map(|element| element.element_id.as_str())
        .collect();
    elements
        .iter()
        .filter(|element| {
            element
                .parent_id
                .as_deref()
                .is_none_or(|parent| !ids.contains(parent))
        })
        .map(|element| element.element_id.clone())
        .collect()
}

/// Choices for [`hit_test`].
#[derive(Clone, Copy, Debug)]
pub struct HitTestOptions {
    /// How far outside an element a point still hits it, in points.
    pub tolerance: f64,
    /// Report groups as well as what they hold.
    pub include_groups: bool,
    /// Report elements that are not drawn (no paint, no opacity, clipped).
    pub include_hidden: bool,
}

impl Default for HitTestOptions {
    fn default() -> Self {
        Self {
            tolerance: TOLERANCE,
            include_groups: false,
            include_hidden: false,
        }
    }
}

/// An element under a point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub element_id: String,
    pub paint_order: usize,
    pub node_type: NodeType,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// True when the hit is judged by the element's box or quad rather than
    /// its drawn outline: a point in a path's box may miss the path itself.
    pub by_box: bool,
}

/// The elements under page point `at`, topmost first. Text and images are
/// tested against their quad, paths and groups against their box, and
/// everything against its clip box.
#[must_use]
pub fn hit_test(index: &ElementIndex, at: Point, options: &HitTestOptions) -> Vec<Hit> {
    let mut hits: Vec<Hit> = index
        .elements
        .iter()
        .filter(|element| options.include_hidden || element.visible)
        .filter(|element| options.include_groups || element.node_type != NodeType::Group)
        .filter(|element| {
            element
                .clip_bbox
                .is_none_or(|clip| clip.contains_point(at, options.tolerance))
        })
        .filter(|element| match (element.quad, element.bbox) {
            (Some(quad), _) => point_in_polygon(at, &quad, options.tolerance),
            (None, Some(bbox)) => bbox.contains_point(at, options.tolerance),
            (None, None) => false,
        })
        .map(|element| Hit {
            element_id: element.element_id.clone(),
            paint_order: element.paint_order,
            node_type: element.node_type,
            role: element.role.clone(),
            source_id: element.source_id.clone(),
            bbox: element.bbox,
            text: element.text.clone(),
            by_box: true,
        })
        .collect();
    hits.sort_by(|a, b| b.paint_order.cmp(&a.paint_order));
    hits
}

/// Elements inside (`contained`) or touching a page-point rectangle, in
/// paint order.
#[must_use]
pub fn query_region<'a>(
    index: &'a ElementIndex,
    region: &Rect,
    contained: bool,
) -> Vec<&'a ElementEntry> {
    index
        .elements
        .iter()
        .filter(|element| {
            element.bbox.is_some_and(|bbox| {
                if contained {
                    region.contains_rect(&bbox, TOLERANCE)
                } else {
                    region.intersection(&bbox).is_some()
                }
            })
        })
        .collect()
}

/// The outcome of carrying one annotation to a new revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReanchorResult {
    pub annotation_id: String,
    /// `resolved`, `orphaned` or `ambiguous` (or `invalid` when the
    /// annotation does not resolve on its own revision either).
    pub status: ResolutionStatus,
    /// How it was found: `same-rendition`, `source-id`, `element-id`,
    /// `text`, `geometry-unchanged`, or `none`.
    pub method: String,
    /// The annotation retargeted to the new revision, when resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<Annotation>,
    /// For an ambiguous result: where it could be.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<ReanchorCandidate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// A place on the new revision an annotation could belong.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReanchorCandidate {
    pub page_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_range: Option<[usize; 2]>,
}

/// What the annotation was anchored to on the old revision.
struct OldAnchor<'a> {
    page_id: String,
    bbox: Option<Rect>,
    elements: Vec<&'a ElementEntry>,
    quote: Option<TextQuoteSelector>,
}

/// Carries every annotation of a sidecar to a new revision.
#[must_use]
pub fn reanchor_all(
    set: &AnnotationSet,
    old: (&DocumentManifest, &[ElementIndex]),
    new: (&DocumentManifest, &[ElementIndex]),
) -> Vec<ReanchorResult> {
    set.annotations
        .iter()
        .map(|annotation| reanchor(annotation, old, new))
        .collect()
}

/// Carries an annotation made on `old` to `new`.
///
/// What the annotation pointed at on the old revision is looked for on the
/// new one, by the most reliable evidence first: the source ids the reader
/// recorded, the element ids (when they are the source's own, not
/// positional), the text, and last the page geometry when what lies in
/// the region has not changed. The first that finds exactly one place
/// wins; one that finds several makes the result `ambiguous`; when none
/// finds anything it is `orphaned`. Pure geometry is never moved.
#[must_use]
pub fn reanchor(
    annotation: &Annotation,
    old: (&DocumentManifest, &[ElementIndex]),
    new: (&DocumentManifest, &[ElementIndex]),
) -> ReanchorResult {
    let (old_manifest, old_indexes) = old;
    let (new_manifest, new_indexes) = new;
    let mut result = ReanchorResult {
        annotation_id: annotation.id.clone(),
        status: ResolutionStatus::Orphaned,
        method: "none".into(),
        annotation: None,
        candidates: Vec::new(),
        notes: Vec::new(),
    };
    if old_manifest.rendition_id == new_manifest.rendition_id {
        result.status = ResolutionStatus::Resolved;
        result.method = "same-rendition".into();
        result.annotation = Some(annotation.clone());
        return result;
    }
    let mut on_old = annotation.clone();
    on_old.target.document_id = old_manifest.document_id.clone();
    let resolution = resolve(&on_old, old_manifest, old_indexes);
    if resolution.status != ResolutionStatus::Resolved {
        result.status = ResolutionStatus::Invalid;
        result.notes.push(format!(
            "the annotation is {:?} on its own revision, so there is nothing to carry over",
            resolution.status
        ));
        result.notes.extend(resolution.notes);
        return result;
    }
    let Some(old_index) = old_indexes
        .iter()
        .find(|index| index.page_id == annotation.target.page_id)
    else {
        return result;
    };
    let anchor = old_anchor(annotation, &resolution, old_index);
    let pages_in_order = page_order(new_indexes, &anchor.page_id);

    // 1. Source ids the reader recorded.
    let format = old_manifest.source_format.as_str();
    let source_ids: BTreeSet<&str> = anchor
        .elements
        .iter()
        .filter_map(|element| element.source_id.as_deref())
        .filter(|id| {
            super::locator::identifies_element(format, id) && !is_coarse_source_id(id, old_index)
        })
        .collect();
    if !source_ids.is_empty() {
        let old_bbox = union(
            old_index
                .elements
                .iter()
                .filter(|element| {
                    element
                        .source_id
                        .as_deref()
                        .is_some_and(|id| source_ids.contains(id))
                })
                .filter_map(|element| element.bbox),
        );
        let places = find_places(&pages_in_order, old_bbox, |element| {
            element
                .source_id
                .as_deref()
                .is_some_and(|id| source_ids.contains(id))
        });
        if let Some(outcome) = decide(&mut result, places, "source-id") {
            return finish_reanchor(
                result,
                outcome,
                annotation,
                &anchor,
                old_manifest,
                new_manifest,
            );
        }
    }
    // 2. Element ids that are the source's own (not positional `@` ids),
    // with the same kind and text.
    let stable: Vec<&&ElementEntry> = anchor
        .elements
        .iter()
        .filter(|element| !element.element_id.starts_with('@'))
        .collect();
    if !stable.is_empty() {
        let old_bbox = union(stable.iter().filter_map(|element| element.bbox));
        let places = find_places(&pages_in_order, old_bbox, |element| {
            stable.iter().any(|old| same_element(old, element))
        });
        if let Some(outcome) = decide(&mut result, places, "element-id") {
            return finish_reanchor(
                result,
                outcome,
                annotation,
                &anchor,
                old_manifest,
                new_manifest,
            );
        }
    }
    // 3. The text.
    if let Some(quote) = &anchor.quote {
        let old_bbox = find_quote(&old_index.text, quote)
            .first()
            .and_then(|range| {
                let mut found = SelectorResolution::new(
                    &Selector::TextQuote(quote.clone()),
                    ResolutionStatus::Resolved,
                );
                fill_text_range(&mut found, *range, old_index);
                found.bbox
            });
        let mut places = Vec::new();
        for index in &pages_in_order {
            for range in find_quote(&index.text, quote) {
                let mut found = SelectorResolution::new(
                    &Selector::TextQuote(quote.clone()),
                    ResolutionStatus::Resolved,
                );
                fill_text_range(&mut found, range, index);
                places.push(Place {
                    page_id: index.page_id.clone(),
                    bbox: found.bbox,
                    old_bbox,
                    element_ids: found.element_ids,
                    text_range: Some(range),
                });
            }
            // A unique match on the annotation's own page is preferred to
            // matches elsewhere.
            if index.page_id == anchor.page_id && places.len() == 1 {
                break;
            }
        }
        if let Some(outcome) = decide(&mut result, places, "text") {
            return finish_reanchor(
                result,
                outcome,
                annotation,
                &anchor,
                old_manifest,
                new_manifest,
            );
        }
    }
    // 4. Geometry, only where nothing in the region changed.
    if let (Some(bbox), Some(new_index), Some(old_page), Some(new_page)) = (
        anchor.bbox,
        new_indexes
            .iter()
            .find(|index| index.page_id == anchor.page_id),
        old_manifest.page(&anchor.page_id),
        new_manifest.page(&anchor.page_id),
    ) {
        let same_page = (old_page.width - new_page.width).abs() <= TOLERANCE
            && (old_page.height - new_page.height).abs() <= TOLERANCE;
        if same_page && region_signature(old_index, &bbox) == region_signature(new_index, &bbox) {
            let outcome = Place {
                page_id: anchor.page_id.clone(),
                bbox: Some(bbox),
                old_bbox: Some(bbox),
                element_ids: query_region(new_index, &bbox, true)
                    .iter()
                    .map(|element| element.element_id.clone())
                    .collect(),
                text_range: None,
            };
            result.method = "geometry-unchanged".into();
            return finish_reanchor(
                result,
                outcome,
                annotation,
                &anchor,
                old_manifest,
                new_manifest,
            );
        }
        result.notes.push(
            "what lies in the annotated region changed, so its geometry is not carried over".into(),
        );
    }
    result.status = if result.candidates.is_empty() {
        ResolutionStatus::Orphaned
    } else {
        ResolutionStatus::Ambiguous
    };
    result
}

/// A place on the new revision.
#[derive(Clone, Debug)]
struct Place {
    page_id: String,
    bbox: Option<Rect>,
    /// Where the same evidence was on the old revision: geometry selectors
    /// keep their place relative to it.
    old_bbox: Option<Rect>,
    element_ids: Vec<String>,
    text_range: Option<[usize; 2]>,
}

/// One place wins; several make the result ambiguous (the candidates are
/// kept and later evidence may still settle it); none lets the next
/// evidence try.
fn decide(result: &mut ReanchorResult, places: Vec<Place>, method: &str) -> Option<Place> {
    match places.len() {
        0 => None,
        1 => {
            result.method = method.into();
            places.into_iter().next()
        }
        count => {
            if result.candidates.is_empty() {
                result.method = method.into();
                result
                    .notes
                    .push(format!("{method} matches {count} places"));
                result.candidates = places
                    .into_iter()
                    .map(|place| ReanchorCandidate {
                        page_id: place.page_id,
                        bbox: place.bbox,
                        element_ids: place.element_ids,
                        text_range: place.text_range,
                    })
                    .collect();
            }
            None
        }
    }
}

fn old_anchor<'a>(
    annotation: &Annotation,
    resolution: &AnnotationResolution,
    index: &'a ElementIndex,
) -> OldAnchor<'a> {
    let mut elements: Vec<&ElementEntry> = Vec::new();
    for id in &resolution.element_ids {
        for element in index.subtree(id) {
            if !elements
                .iter()
                .any(|known| known.element_id == element.element_id)
            {
                elements.push(element);
            }
        }
    }
    let quote = annotation
        .target
        .selectors
        .iter()
        .find_map(|selector| match selector {
            Selector::TextQuote(quote) => Some(quote.clone()),
            _ => None,
        })
        .or_else(|| {
            let range = resolution
                .selectors
                .iter()
                .find(|selector| selector.status == ResolutionStatus::Resolved)
                .and_then(|selector| selector.text_range)?;
            quote_for(&index.text, range)
        });
    OldAnchor {
        page_id: annotation.target.page_id.clone(),
        bbox: resolution.bbox,
        elements,
        quote,
    }
}

/// A quote for `range` of `text` with up to 32 code points of context.
pub(crate) fn quote_for(text: &str, range: [usize; 2]) -> Option<TextQuoteSelector> {
    let chars: Vec<char> = text.chars().collect();
    if range[0] >= range[1] || range[1] > chars.len() {
        return None;
    }
    let before = range[0].saturating_sub(32);
    let after = (range[1] + 32).min(chars.len());
    Some(TextQuoteSelector {
        exact: chars[range[0]..range[1]].iter().collect(),
        prefix: Some(chars[before..range[0]].iter().collect())
            .filter(|value: &String| !value.is_empty()),
        suffix: Some(chars[range[1]..after].iter().collect())
            .filter(|value: &String| !value.is_empty()),
    })
}

/// The same element in two revisions: same id, same kind, and the same
/// text, or for an element without text the same size.
fn same_element(old: &ElementEntry, new: &ElementEntry) -> bool {
    old.element_id == new.element_id
        && old.node_type == new.node_type
        && old.text == new.text
        && (old.text.is_some()
            || match (old.bbox, new.bbox) {
                (Some(a), Some(b)) => {
                    (a.width - b.width).abs() <= TOLERANCE
                        && (a.height - b.height).abs() <= TOLERANCE
                }
                (a, b) => a.is_none() && b.is_none(),
            })
}

/// A source id every element of a page shares, such as a PDF page id or a
/// sheet name, says nothing about which element is meant.
fn is_coarse_source_id(id: &str, index: &ElementIndex) -> bool {
    let carrying = index
        .elements
        .iter()
        .filter(|element| element.source_id.as_deref() == Some(id))
        .count();
    carrying * 2 > index.elements.len().max(2)
}

/// The new pages, the annotation's own page first.
fn page_order<'a>(indexes: &'a [ElementIndex], first: &str) -> Vec<&'a ElementIndex> {
    let mut pages: Vec<&ElementIndex> = indexes.iter().collect();
    pages.sort_by_key(|index| index.page_id != first);
    pages
}

/// Where elements matching `matches` are: one place per page that has any,
/// the annotation's page first. Matches on the annotation's own page win
/// over matches elsewhere.
fn find_places(
    pages: &[&ElementIndex],
    old_bbox: Option<Rect>,
    matches: impl Fn(&ElementEntry) -> bool,
) -> Vec<Place> {
    let mut places = Vec::new();
    for (position, index) in pages.iter().enumerate() {
        let found: Vec<&ElementEntry> = index
            .elements
            .iter()
            .filter(|element| matches(element))
            .collect();
        if found.is_empty() {
            continue;
        }
        places.push(Place {
            page_id: index.page_id.clone(),
            bbox: union(found.iter().filter_map(|element| element.bbox)),
            old_bbox,
            element_ids: top_level(&found),
            text_range: text_range_of(&found),
        });
        if position == 0 {
            break;
        }
    }
    places
}

/// What lies in a region: kind, role, text and rounded box of every visible
/// element inside it.
fn region_signature(index: &ElementIndex, region: &Rect) -> Vec<String> {
    let mut signature: Vec<String> = query_region(index, region, false)
        .into_iter()
        .filter(|element| element.visible && element.node_type != NodeType::Group)
        .map(|element| {
            let bbox = element.bbox.unwrap_or(Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            });
            format!(
                "{:?}|{}|{}|{:.0},{:.0},{:.0},{:.0}",
                element.node_type,
                element.role,
                element.text.as_deref().unwrap_or(""),
                bbox.x,
                bbox.y,
                bbox.width,
                bbox.height
            )
        })
        .collect();
    signature.sort();
    signature
}

/// Rewrites the annotation for the place it was found.
fn finish_reanchor(
    mut result: ReanchorResult,
    place: Place,
    annotation: &Annotation,
    anchor: &OldAnchor<'_>,
    old_manifest: &DocumentManifest,
    new_manifest: &DocumentManifest,
) -> ReanchorResult {
    result.status = ResolutionStatus::Resolved;
    result.candidates.clear();
    let mut moved = annotation.clone();
    let target = &mut moved.target;
    target.document_id = new_manifest.document_id.clone();
    target.source_sha256 = Some(new_manifest.source_sha256.clone());
    target.rendition_id = Some(new_manifest.rendition_id.clone());
    target.page_id = place.page_id.clone();
    let element_ids = place.element_ids.clone();
    let mut selectors = Vec::new();
    for selector in &annotation.target.selectors {
        let replaced = match selector {
            Selector::Element(ElementSelector { id }) => {
                if element_ids.contains(id) {
                    Some(Selector::element(id.clone()))
                } else if element_ids.len() == 1 {
                    Some(Selector::element(element_ids[0].clone()))
                } else if element_ids.is_empty() {
                    None
                } else {
                    Some(Selector::MultiRegion(
                        super::selector::MultiRegionSelector {
                            selectors: element_ids
                                .iter()
                                .map(|id| Selector::element(id.clone()))
                                .collect(),
                        },
                    ))
                }
            }
            Selector::TextPosition(_) => place
                .text_range
                .map(|[start, end]| Selector::TextPosition(TextPositionSelector { start, end })),
            Selector::Rect(_)
            | Selector::Polygon(_)
            | Selector::Polyline(_)
            | Selector::Quad(_)
            | Selector::Point(_) => {
                // Geometry follows the anchor: the old region's place
                // relative to what it was anchored to is kept.
                match (place.old_bbox.or(anchor.bbox), place.bbox) {
                    (Some(from), Some(to)) => {
                        move_geometry(selector, &from, &to, old_manifest, &anchor.page_id)
                    }
                    _ => None,
                }
            }
            other => Some(other.clone()),
        };
        if let Some(selector) = replaced {
            selectors.push(selector);
        }
    }
    if selectors.is_empty()
        && let Some(bbox) = place.bbox
    {
        selectors.push(Selector::rect(bbox.x, bbox.y, bbox.width, bbox.height));
    }
    target.selectors = selectors;
    moved.reanchored = Some(ReanchorRecord {
        from_rendition_id: Some(old_manifest.rendition_id.clone()),
        from_page_id: anchor.page_id.clone(),
        method: result.method.clone(),
    });
    result.annotation = Some(moved);
    result
}

/// `selector`, in any space of the old page, moved so that it keeps its
/// place relative to the box `from` its evidence had on the old page, now
/// at `to`; written in page points of the new page.
fn move_geometry(
    selector: &Selector,
    from: &Rect,
    to: &Rect,
    old_manifest: &DocumentManifest,
    old_page: &str,
) -> Option<Selector> {
    let old_page = old_manifest.page(old_page)?;
    let frame = selector.frame()?;
    let to_old_page = space_to_page(old_page, frame.space, frame.viewport.as_ref()).ok()?;
    let scale = |a: f64, b: f64| if a.abs() > 1e-9 { b / a } else { 1.0 };
    let (sx, sy) = (scale(from.width, to.width), scale(from.height, to.height));
    let shift = |point: Point| -> Point {
        let [x, y] = apply(to_old_page, point);
        [to.x + (x - from.x) * sx, to.y + (y - from.y) * sy]
    };
    let page = Frame::page();
    Some(match selector {
        Selector::Rect(rect) => {
            let a = shift([rect.x, rect.y]);
            let b = shift([rect.x + rect.width, rect.y + rect.height]);
            let moved = Rect::from_corners(a[0], a[1], b[0], b[1]);
            Selector::Rect(RectSelector {
                frame: page,
                x: moved.x,
                y: moved.y,
                width: moved.width,
                height: moved.height,
            })
        }
        Selector::Polygon(polygon) => Selector::Polygon(PolygonSelector {
            frame: page,
            points: polygon.points.iter().map(|point| shift(*point)).collect(),
        }),
        Selector::Polyline(line) => Selector::Polyline(super::selector::PolylineSelector {
            frame: page,
            points: line.points.iter().map(|point| shift(*point)).collect(),
        }),
        Selector::Quad(quad) => Selector::Quad(super::selector::QuadSelector {
            frame: page,
            points: quad.points.map(shift),
        }),
        Selector::Point(point) => {
            let [x, y] = shift([point.x, point.y]);
            Selector::Point(super::selector::PointSelector { frame: page, x, y })
        }
        _ => return None,
    })
}
