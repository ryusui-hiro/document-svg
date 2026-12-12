//! Carrying bindings to a new revision of the drawing with the SDK's
//! re-anchoring, and holding back the ones it cannot place.

use serde::{Deserialize, Serialize};

use super::evaluate::binding_annotation;
use super::model::{AnchorReview, BindingDocument};
use crate::sdk::{DocumentManifest, ElementIndex, ResolutionStatus};

/// What happened to one binding.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BindingReanchor {
    pub binding_id: String,
    pub equipment_id: String,
    pub point_id: String,
    /// `resolved`, `orphaned` or `ambiguous` (`invalid` when the binding did
    /// not resolve on its own revision either).
    pub status: ResolutionStatus,
    /// How it was found, as the SDK says: `same-rendition`, `source-id`,
    /// `element-id`, `text`, `geometry-unchanged` or `none`.
    pub method: String,
    pub from_revision: u64,
    pub to_revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// The bindings carried to a new drawing revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReanchorReport {
    pub from_sha256: String,
    pub to_sha256: String,
    pub from_binding_revision: u64,
    pub to_binding_revision: u64,
    pub resolved: usize,
    pub orphaned: usize,
    pub ambiguous: usize,
    pub invalid: usize,
    pub bindings: Vec<BindingReanchor>,
    /// The binding document for the new revision.
    pub document: BindingDocument,
}

/// Carries every binding of `document`, made on `old`, to `new`.
///
/// Each binding is re-anchored with [`crate::sdk::reanchor`] and then
/// resolved again on the new revision with its carried selectors: a
/// binding is only taken as resolved when both agree on one place. A
/// resolved binding gets the new selectors and page; one that is orphaned
/// or ambiguous keeps its old selectors, is marked unconfirmed and gets an
/// `anchor_review`, so its readings are shown as unresolved and its
/// re-observation requests are held until a person chooses the element.
/// When the drawing changed, every binding's revision goes up by one, so
/// requests made for the old mapping no longer match; the set's revision
/// goes up too.
///
/// # Errors
///
/// When `old` is not the drawing the bindings were made on (another
/// SHA-256 than `document.drawing.source_sha256`).
pub fn reanchor_bindings(
    document: &BindingDocument,
    old: (&DocumentManifest, &[ElementIndex]),
    new: (&DocumentManifest, &[ElementIndex]),
) -> crate::Result<ReanchorReport> {
    let (old_manifest, _) = old;
    let (new_manifest, new_indexes) = new;
    if old_manifest.source_sha256 != document.drawing.source_sha256 {
        return Err(crate::Error::InvalidInput(format!(
            "the bindings were made on the drawing with SHA-256 {}, not on {} ({})",
            document.drawing.source_sha256, old_manifest.source_name, old_manifest.source_sha256
        )));
    }
    let changed = old_manifest.source_sha256 != new_manifest.source_sha256
        || old_manifest.rendition_id != new_manifest.rendition_id;
    let mut next = document.clone();
    next.drawing.source_sha256 = new_manifest.source_sha256.clone();
    if next.drawing.rendition_id.is_some() {
        next.drawing.rendition_id = Some(new_manifest.rendition_id.clone());
    }
    if changed {
        next.binding_revision = document.binding_revision + 1;
    }
    let mut results = Vec::new();
    for binding in &mut next.bindings {
        let from_revision = binding.revision;
        // A binding already waiting for a person is not moved again.
        if let Some(review) = &binding.anchor_review {
            results.push(BindingReanchor {
                binding_id: binding.binding_id.clone(),
                equipment_id: binding.equipment_id.clone(),
                point_id: binding.point_id.clone(),
                status: if review.status == "ambiguous" {
                    ResolutionStatus::Ambiguous
                } else {
                    ResolutionStatus::Orphaned
                },
                method: "none".into(),
                from_revision,
                to_revision: from_revision,
                element_ids: Vec::new(),
                candidates: review.candidates.clone(),
                notes: vec!["already waiting for a person to choose the element".into()],
            });
            continue;
        }
        let mut annotation = binding_annotation(document, binding);
        // The SDK reanchors from the old manifest's own identity.
        annotation.target.source_sha256 = Some(old_manifest.source_sha256.clone());
        annotation.target.rendition_id = None;
        let moved = crate::sdk::reanchor(&annotation, old, new);
        let mut status = moved.status;
        let mut notes = moved.notes.clone();
        let mut candidates: Vec<Vec<String>> = moved
            .candidates
            .iter()
            .map(|candidate| candidate.element_ids.clone())
            .collect();
        let mut element_ids = Vec::new();
        let mut selectors = None;
        let mut page = None;
        if status == ResolutionStatus::Resolved
            && let Some(carried) = &moved.annotation
        {
            // The carried selectors must find one place on their own.
            let mut check = carried.clone();
            check.target.document_id = new_manifest.document_id.clone();
            check.target.source_sha256 = Some(new_manifest.source_sha256.clone());
            check.target.rendition_id = None;
            let again = crate::sdk::resolve(&check, new_manifest, new_indexes);
            if again.status == ResolutionStatus::Resolved {
                element_ids = again.element_ids;
                selectors = Some(carried.target.selectors.clone());
                page = Some(carried.target.page_id.clone());
            } else {
                status = if again.status == ResolutionStatus::Ambiguous {
                    ResolutionStatus::Ambiguous
                } else {
                    ResolutionStatus::Orphaned
                };
                notes.push(format!(
                    "found by {}, but its selectors are {} on the new revision",
                    moved.method,
                    format!("{:?}", again.status).to_lowercase()
                ));
                for selector in &again.selectors {
                    for candidate in &selector.candidates {
                        if !candidates.contains(&candidate.element_ids) {
                            candidates.push(candidate.element_ids.clone());
                        }
                    }
                }
            }
        }
        if changed {
            binding.revision += 1;
        }
        match status {
            ResolutionStatus::Resolved => {
                if let Some(selectors) = selectors {
                    binding.selectors = selectors;
                }
                if let Some(page) = page {
                    binding.page_id = page;
                }
            }
            _ => {
                binding.basis.confirmed = false;
                binding.anchor_review = Some(AnchorReview {
                    status: match status {
                        ResolutionStatus::Ambiguous => "ambiguous".into(),
                        _ => "orphaned".into(),
                    },
                    from_sha256: old_manifest.source_sha256.clone(),
                    candidates: candidates.clone(),
                    notes: notes.clone(),
                });
            }
        }
        results.push(BindingReanchor {
            binding_id: binding.binding_id.clone(),
            equipment_id: binding.equipment_id.clone(),
            point_id: binding.point_id.clone(),
            status,
            method: moved.method.clone(),
            from_revision,
            to_revision: binding.revision,
            element_ids,
            candidates,
            notes,
        });
    }
    let count = |wanted: ResolutionStatus| {
        results
            .iter()
            .filter(|result| result.status == wanted)
            .count()
    };
    Ok(ReanchorReport {
        from_sha256: old_manifest.source_sha256.clone(),
        to_sha256: new_manifest.source_sha256.clone(),
        from_binding_revision: document.binding_revision,
        to_binding_revision: next.binding_revision,
        resolved: count(ResolutionStatus::Resolved),
        orphaned: count(ResolutionStatus::Orphaned),
        ambiguous: count(ResolutionStatus::Ambiguous),
        invalid: count(ResolutionStatus::Invalid),
        bindings: results,
        document: next,
    })
}
