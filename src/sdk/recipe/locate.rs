//! Finding a step's target on a document by what it says (a label, a
//! column heading and row key, text, a source reference or an element id),
//! never by a position copied from another document.
//!
//! Every lookup ends resolved (exactly one element), missing, ambiguous
//! (more than one, with the candidates) or unsupported (the document has
//! nothing to look in, such as no text layer). Nothing is guessed: two
//! equally good candidates are ambiguous, whatever their order.

use serde::{Deserialize, Serialize};

use super::adapter::{PageInfo, TextItem};
use super::definition::{MatchMode, NormalizedRect, TargetBy, TargetSpec, ValueRelation};
use super::units::{bracketed_unit, fold_width, without_bracketed_unit};
use crate::sdk::geometry::Rect;

/// How a target resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetStatus {
    Resolved,
    Missing,
    Ambiguous,
    Unsupported,
}

impl TargetStatus {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            TargetStatus::Resolved => "resolved",
            TargetStatus::Missing => "missing",
            TargetStatus::Ambiguous => "ambiguous",
            TargetStatus::Unsupported => "unsupported",
        }
    }
}

/// One element a lookup could have meant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub page_id: String,
    pub element_id: String,
    pub text: String,
    /// The label or heading that led to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_element_id: Option<String>,
}

/// What a lookup found.
#[derive(Clone, Debug, PartialEq)]
pub struct Located {
    pub status: TargetStatus,
    /// The element holding the value.
    pub item: Option<TextItem>,
    /// The words to read: the element's text, or what follows the label in
    /// the label's own text.
    pub value_text: Option<String>,
    /// The label, heading or key cell that led to the element.
    pub anchor: Option<TextItem>,
    /// A unit the label or heading states in brackets.
    pub unit_hint: Option<String>,
    /// How it was found, in words.
    pub via: String,
    pub candidates: Vec<Candidate>,
    pub reason: Option<String>,
}

impl Located {
    fn failed(status: TargetStatus, reason: impl Into<String>) -> Self {
        Self {
            status,
            item: None,
            value_text: None,
            anchor: None,
            unit_hint: None,
            via: String::new(),
            candidates: Vec::new(),
            reason: Some(reason.into()),
        }
    }

    fn ambiguous(reason: impl Into<String>, candidates: Vec<Candidate>, limit: usize) -> Self {
        let mut located = Self::failed(TargetStatus::Ambiguous, reason);
        located.candidates = candidates.into_iter().take(limit).collect();
        located
    }
}

/// Everything a lookup reads.
pub struct Search<'a> {
    pub items: &'a [TextItem],
    pub pages: &'a [PageInfo],
    pub format: &'a str,
    pub source_ids_identify_elements: bool,
    pub max_candidates: usize,
}

/// Text as compared: full-width folded, spaces collapsed, a trailing colon
/// dropped, lower case unless `case_sensitive`.
#[must_use]
pub fn normalize(text: &str, case_sensitive: bool) -> String {
    let folded = fold_width(text);
    let collapsed = folded.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed
        .trim_end_matches([':', '：'])
        .trim_end()
        .to_string();
    if case_sensitive {
        trimmed
    } else {
        trimmed.to_lowercase()
    }
}

/// Whether `text` reads `wanted` in `mode`.
#[must_use]
pub fn text_matches(text: &str, wanted: &str, mode: MatchMode, case_sensitive: bool) -> bool {
    let have = normalize(text, case_sensitive);
    let want = normalize(wanted, case_sensitive);
    if want.is_empty() {
        return false;
    }
    match mode {
        MatchMode::Exact => {
            have == want || normalize(&without_bracketed_unit(text), case_sensitive) == want
        }
        MatchMode::Prefix => have.starts_with(&want),
        MatchMode::Contains => have.contains(&want),
    }
}

