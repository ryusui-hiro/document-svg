//! The deck document: the pages of an approval deck, the data fields its
//! numbers come from, and the company look the pages share.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::templates::Field;
use crate::visual_spec::{
    Canvas, Diagnostic, ProviderRequest, Severity, SpecProvider, Theme, Units,
};

/// The deck format version this crate reads.
pub const DECK_VERSION: &str = "1.0";

/// The canvas a deck uses when it names none: 16:9 at 960 × 540 px.
pub const DEFAULT_CANVAS: [f64; 2] = [960.0, 540.0];
/// The room, in the deck's units, between the canvas edge and anything
/// that carries text or a picture, unless the deck sets `margin`.
pub const DEFAULT_MARGIN: f64 = 32.0;
/// Edges this close but not equal, in the deck's units, are reported as
/// misaligned, unless the deck sets `align_tolerance`.
pub const DEFAULT_ALIGN_TOLERANCE: f64 = 4.0;

/// Fields every page has, filled by docsvg, not by the data.
pub const BUILT_IN_FIELDS: [&str; 5] = ["deck_id", "deck_title", "page_title", "page", "pages"];

/// An approval deck (稟議): its pages in order, the fields its numbers,
/// dates and amounts come from, and the look the pages share.
///
/// A model writes one visual spec per page. Every number, date and amount
/// in it is a `{{field}}` binding filled from the data; text that holds a
/// number of its own is sent back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deck {
    /// The JSON Schema the document follows; ignored when read.
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Deck format version, `"1.0"`.
    pub deck_version: String,
    /// The deck's name: letters, digits, `_` and `-`.
    pub id: String,
    /// The deck's title, written by a person; pages show it as
    /// `{{deck_title}}`.
    pub title: String,
    /// BCP 47 locale numbers, amounts and dates are written for, such as
    /// `ja-JP` or `en-US`. Default `en`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Every page's canvas. Default 960 × 540 px.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas: Option<Canvas>,
    /// The unit of the canvas, the margin and the tolerance. Default `px`.
    #[serde(default)]
    pub units: Units,
    /// The company look every page starts from: colours by name, the font,
    /// sizes. Values only, so they can be taken from the company's slides
    /// without sending the slides anywhere.
    #[serde(default)]
    pub theme: Theme,
    /// Room between the canvas edge and anything that carries text or a
    /// picture. Default 32.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin: Option<f64>,
    /// Edges this close but not equal are misaligned. Default 4; 0 turns
    /// the alignment check off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align_tolerance: Option<f64>,
    /// Text a page may write as it is although it holds digits, such as a
    /// product name (`ISO 9001`, `Windows 11`). Matched exactly.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_literals: Vec<String>,
    /// The data's fields and how each is written: `text`, `number`,
    /// `money`, `date` or `boolean`, as in a production template.
    pub fields: BTreeMap<String, Field>,
    /// The pages, in order.
    pub pages: Vec<DeckPage>,
}

/// One page of the deck.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeckPage {
    /// Unique in the deck; part of the page's file names.
    pub id: String,
    pub kind: PageKind,
    /// The page's heading, written by a person; the page shows it as
    /// `{{page_title}}`.
    pub title: String,
    /// The points the page makes, for the model. Not drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Example pages for the model, relative to the deck file: visual
    /// specs (`.json`) or company slides converted to SVG (`.svg`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<String>,
}

/// The part of an approval a page plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageKind {
    /// Why the request is made and what it asks for.
    Purpose,
    /// How things are now, with the figures that show the problem.
    CurrentState,
    /// The options considered and the one proposed.
    Proposal,
    /// What each option costs, as a comparison table.
    Cost,
    /// What changes if the proposal is approved.
    Effect,
    /// What could go wrong and how it is handled.
    Risk,
    /// What the approvers are asked to decide.
    Approval,
}

impl PageKind {
    pub const ALL: [PageKind; 7] = [
        Self::Purpose,
        Self::CurrentState,
        Self::Proposal,
        Self::Cost,
        Self::Effect,
        Self::Risk,
        Self::Approval,
    ];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Purpose => "purpose",
            Self::CurrentState => "current_state",
            Self::Proposal => "proposal",
            Self::Cost => "cost",
            Self::Effect => "effect",
            Self::Risk => "risk",
            Self::Approval => "approval",
        }
    }
}

impl Deck {
    /// Reads a deck from JSON text; structural problems come back as one
    /// `schema` finding with the line and column.
    pub fn from_json(text: &str) -> Result<Self, Vec<Diagnostic>> {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|problem| {
            vec![Diagnostic {
                severity: Severity::Error,
                code: "schema",
                path: format!("line {} column {}", problem.line(), problem.column()),
                element: None,
                message: problem.to_string(),
                hint: Some("the deck must follow schemas/deck-1.0.schema.json".into()),
            }]
        })
    }

    /// The deck as pretty-printed JSON.
    pub fn to_json(&self) -> crate::Result<String> {
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    /// The canvas every page is drawn on.
    #[must_use]
    pub fn canvas(&self) -> Canvas {
        self.canvas.clone().unwrap_or(Canvas {
            width: DEFAULT_CANVAS[0],
            height: DEFAULT_CANVAS[1],
            background: None,
        })
    }

    #[must_use]
    pub fn margin(&self) -> f64 {
        self.margin.unwrap_or(DEFAULT_MARGIN)
    }

    #[must_use]
    pub fn align_tolerance(&self) -> f64 {
        self.align_tolerance.unwrap_or(DEFAULT_ALIGN_TOLERANCE)
    }

    #[must_use]
    pub fn locale(&self) -> &str {
        self.locale.as_deref().unwrap_or("en")
    }
}

/// Model answers written down ahead of time, by page id, one per attempt:
/// `{"provider": "...", "pages": {"cost": [{...spec...}, {...spec...}]}}`.
/// An answer is a visual spec as a JSON object, or the model's text as a
/// string. Tests and CI use it as the fake model, and an app can record
/// what its model said and replay it to get the same files again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedAnswers {
    #[serde(default = "RecordedAnswers::default_name")]
    pub provider: String,
    pub pages: BTreeMap<String, Vec<Value>>,
    /// Every request received, in order; not read from JSON.
    #[serde(skip)]
    pub requests: Vec<ProviderRequest>,
}

impl RecordedAnswers {
    fn default_name() -> String {
        "recorded".into()
    }

    /// Reads recorded answers from JSON text.
    pub fn from_json(text: &str) -> crate::Result<Self> {
        Ok(serde_json::from_str(text.trim_start_matches('\u{feff}'))?)
    }
}

impl SpecProvider for RecordedAnswers {
    fn propose(&mut self, request: &ProviderRequest) -> Result<String, String> {
        self.requests.push(request.clone());
        let page = request
            .context
            .as_ref()
            .and_then(|context| context["page"]["id"].as_str())
            .ok_or("the request names no page")?;
        let answers = self
            .pages
            .get(page)
            .ok_or_else(|| format!("no recorded answer for page {page:?}"))?;
        let index = usize::try_from(request.attempt.saturating_sub(1)).unwrap_or(usize::MAX);
        match answers.get(index) {
            Some(Value::String(text)) => Ok(text.clone()),
            Some(value) => serde_json::to_string_pretty(value).map_err(|e| e.to_string()),
            None => Err(format!(
                "page {page:?} has {} recorded answer(s), and attempt {} was asked for",
                answers.len(),
                request.attempt
            )),
        }
    }
}
