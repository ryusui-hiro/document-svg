//! A fixture-based benchmark of anchoring: no network, no model.
//!
//! [`run`] reads `cases.json` in a fixture folder (the repository's is
//! `tests/fixtures/sdk`, written by `scripts/generate-sdk-fixtures.py`),
//! indexes its documents and measures:
//!
//! - **explicit-id accuracy**: every element with an id of its own, and every
//!   source id that names a part (not a whole page), resolves to exactly
//!   that element and its box;
//! - **coordinate round-trip error**: every element box corner taken from
//!   page points to each other coordinate space and back, and boxes given
//!   in each source's own space (PDF user space under rotation and CropBox,
//!   SVG user units under a moved viewBox, DXF drawing units) mapped onto
//!   the page, against where the converter drew them;
//! - **resolution outcomes** against the expected status of each fixture
//!   annotation;
//! - **re-anchoring**: the resolved, orphaned and ambiguous rates when
//!   annotations are carried to a new revision, and whether each matched
//!   its expectation;
//! - **unintended-change rate** of limited patches, using
//!   [`crate::check::compare_edits`]: changes outside the ids a patch was
//!   allowed to touch.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::annotation::AnnotationSet;
use super::geometry::{CoordinateSpace, Rect, Viewport, apply, page_to_space, space_to_page};
use super::manifest::{DocumentManifest, ElementIndex, IndexOptions, index_path};
use super::resolve::{ResolutionStatus, reanchor_all, resolve_all};
use super::selector::{ElementSelector, Selector, SourceSelector};
use crate::{ConvertOptions, Error, Result};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cases {
    tolerance_pt: f64,
    documents: Vec<DocumentCase>,
    #[serde(default)]
    ground_truth: Vec<GroundTruth>,
    #[serde(default)]
    resolve: Vec<ResolveCase>,
    #[serde(default)]
    elements_in_region: Vec<RegionCase>,
    #[serde(default)]
    reanchor: Vec<ReanchorCase>,
    #[serde(default)]
    patches: Vec<PatchCase>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DocumentCase {
    name: String,
    file: String,
    document_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroundTruth {
    document: String,
    element_id: String,
    source_box: [f64; 4],
    #[serde(default)]
    what: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResolveCase {
    sidecar: String,
    document: String,
    expected: std::collections::BTreeMap<String, ResolutionStatus>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegionCase {
    sidecar: String,
    document: String,
    annotation_id: String,
    element_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReanchorCase {
    sidecar: String,
    from: String,
    to: String,
    expected: std::collections::BTreeMap<String, ResolutionStatus>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PatchCase {
    name: String,
    before: String,
    after: String,
    allowed: Vec<String>,
    expected_unintended: Vec<String>,
}

/// Explicit-id resolution.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplicitIdMeasure {
    pub element_ids: usize,
    pub source_ids: usize,
    pub correct: usize,
    pub accuracy: f64,
}

/// One ground-truth box.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroundTruthMeasure {
    pub document: String,
    pub element_id: String,
    pub what: String,
    /// Largest distance between the mapped box's edges and the drawn box's.
    pub error_pt: f64,
}

/// Coordinate round trips.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundTripMeasure {
    /// Corners taken to another space and back.
    pub points: usize,
    pub max_error_pt: f64,
    pub mean_error_pt: f64,
    /// Spaces measured, with their largest error.
    pub by_space: Vec<(String, f64)>,
    pub ground_truth: Vec<GroundTruthMeasure>,
    pub ground_truth_max_error_pt: f64,
}

/// One expected outcome.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutcomeCase {
    pub case: String,
    pub annotation_id: String,
    pub expected: ResolutionStatus,
    pub actual: ResolutionStatus,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub method: String,
}

/// Resolution against expectations.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolutionMeasure {
    pub total: usize,
    pub as_expected: usize,
    pub cases: Vec<OutcomeCase>,
}

/// Re-anchoring to a new revision.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReanchorMeasure {
    pub total: usize,
    pub resolved: usize,
    pub orphaned: usize,
    pub ambiguous: usize,
    pub resolved_rate: f64,
    pub orphaned_rate: f64,
    pub ambiguous_rate: f64,
    pub as_expected: usize,
    pub cases: Vec<OutcomeCase>,
}