/// What follows `label` in `text` after a separator (`Model No.: PX-100`
/// gives `PX-100`), or `None`. With `colon_only`, only a colon separates:
/// `Discharge pressure test` is then not the label `Discharge pressure`
/// followed by a value.
#[must_use]
pub fn after_label(
    text: &str,
    label: &str,
    case_sensitive: bool,
    colon_only: bool,
) -> Option<String> {
    let text = fold_width(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let label = fold_width(label)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let label = label.trim_end_matches([':', '：']).trim_end();
    let mut rest = text.chars();
    for wanted in label.chars() {
        let have = rest.next()?;
        let same = if case_sensitive {
            have == wanted
        } else {
            have.to_lowercase().eq(wanted.to_lowercase())
        };
        if !same {
            return None;
        }
    }
    let rest: String = rest.collect();
    let separated = rest
        .chars()
        .next()
        .is_some_and(|c| c == ':' || c == '：' || (!colon_only && c.is_whitespace()));
    let colon = rest.trim_start().starts_with([':', '：']);
    if !(separated || colon_only && colon) {
        return None;
    }
    let value = rest
        .trim_start_matches(|c: char| c == ':' || c == '：' || c.is_whitespace())
        .trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn candidate(item: &TextItem, anchor: Option<&TextItem>) -> Candidate {
    Candidate {
        page_id: item.page_id.clone(),
        element_id: item.element_id.clone(),
        text: item.text.clone(),
        label_element_id: anchor
            .filter(|anchor| anchor.element_id != item.element_id)
            .map(|anchor| anchor.element_id.clone()),
    }
}

fn vertical_overlap(a: &Rect, b: &Rect) -> bool {
    let overlap = a.bottom().min(b.bottom()) - a.y.max(b.y);
    overlap > 0.5 * a.height.min(b.height)
}

fn horizontal_overlap(a: &Rect, b: &Rect) -> bool {
    a.right().min(b.right()) - a.x.max(b.x) > 0.0
}

impl<'a> Search<'a> {
    fn page(&self, page_id: &str) -> Option<&PageInfo> {
        self.pages.iter().find(|page| page.page_id == page_id)
    }

    fn on_page<'s>(&'s self, page_id: &'s str) -> impl Iterator<Item = &'a TextItem> + 's {
        let items: &'a [TextItem] = self.items;
        items.iter().filter(move |item| item.page_id == page_id)
    }

    /// The items a target may be found among: on its page, under its
    /// heading, within its region.
    fn scope(&self, spec: &TargetSpec) -> Result<Vec<&TextItem>, Box<Located>> {
        let case_sensitive = spec.case_sensitive.unwrap_or(false);
        let mut items: Vec<&TextItem> = self
            .items
            .iter()
            .filter(|item| spec.page.is_none_or(|page| item.page_number == page))
            .collect();
        if let Some(heading) = &spec.under {
            let headings: Vec<&TextItem> = items
                .iter()
                .copied()
                .filter(|item| text_matches(&item.text, heading, MatchMode::Exact, case_sensitive))
                .collect();
            let heading_item = match headings.as_slice() {
                [] => {
                    return Err(Box::new(Located::failed(
                        TargetStatus::Missing,
                        format!("no heading reads {heading:?}"),
                    )));
                }
                [one] => *one,
                many => {
                    return Err(Box::new(Located::ambiguous(
                        format!("{} headings read {heading:?}", many.len()),
                        many.iter().map(|item| candidate(item, None)).collect(),
                        self.max_candidates,
                    )));
                }
            };
            let Some(top) = heading_item.bbox else {
                return Err(Box::new(Located::failed(
                    TargetStatus::Unsupported,
                    format!("the heading {heading:?} has no position on the page"),
                )));
            };
            let size = heading_item.font_size.unwrap_or(f64::INFINITY);
            let below = |item: &TextItem| {
                item.page_id == heading_item.page_id
                    && item.element_id != heading_item.element_id
                    && item
                        .bbox
                        .is_some_and(|bbox| bbox.y >= top.y + top.height * 0.5)
            };
            // The section ends at the next text at least as large as the
            // heading.
            let end = self
                .on_page(&heading_item.page_id)
                .filter(|item| below(item) && item.font_size.is_some_and(|f| f >= size - 0.01))
                .filter_map(|item| item.bbox.map(|bbox| bbox.y))
                .fold(f64::INFINITY, f64::min);
            items.retain(|item| below(item) && item.bbox.is_some_and(|bbox| bbox.y < end));
        }
        if let Some(region) = spec.within {
            items.retain(|item| self.inside(item, &region));
        }
        Ok(items)
    }

    fn inside(&self, item: &TextItem, region: &NormalizedRect) -> bool {
        let (Some(bbox), Some(page)) = (item.bbox, self.page(&item.page_id)) else {
            return false;
        };
        if page.width <= 0.0 || page.height <= 0.0 {
            return false;
        }
        let x = (bbox.x + bbox.width / 2.0) / page.width;
        let y = (bbox.y + bbox.height / 2.0) / page.height;
        x >= region.x
            && x <= region.x + region.width
            && y >= region.y
            && y <= region.y + region.height
    }

    /// Finds the target. `row_key` is the value of a column lookup's row
    /// key, already read from its operand; `None` when it has none.
    pub fn locate(&self, spec: &TargetSpec, row_key: Option<&str>) -> Located {
        if self.items.is_empty() {
            return Located::failed(
                TargetStatus::Unsupported,
                format!(
                    "the {} document has no text layer to search; give the engine a document with text (for example after OCR outside it) or resolve this step externally",
                    self.format
                ),
            );
        }
        let scope = match self.scope(spec) {
            Ok(scope) => scope,
            Err(failed) => return *failed,
        };
        match spec.by {
            TargetBy::Label => self.by_label(spec, &scope),
            TargetBy::Column => self.by_column(spec, &scope, row_key),
            TargetBy::Text => self.by_text(spec, &scope),
            TargetBy::Source => self.by_source(spec, &scope),
            TargetBy::Element => self.by_element(spec, &scope),
        }
    }

    fn one(
        &self,
        found: Vec<(&TextItem, Option<&TextItem>, String)>,
        missing: String,
        what: &str,
        via: String,
    ) -> Located {
        match found.len() {
            0 => Located::failed(TargetStatus::Missing, missing),
            1 => {
                let (item, anchor, value) = found.into_iter().next().unwrap();
                Located {
                    status: TargetStatus::Resolved,
                    item: Some(item.clone()),
                    value_text: Some(value),
                    unit_hint: anchor
                        .and_then(|anchor| bracketed_unit(&anchor.text))
                        .map(|unit| unit.symbol.to_string()),
                    anchor: anchor.cloned(),
                    via,
                    candidates: Vec::new(),
                    reason: None,
                }
            }
            n if n > self.max_candidates => Located::ambiguous(
                format!(
                    "{n} elements match {what}, more than the {} candidates a target may have",
                    self.max_candidates
                ),
                found
                    .iter()
                    .map(|(item, anchor, _)| candidate(item, *anchor))
                    .collect(),
                self.max_candidates,
            ),
            n => Located::ambiguous(
                format!("{n} elements match {what}; which one is meant is not guessed"),
                found
                    .iter()
                    .map(|(item, anchor, _)| candidate(item, *anchor))
                    .collect(),
                self.max_candidates,
            ),
        }
    }

    fn by_label(&self, spec: &TargetSpec, scope: &[&TextItem]) -> Located {
        let label = spec.label.as_deref().unwrap_or_default();
        let mode = spec.match_mode.unwrap_or_default();
        let case_sensitive = spec.case_sensitive.unwrap_or(false);
        let relation = spec.value.unwrap_or_default();
        let mut labels = 0;
        let mut found = Vec::new();
        for item in scope {
            let inline = match relation {
                ValueRelation::Auto => after_label(&item.text, label, case_sensitive, true),
                ValueRelation::Same => after_label(&item.text, label, case_sensitive, false),
                _ => None,
            };
            let whole = text_matches(&item.text, label, mode, case_sensitive);
            if inline.is_none() && !whole {
                continue;
            }
            labels += 1;
            let value = match (relation, inline) {
                (ValueRelation::Same | ValueRelation::Auto, Some(text)) => {
                    Some(((*item), text, "the label's own text"))
                }
                (ValueRelation::Same, None) => None,
                (ValueRelation::Right, _) => self
                    .right_of(item)
                    .map(|value| (value, value.text.clone(), "right of the label")),
                (ValueRelation::Below, _) => self
                    .below(item)
                    .map(|value| (value, value.text.clone(), "below the label")),
                (ValueRelation::Auto, None) => self
                    .right_of(item)
                    .map(|value| (value, value.text.clone(), "right of the label"))
                    .or_else(|| {
                        self.below(item)
                            .map(|value| (value, value.text.clone(), "below the label"))
                    }),
            };
            if let Some((value, text, _)) = value {
                found.push((value, Some(*item), text));
            }
        }
        let via = match found.first() {
            Some((value, Some(anchor), _)) if value.element_id == anchor.element_id => {
                format!("label {label:?}, the label's own text")
            }
            Some((value, Some(anchor), _)) => {
                let side = if anchor
                    .bbox
                    .zip(value.bbox)
                    .is_some_and(|(a, v)| vertical_overlap(&a, &v))
                {
                    "right of"
                } else {
                    "below"
                };
                format!("label {label:?}, the text {side} it")
            }
            _ => String::new(),
        };
        let missing = if labels == 0 {
            format!("no text reads the label {label:?}")
        } else {
            format!("the label {label:?} is there but nothing is written beside it")
        };
        self.one(found, missing, &format!("the label {label:?}"), via)
    }

    /// The nearest text to the right of `label` on its line.
    fn right_of(&self, label: &TextItem) -> Option<&'a TextItem> {
        let anchor = label.bbox?;
        self.on_page(&label.page_id)
            .filter(|item| item.element_id != label.element_id)
            .filter_map(|item| item.bbox.map(|bbox| (item, bbox)))
            .filter(|(_, bbox)| bbox.x >= anchor.right() - 1.0 && vertical_overlap(&anchor, bbox))
            .min_by(|(_, a), (_, b)| a.x.total_cmp(&b.x))
            .map(|(item, _)| item)
    }

    /// The nearest text below `label`, overlapping it horizontally, within
    /// two and a half lines.
    fn below(&self, label: &TextItem) -> Option<&'a TextItem> {
        let anchor = label.bbox?;
        self.on_page(&label.page_id)
            .filter(|item| item.element_id != label.element_id)
            .filter_map(|item| item.bbox.map(|bbox| (item, bbox)))
            .filter(|(_, bbox)| {
                bbox.y >= anchor.bottom() - 1.0
                    && bbox.y - anchor.bottom() <= 2.5 * anchor.height
                    && horizontal_overlap(&anchor, bbox)
            })
            .min_by(|(_, a), (_, b)| a.y.total_cmp(&b.y))
            .map(|(item, _)| item)
    }

    fn by_text(&self, spec: &TargetSpec, scope: &[&TextItem]) -> Located {
        let text = spec.text.as_deref().unwrap_or_default();
        let mode = spec.match_mode.unwrap_or_default();
        let case_sensitive = spec.case_sensitive.unwrap_or(false);
        let found = scope
            .iter()
            .filter(|item| text_matches(&item.text, text, mode, case_sensitive))
            .map(|item| (*item, None, item.text.clone()))
            .collect();
        self.one(
            found,
            format!("no text reads {text:?}"),
            &format!("the text {text:?}"),
            format!("text {text:?}"),
        )
    }

    fn by_source(&self, spec: &TargetSpec, scope: &[&TextItem]) -> Located {
        let source_id = spec.source_id.as_deref().unwrap_or_default();
        if !self.source_ids_identify_elements {
            return Located::failed(
                TargetStatus::Unsupported,
                format!(
                    "{} elements carry no source id that names one object; find the target by label, column or text",
                    self.format
                ),
            );
        }
        let found = scope
            .iter()
            .filter(|item| item.source_id.as_deref() == Some(source_id))
            .map(|item| (*item, None, item.text.clone()))
            .collect();
        self.one(
            found,
            format!("no element carries the source id {source_id:?}"),
            &format!("the source id {source_id:?}"),
            format!("source id {source_id:?}"),
        )
    }

    fn by_element(&self, spec: &TargetSpec, scope: &[&TextItem]) -> Located {
        let element_id = spec.element_id.as_deref().unwrap_or_default();
        let found = scope
            .iter()
            .filter(|item| item.element_id == element_id)
            .map(|item| (*item, None, item.text.clone()))
            .collect();
        self.one(
            found,
            format!("no text element has the id {element_id:?}"),
            &format!("the element id {element_id:?}"),
            format!("element id {element_id:?}"),
        )
    }

    fn heading<'b>(
        &self,
        scope: &[&'b TextItem],
        name: &str,
        case_sensitive: bool,
    ) -> Result<&'b TextItem, Box<Located>> {
        let found: Vec<&TextItem> = scope
            .iter()
            .copied()
            .filter(|item| text_matches(&item.text, name, MatchMode::Exact, case_sensitive))
            .collect();
        match found.as_slice() {
            [] => Err(Box::new(Located::failed(
                TargetStatus::Missing,
                format!("no column is headed {name:?}"),
            ))),
            [one] => Ok(*one),
            many => Err(Box::new(Located::ambiguous(
                format!("{} columns are headed {name:?}", many.len()),
                many.iter().map(|item| candidate(item, None)).collect(),
                self.max_candidates,
            ))),
        }
    }

    /// Whether `item` is in the column under `header`: the same worksheet
    /// column when both carry cell references, else under the heading
    /// between it and the next heading of its row.
    fn in_column(&self, header: &TextItem, item: &TextItem) -> bool {
        if item.page_id != header.page_id || item.element_id == header.element_id {
            return false;
        }
        if let (Some((sheet, column, row)), Some((item_sheet, item_column, item_row))) =
            (cell(header), cell(item))
        {
            return sheet == item_sheet && column == item_column && item_row > row;
        }
        let (Some(head), Some(bbox)) = (header.bbox, item.bbox) else {
            return false;
        };
        if bbox.y < head.bottom() - 1.0 {
            return false;
        }
        let page_width = self
            .page(&header.page_id)
            .map_or(f64::INFINITY, |page| page.width);
        let right = self
            .on_page(&header.page_id)
            .filter(|other| other.element_id != header.element_id)
            .filter_map(|other| other.bbox)
            .filter(|other| other.x > head.x + 1.0 && vertical_overlap(&head, other))
            .map(|other| other.x)
            .fold(page_width, f64::min);
        let center = bbox.x + bbox.width / 2.0;
        center >= head.x - 2.0 && center < right
    }

    fn by_column(&self, spec: &TargetSpec, scope: &[&TextItem], row_key: Option<&str>) -> Located {
        let case_sensitive = spec.case_sensitive.unwrap_or(false);
        let column = spec.column.as_deref().unwrap_or_default();
        let Some(row) = &spec.row else {
            return Located::failed(TargetStatus::Missing, "the lookup names no row");
        };
        let header = match self.heading(scope, column, case_sensitive) {
            Ok(header) => header,
            Err(failed) => return *failed,
        };
        let key_header = match self.heading(scope, &row.column, case_sensitive) {
            Ok(header) => header,
            Err(failed) => return *failed,
        };
        let Some(key) = row_key else {
            return Located::failed(
                TargetStatus::Missing,
                format!("the row key for column {:?} has no value", row.column),
            );
        };
        let keys: Vec<&TextItem> = scope
            .iter()
            .copied()
            .filter(|item| self.in_column(key_header, item))
            .filter(|item| text_matches(&item.text, key, MatchMode::Exact, case_sensitive))
            .collect();
        let key_cell = match keys.as_slice() {
            [] => {
                return Located::failed(
                    TargetStatus::Missing,
                    format!("no row has {key:?} under {:?}", row.column),
                );
            }
            [one] => *one,
            many => {
                return Located::ambiguous(
                    format!(
                        "{} rows have {key:?} under {:?}; which one is meant is not guessed",
                        many.len(),
                        row.column
                    ),
                    many.iter().map(|item| candidate(item, None)).collect(),
                    self.max_candidates,
                );
            }
        };
        let value = match (cell(header), cell(key_cell)) {
            (Some((sheet, column_letters, _)), Some((_, _, key_row))) => {
                scope.iter().copied().find(|item| {
                    cell(item).is_some_and(|(item_sheet, item_column, item_row)| {
                        item_sheet == sheet && item_column == column_letters && item_row == key_row
                    })
                })
            }
            _ => {
                let key_box = key_cell.bbox;
                scope
                    .iter()
                    .copied()
                    .filter(|item| self.in_column(header, item))
                    .filter(|item| {
                        key_box
                            .zip(item.bbox)
                            .is_some_and(|(key, bbox)| vertical_overlap(&key, &bbox))
                    })
                    .min_by(|a, b| {
                        let distance = |item: &TextItem| {
                            key_box
                                .zip(item.bbox)
                                .map_or(f64::INFINITY, |(key, bbox)| (bbox.y - key.y).abs())
                        };
                        distance(a).total_cmp(&distance(b))
                    })
            }
        };
        let Some(value) = value else {
            return Located::failed(
                TargetStatus::Missing,
                format!("the {column:?} cell of the row {key:?} is empty"),
            );
        };
        Located {
            status: TargetStatus::Resolved,
            item: Some(value.clone()),
            value_text: Some(value.text.clone()),
            unit_hint: bracketed_unit(&header.text).map(|unit| unit.symbol.to_string()),
            anchor: Some(key_cell.clone()),
            via: format!(
                "column {column:?}, row {key:?} under {:?}{}",
                row.column,
                if cell(header).is_some() {
                    " (by cell reference)"
                } else {
                    ""
                }
            ),
            candidates: Vec::new(),
            reason: None,
        }
    }
}

