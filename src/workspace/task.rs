//! Tasks the core can check: what "done" means, measured, not judged.

use serde::{Deserialize, Serialize};

use crate::visual_spec::{Diagnostic, VisualSpec};

use super::DEFAULT_TOLERANCE;
use super::geometry::{
    EPSILON, Exactness, Margins, Measured, Relation, box_margins, measure, pair_distance,
    pair_relation,
};

/// A task for the workspace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Task {
    /// Place every item on the sheet: inside it with at least `margin` to
    /// its edges, no two items overlapping, and at least `gap` between any
    /// two. Lengths are in the scene's units.
    PlaceOnSheet {
        /// The element that is the sheet, usually a rectangle.
        sheet: String,
        /// The elements to place, usually rectangles.
        items: Vec<String>,
        #[serde(default)]
        margin: f64,
        #[serde(default)]
        gap: f64,
        /// How close counts as touching. Default 0.001.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tolerance: Option<f64>,
    },
}

/// One item of a [`Task::PlaceOnSheet`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ItemReport {
    pub id: String,
    /// Wholly on the sheet.
    pub inside: bool,
    /// Room to each edge of the sheet; negative where the item runs over.
    pub margins: Margins,
    /// `outside`, `margin`: what is wrong with this item on its own.
    pub problems: Vec<&'static str>,
}

/// Two items that overlap or are closer than the gap.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PairReport {
    pub a: String,
    pub b: String,
    pub relation: Relation,
    /// The shared area of two boxes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlap_area: Option<f64>,
    pub distance: f64,
}

/// Whether the task is solved, and everything that stands in the way.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TaskReport {
    pub kind: &'static str,
    /// No missing ids, nothing outside or within the margin, no overlap,
    /// nothing closer than the gap.
    pub solved: bool,
    pub exactness: Exactness,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// Ids the task names that are not in the scene.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    pub items: Vec<ItemReport>,
    /// Items that run over the sheet.
    pub outside: usize,
    /// Items inside the sheet but closer than `margin` to an edge.
    pub margin_violations: usize,
    pub overlaps: Vec<PairReport>,
    /// Pairs that do not overlap but are closer than `gap`.
    pub too_close: Vec<PairReport>,
}

/// Checks `task` against `scene`.
pub fn evaluate(scene: &VisualSpec, task: &Task) -> Result<TaskReport, Vec<Diagnostic>> {
    Ok(evaluate_measured(&measure(scene)?, task))
}

pub(crate) fn evaluate_measured(measured: &Measured, task: &Task) -> TaskReport {
    match task {
        Task::PlaceOnSheet {
            sheet,
            items,
            margin,
            gap,
            tolerance,
        } => {
            let tolerance = tolerance
                .filter(|value| value.is_finite() && *value >= 0.0)
                .unwrap_or(DEFAULT_TOLERANCE)
                + EPSILON;
            let mut report = TaskReport {
                kind: "place_on_sheet",
                solved: false,
                exactness: Exactness::Exact,
                reasons: Vec::new(),
                missing: Vec::new(),
                items: Vec::new(),
                outside: 0,
                margin_violations: 0,
                overlaps: Vec::new(),
                too_close: Vec::new(),
            };
            let note = |shape: &super::geometry::Shape, report: &mut TaskReport| {
                report.exactness = report.exactness.max(shape.exactness);
                for reason in &shape.reasons {
                    if !report.reasons.contains(reason) {
                        report.reasons.push(reason.clone());
                    }
                }
            };
            let sheet_shape = measured.get(sheet).ok();
            if sheet_shape.is_none() {
                report.missing.push(sheet.clone());
            }
            let mut present = Vec::new();
            for id in items {
                match measured.get(id) {
                    Ok(shape) => present.push(shape),
                    Err(_) => report.missing.push(id.clone()),
                }
            }
            if let Some(sheet) = sheet_shape {
                note(sheet, &mut report);
                if !sheet.is_box() {
                    report.exactness = report.exactness.max(Exactness::Approximate);
                    report.reasons.push(format!(
                        "the sheet {} is not a box; margins are measured to its bounding box",
                        sheet.id
                    ));
                }
                for item in &present {
                    note(item, &mut report);
                    let margins = box_margins(sheet, item);
                    let smallest = margins.smallest();
                    let mut problems = Vec::new();
                    if smallest < -tolerance {
                        problems.push("outside");
                        report.outside += 1;
                    } else if smallest < margin - tolerance {
                        problems.push("margin");
                        report.margin_violations += 1;
                    }
                    report.items.push(ItemReport {
                        id: item.id.clone(),
                        inside: smallest >= -tolerance,
                        margins,
                        problems,
                    });
                }
            }
            for (index, a) in present.iter().enumerate() {
                for b in &present[index + 1..] {
                    let (relation, overlap_area) = pair_relation(a, b, tolerance);
                    let distance = pair_distance(a, b);
                    let pair = PairReport {
                        a: a.id.clone(),
                        b: b.id.clone(),
                        relation,
                        overlap_area: overlap_area.filter(|_| relation.overlaps()),
                        distance,
                    };
                    if relation.overlaps() {
                        report.overlaps.push(pair);
                    } else if *gap > 0.0 && distance < gap - tolerance {
                        report.too_close.push(pair);
                    }
                }
            }
            report.solved = report.missing.is_empty()
                && report.outside == 0
                && report.margin_violations == 0
                && report.overlaps.is_empty()
                && report.too_close.is_empty();
            report
        }
    }
}