/// One limited patch.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchMeasure {
    pub name: String,
    pub allowed: Vec<String>,
    /// Ids compared (with an id in either file).
    pub compared: usize,
    pub intended_changes: Vec<String>,
    pub unintended_changes: Vec<String>,
    pub unintended_rate: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparison_issue: Option<String>,
}

/// Everything [`run`] measured, and what failed its expectations.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchReport {
    pub schema_version: String,
    pub converter_version: String,
    pub tolerance_pt: f64,
    pub documents: usize,
    pub elements: usize,
    pub explicit_id: ExplicitIdMeasure,
    pub round_trip: RoundTripMeasure,
    pub resolution: ResolutionMeasure,
    pub reanchor: ReanchorMeasure,
    pub patches: Vec<PatchMeasure>,
    /// Patches together: unintended changes over ids compared.
    pub unintended_change_rate: f64,
    pub failures: Vec<String>,
}

impl BenchReport {
    /// True when every measure met its expectation.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }

    /// The report as a Markdown table.
    #[must_use]
    pub fn to_markdown(&self) -> String {
        let mut text = format!(
            "# Anchoring benchmark (docsvg {})\n\n{} documents, {} elements, tolerance {} pt.\n\n| Measure | Value |\n| --- | --- |\n",
            self.converter_version, self.documents, self.elements, self.tolerance_pt
        );
        let rows = [
            (
                "Explicit-id resolution accuracy".to_string(),
                format!(
                    "{:.1}% of {} element and {} source ids",
                    self.explicit_id.accuracy * 100.0,
                    self.explicit_id.element_ids,
                    self.explicit_id.source_ids
                ),
            ),
            (
                "Coordinate round trip, max error".into(),
                format!(
                    "{:.6} pt over {} points",
                    self.round_trip.max_error_pt, self.round_trip.points
                ),
            ),
            (
                "Source-space ground truth, max error".into(),
                format!(
                    "{:.3} pt over {} boxes",
                    self.round_trip.ground_truth_max_error_pt,
                    self.round_trip.ground_truth.len()
                ),
            ),
            (
                "Resolution as expected".into(),
                format!(
                    "{} of {}",
                    self.resolution.as_expected, self.resolution.total
                ),
            ),
            (
                "Re-anchor resolved / orphaned / ambiguous".into(),
                format!(
                    "{:.0}% / {:.0}% / {:.0}% of {} ({} as expected)",
                    self.reanchor.resolved_rate * 100.0,
                    self.reanchor.orphaned_rate * 100.0,
                    self.reanchor.ambiguous_rate * 100.0,
                    self.reanchor.total,
                    self.reanchor.as_expected
                ),
            ),
            (
                "Unintended-change rate of limited patches".into(),
                format!("{:.1}%", self.unintended_change_rate * 100.0),
            ),
        ];
        for (name, value) in rows {
            text.push_str(&format!("| {name} | {value} |\n"));
        }
        for patch in &self.patches {
            text.push_str(&format!(
                "\nPatch `{}`: allowed {}, changed {}, unintended {}.",
                patch.name,
                patch.allowed.join(", "),
                patch.intended_changes.join(", "),
                if patch.unintended_changes.is_empty() {
                    "none".to_string()
                } else {
                    patch.unintended_changes.join(", ")
                }
            ));
        }
        text.push('\n');
        if self.failures.is_empty() {
            text.push_str("\nAll expectations met.\n");
        } else {
            text.push_str("\nFailures:\n");
            for failure in &self.failures {
                text.push_str(&format!("- {failure}\n"));
            }
        }
        text
    }
}

struct Indexed {
    name: String,
    manifest: DocumentManifest,
    indexes: Vec<ElementIndex>,
}