/// A worksheet cell reference of an item: sheet, column letters, row.
fn cell(item: &TextItem) -> Option<(String, String, u32)> {
    let locator = item.locator.as_ref()?;
    if locator.kind != "xlsx-cell" {
        return None;
    }
    let sheet = locator.fields.get("sheet").cloned().unwrap_or_default();
    let reference = locator.fields.get("cell")?;
    let letters: String = reference
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect();
    let row = reference[letters.len()..].parse().ok()?;
    Some((sheet, letters, row))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_text_are_compared_without_case_width_or_colons() {
        assert!(text_matches(
            "Model No.:",
            "model no.",
            MatchMode::Exact,
            false
        ));
        assert!(text_matches(
            "Ｍｏｄｅｌ  No.",
            "Model No.",
            MatchMode::Exact,
            false
        ));
        assert!(text_matches(
            "Max pressure (MPa)",
            "Max pressure",
            MatchMode::Exact,
            false
        ));
        assert!(!text_matches(
            "Max pressure (MPa)",
            "Max",
            MatchMode::Exact,
            false
        ));
        assert!(!text_matches("Model", "model", MatchMode::Exact, true));
        assert_eq!(
            after_label("Model No.: PX-100", "Model No.", false, true).as_deref(),
            Some("PX-100")
        );
        assert_eq!(
            after_label("Model No. : PX-100", "Model No.", false, true).as_deref(),
            Some("PX-100")
        );
        assert_eq!(after_label("Model No.", "Model No.", false, false), None);
        assert_eq!(after_label("Model Number", "Model", false, true), None);
        assert_eq!(
            after_label("Model Number", "Model", false, false).as_deref(),
            Some("Number")
        );
        assert_eq!(after_label("Models", "Model", false, false), None);
    }
}
