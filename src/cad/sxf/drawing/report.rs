//! What a drawing's report says about each sheet: its identity, views,
//! layers, counts, texts and what was left undrawn.

use serde::Serialize;

use super::{CalloutText, dimensions};

#[derive(Clone, Debug, Serialize)]
pub(crate) struct SheetInfo {
    pub(crate) id: String,
    pub(crate) entity: String,
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) drawing_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sheet_number: Option<String>,
    pub(crate) paper_unit: String,
    pub(crate) paper_unit_mm: f64,
    pub(crate) width_mm: f64,
    pub(crate) height_mm: f64,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ViewReport {
    pub(crate) id: String,
    pub(crate) entity: String,
    pub(crate) name: String,
    pub(crate) mapped_item: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) subfigure_occurrence: Option<String>,
    pub(crate) model_unit: String,
    pub(crate) model_unit_mm: f64,
    /// The mapping's own scale (1 for an `AXIS2_PLACEMENT_2D` target).
    pub(crate) scale: f64,
    /// `1:100` when the paper length of one model unit makes a whole ratio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) scale_ratio: Option<String>,
    /// Paper millimetres per model millimetre, units and scale together.
    pub(crate) paper_per_model: f64,
    pub(crate) rotation_degrees: f64,
    /// Where the view's mapping origin lands, in paper millimetres.
    pub(crate) origin_mm: [f64; 2],
    pub(crate) mirrored: bool,
    pub(crate) elements: usize,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct LayerReport {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) visible: bool,
    pub(crate) elements: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Counts {
    pub(crate) lines: usize,
    pub(crate) polylines: usize,
    pub(crate) circles: usize,
    pub(crate) arcs: usize,
    pub(crate) composite_curves: usize,
    pub(crate) texts: usize,
    /// Pre-defined terminator symbols of drawn callouts (approximate).
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) terminators: usize,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

impl Counts {
    pub(super) fn total(&self) -> usize {
        self.lines + self.polylines + self.circles + self.arcs + self.composite_curves + self.texts
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct TextReport {
    pub(crate) id: String,
    pub(crate) text: String,
    pub(crate) x_mm: f64,
    pub(crate) y_mm: f64,
    pub(crate) rotation_degrees: f64,
    pub(crate) height_mm: f64,
    /// The width of the string's range on paper, when the source gives one
    /// (`TEXT_LITERAL_WITH_EXTENT`). Reported, not applied to the drawing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) width_mm: Option<f64>,
    pub(crate) alignment: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) layer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) view: Option<String>,
    /// The dimension or leader callout that owns this text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) callout: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct UnsupportedReport {
    pub(crate) entity: String,
    pub(crate) count: usize,
    pub(crate) sheet: String,
}

/// The facts of one sheet, written into `conversion.json` beside the page.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct SheetReport {
    pub(crate) kind: &'static str,
    pub(crate) schema: &'static str,
    pub(crate) verified_scope: &'static str,
    /// Something on the sheet was not drawn; see `unsupported`,
    /// `unresolved_references` and `limits_reached`.
    pub(crate) partial: bool,
    pub(crate) coordinates: &'static str,
    pub(crate) sheet: SheetInfo,
    pub(crate) views: Vec<ViewReport>,
    pub(crate) layers: Vec<LayerReport>,
    pub(crate) drawn: Counts,
    pub(crate) hidden_elements: usize,
    pub(crate) texts: Vec<TextReport>,
    pub(crate) texts_truncated: bool,
    /// Source links only; not drawn text, dimensions, or measurements.
    #[serde(skip_serializing_if = "CalloutText::is_empty")]
    pub(super) callout_text_references: CalloutText,
    /// Dimension and leader callouts: drawn (one logical owner) or why not.
    #[serde(skip_serializing_if = "dimensions::Callouts::is_empty")]
    pub(super) callouts: dimensions::Callouts,
    pub(crate) unsupported: Vec<UnsupportedReport>,
    /// First 50 distinct problems with occurrence and, when known, definition ids.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) subfigure_issues: Vec<String>,
    pub(crate) unresolved_references: Vec<String>,
    pub(crate) unresolved_count: usize,
    pub(crate) limits_reached: Vec<String>,
    /// Approximations that do not leave anything out: substitute fonts,
    /// string encodings, default styles.
    pub(crate) notes: Vec<String>,
}