/// Runs the benchmark on the fixture folder `fixtures`.
///
/// # Errors
///
/// When `cases.json` or a file it names cannot be read or converted. Unmet
/// expectations are not errors: they are listed in
/// [`BenchReport::failures`].
pub fn run(fixtures: &Path) -> Result<BenchReport> {
    let cases: Cases = serde_json::from_slice(&std::fs::read(fixtures.join("cases.json"))?)
        .map_err(|error| Error::InvalidInput(format!("cases.json: {error}")))?;
    let mut report = BenchReport {
        schema_version: super::SCHEMA_VERSION.into(),
        converter_version: env!("CARGO_PKG_VERSION").into(),
        tolerance_pt: cases.tolerance_pt,
        ..BenchReport::default()
    };
    let mut documents = Vec::new();
    for document in &cases.documents {
        let indexed = index_path(
            &fixtures.join(&document.file),
            &ConvertOptions::default(),
            IndexOptions {
                document_id: Some(document.document_id.clone()),
                ..IndexOptions::default()
            },
        )?;
        report.elements += indexed
            .pages
            .iter()
            .map(|page| page.elements.elements.len())
            .sum::<usize>();
        documents.push(Indexed {
            name: document.name.clone(),
            indexes: indexed.indexes(),
            manifest: indexed.manifest,
        });
    }
    report.documents = documents.len();
    let find = |name: &str| -> Result<&Indexed> {
        documents
            .iter()
            .find(|document| document.name == name)
            .ok_or_else(|| Error::InvalidInput(format!("cases.json names no document {name}")))
    };

    explicit_ids(&documents, &mut report);
    round_trips(&documents, &cases, &mut report, &find)?;

    for case in &cases.resolve {
        let document = find(&case.document)?;
        let set = read_set(&fixtures.join(&case.sidecar))?;
        let resolutions = resolve_all(&set, &document.manifest, &document.indexes);
        for (id, expected) in &case.expected {
            let actual = resolutions
                .iter()
                .find(|resolution| resolution.annotation_id == *id)
                .map_or(ResolutionStatus::Invalid, |resolution| resolution.status);
            report.resolution.total += 1;
            if actual == *expected {
                report.resolution.as_expected += 1;
            } else {
                report.failures.push(format!(
                    "{}: {id} resolved {actual:?}, expected {expected:?}",
                    case.sidecar
                ));
            }
            report.resolution.cases.push(OutcomeCase {
                case: case.sidecar.clone(),
                annotation_id: id.clone(),
                expected: *expected,
                actual,
                method: String::new(),
            });
        }
    }
    for case in &cases.elements_in_region {
        let document = find(&case.document)?;
        let set = read_set(&fixtures.join(&case.sidecar))?;
        let resolutions = resolve_all(&set, &document.manifest, &document.indexes);
        let found = resolutions
            .iter()
            .find(|resolution| resolution.annotation_id == case.annotation_id)
            .map(|resolution| resolution.element_ids.clone())
            .unwrap_or_default();
        if found != case.element_ids {
            report.failures.push(format!(
                "{}: {} found {:?}, expected {:?}",
                case.sidecar, case.annotation_id, found, case.element_ids
            ));
        }
    }
    for case in &cases.reanchor {
        let from = find(&case.from)?;
        let to = find(&case.to)?;
        let set = read_set(&fixtures.join(&case.sidecar))?;
        let results = reanchor_all(
            &set,
            (&from.manifest, &from.indexes),
            (&to.manifest, &to.indexes),
        );
        for result in &results {
            report.reanchor.total += 1;
            match result.status {
                ResolutionStatus::Resolved => report.reanchor.resolved += 1,
                ResolutionStatus::Ambiguous => report.reanchor.ambiguous += 1,
                _ => report.reanchor.orphaned += 1,
            }
            // A resolved annotation must resolve on the new revision too.
            if let Some(moved) = &result.annotation {
                let check = super::resolve::resolve(moved, &to.manifest, &to.indexes);
                if check.status != ResolutionStatus::Resolved {
                    report.failures.push(format!(
                        "{}: {} was re-anchored but resolves {:?} on {}",
                        case.sidecar, result.annotation_id, check.status, case.to
                    ));
                }
            }
            if let Some(expected) = case.expected.get(&result.annotation_id) {
                if result.status == *expected {
                    report.reanchor.as_expected += 1;
                } else {
                    report.failures.push(format!(
                        "{} to {}: {} re-anchored {:?}, expected {expected:?}",
                        case.from, case.to, result.annotation_id, result.status
                    ));
                }
                report.reanchor.cases.push(OutcomeCase {
                    case: format!("{} -> {}", case.from, case.to),
                    annotation_id: result.annotation_id.clone(),
                    expected: *expected,
                    actual: result.status,
                    method: result.method.clone(),
                });
            }
        }
    }
    if report.reanchor.total > 0 {
        let total = report.reanchor.total as f64;
        report.reanchor.resolved_rate = report.reanchor.resolved as f64 / total;
        report.reanchor.orphaned_rate = report.reanchor.orphaned as f64 / total;
        report.reanchor.ambiguous_rate = report.reanchor.ambiguous as f64 / total;
    }

    let (mut compared, mut unintended) = (0, 0);
    for case in &cases.patches {
        let before = std::fs::read_to_string(fixtures.join(&case.before))?;
        let after = std::fs::read_to_string(fixtures.join(&case.after))?;
        let measure = measure_patch(&case.name, &before, &after, &case.allowed);
        compared += measure.compared;
        unintended += measure.unintended_changes.len();
        if measure.unintended_changes != case.expected_unintended {
            report.failures.push(format!(
                "patch {}: unintended changes {:?}, expected {:?}",
                case.name, measure.unintended_changes, case.expected_unintended
            ));
        }
        report.patches.push(measure);
    }
    if compared > 0 {
        report.unintended_change_rate = unintended as f64 / compared as f64;
    }
    Ok(report)
}

/// How much of `after` changed outside the ids in `allowed`.
#[must_use]
pub fn measure_patch(name: &str, before: &str, after: &str, allowed: &[String]) -> PatchMeasure {
    let edits = crate::check::compare_edits(before, after);
    let mut touched: Vec<String> = edits
        .added
        .iter()
        .chain(&edits.removed)
        .cloned()
        .chain(edits.changed.iter().map(|(id, _)| id.clone()))
        .collect();
    touched.sort();
    touched.dedup();
    let (intended, unintended): (Vec<String>, Vec<String>) =
        touched.into_iter().partition(|id| allowed.contains(id));
    let compared = edits.unchanged + edits.changed.len() + edits.added.len() + edits.removed.len();
    PatchMeasure {
        name: name.into(),
        allowed: allowed.to_vec(),
        compared,
        unintended_rate: if compared == 0 {
            0.0
        } else {
            unintended.len() as f64 / compared as f64
        },
        intended_changes: intended,
        unintended_changes: unintended,
        comparison_issue: edits.comparison_issue,
    }
}

fn read_set(path: &Path) -> Result<AnnotationSet> {
    serde_json::from_slice(&std::fs::read(path)?)
        .map_err(|error| Error::InvalidInput(format!("{}: {error}", path.display())))
}

fn explicit_ids(documents: &[Indexed], report: &mut BenchReport) {
    let mut correct = 0;
    for document in documents {
        for (page, index) in document.manifest.pages.iter().zip(&document.indexes) {
            for element in &index.elements {
                if element.element_id.starts_with('@') {
                    continue;
                }
                report.explicit_id.element_ids += 1;
                let selector = Selector::Element(ElementSelector {
                    id: element.element_id.clone(),
                });
                let resolved = super::resolve::resolve_selector(&selector, page, index);
                if resolved.status == ResolutionStatus::Resolved
                    && resolved.element_ids == [element.element_id.clone()]
                    && resolved.bbox == element.bbox
                {
                    correct += 1;
                } else {
                    report.failures.push(format!(
                        "{}: element {} resolved {:?} to {:?}",
                        document.name, element.element_id, resolved.status, resolved.element_ids
                    ));
                }
            }
            let mut source_ids: Vec<&str> = index
                .elements
                .iter()
                .filter_map(|element| element.source_id.as_deref())
                .collect();
            source_ids.sort_unstable();
            source_ids.dedup();
            for source_id in source_ids {
                let carrying: Vec<&str> = index
                    .elements
                    .iter()
                    .filter(|element| element.source_id.as_deref() == Some(source_id))
                    .map(|element| element.element_id.as_str())
                    .collect();
                report.explicit_id.source_ids += 1;
                let selector = Selector::Source(SourceSelector {
                    source_id: source_id.into(),
                });
                let resolved = super::resolve::resolve_selector(&selector, page, index);
                let covered = carrying.iter().all(|id| {
                    resolved.element_ids.iter().any(|found| {
                        found == id
                            || index
                                .subtree(found)
                                .iter()
                                .any(|element| element.element_id == *id)
                    })
                });
                if resolved.status == ResolutionStatus::Resolved && covered {
                    correct += 1;
                } else {
                    report.failures.push(format!(
                        "{}: source id {source_id} resolved {:?} to {:?}",
                        document.name, resolved.status, resolved.element_ids
                    ));
                }
            }
        }
    }
    let total = report.explicit_id.element_ids + report.explicit_id.source_ids;
    report.explicit_id.correct = correct;
    report.explicit_id.accuracy = if total == 0 {
        1.0
    } else {
        correct as f64 / total as f64
    };
}

fn round_trips<'a>(
    documents: &'a [Indexed],
    cases: &Cases,
    report: &mut BenchReport,
    find: &dyn Fn(&str) -> Result<&'a Indexed>,
) -> Result<()> {
    let mut sum = 0.0;
    let mut by_space: Vec<(String, f64)> = Vec::new();
    for document in documents {
        for (page, index) in document.manifest.pages.iter().zip(&document.indexes) {
            let viewports = [
                None,
                Some(Viewport {
                    width: page.width * 1.5,
                    height: page.height * 1.5,
                    device_pixel_ratio: 2.0,
                }),
            ];
            for space in CoordinateSpace::ALL {
                for viewport in &viewports {
                    if (space == CoordinateSpace::Pixel) != viewport.is_some() {
                        continue;
                    }
                    let (Ok(to_space), Ok(back)) = (
                        page_to_space(page, space, viewport.as_ref()),
                        space_to_page(page, space, viewport.as_ref()),
                    ) else {
                        continue;
                    };
                    let mut worst: f64 = 0.0;
                    for element in &index.elements {
                        let Some(bbox) = element.bbox else { continue };
                        for corner in bbox.corners() {
                            let there = apply(to_space, corner);
                            let again = apply(back, there);
                            let error = super::geometry::distance(corner, again);
                            worst = worst.max(error);
                            sum += error;
                            report.round_trip.points += 1;
                        }
                    }
                    match by_space.iter_mut().find(|(name, _)| name == space.name()) {
                        Some((_, max)) => *max = max.max(worst),
                        None => by_space.push((space.name().into(), worst)),
                    }
                    report.round_trip.max_error_pt = report.round_trip.max_error_pt.max(worst);
                }
            }
        }
    }
    if report.round_trip.points > 0 {
        report.round_trip.mean_error_pt = sum / report.round_trip.points as f64;
    }
    report.round_trip.by_space = by_space;
    if report.round_trip.max_error_pt > cases.tolerance_pt {
        report.failures.push(format!(
            "a coordinate round trip is off by {:.4} pt",
            report.round_trip.max_error_pt
        ));
    }
    for truth in &cases.ground_truth {
        let document = find(&truth.document)?;
        let (Some(page), Some(index)) = (document.manifest.pages.first(), document.indexes.first())
        else {
            continue;
        };
        let element = index
            .element(&truth.element_id)
            .and_then(|element| element.bbox);
        let mapped = space_to_page(page, CoordinateSpace::Source, None)
            .ok()
            .and_then(|matrix| {
                let [x0, y0, x1, y1] = truth.source_box;
                let corners: Vec<[f64; 2]> = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
                    .iter()
                    .map(|corner| apply(matrix, *corner))
                    .collect();
                Rect::around(&corners)
            });
        let error = match (mapped, element) {
            (Some(mapped), Some(drawn)) => mapped.max_edge_distance(&drawn),
            _ => f64::INFINITY,
        };
        if error > cases.tolerance_pt {
            report.failures.push(format!(
                "{}: {} ({}) is {error:.3} pt from its source box",
                truth.document, truth.element_id, truth.what
            ));
        }
        report.round_trip.ground_truth_max_error_pt =
            report.round_trip.ground_truth_max_error_pt.max(error);
        report.round_trip.ground_truth.push(GroundTruthMeasure {
            document: truth.document.clone(),
            element_id: truth.element_id.clone(),
            what: truth.what.clone(),
            error_pt: error,
        });
    }
    Ok(())
}
