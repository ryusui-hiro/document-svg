//! Edits applied once to the spec, from which every output is drawn again.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::model::{Asset, Element, ElementKind, Placement, Relation, Style, Theme, VisualSpec};
use super::validate::{Diagnostic, Severity, diagnostic};

/// One edit. A list of them is applied in order, all or nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    /// Replace an element's text.
    SetText { id: String, text: String },
    /// Lay style fields over an element's style.
    SetStyle { id: String, style: Style },
    /// Lay theme fields over the theme: a preset, fonts, colours.
    SetTheme { theme: Theme },
    /// Add an element at the top level or to a group, with its placement.
    AddElement {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        /// Position among its siblings; the end when left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
        element: Box<Element>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placement: Option<Placement>,
    },
    /// Remove an element, its children and their placements. Connectors
    /// and relations that point at it are left for the validator to report.
    RemoveElement { id: String },
    /// Replace an element's placement.
    SetPlacement { id: String, placement: Placement },
    /// Replace an element's data, or the document's when `id` is left out.
    SetData {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        data: Value,
    },
    /// Add or replace a relation.
    SetRelation { relation: Relation },
    /// Add or replace an asset.
    SetAsset { id: String, asset: Asset },
}

/// Applies `changes` in order to a copy of `spec`. Either all of them apply
/// and the changed spec comes back, or none does and the diagnostics say
/// which change could not be applied.
pub fn apply_changes(spec: &VisualSpec, changes: &[Change]) -> Result<VisualSpec, Vec<Diagnostic>> {
    let mut changed = spec.clone();
    let mut problems = Vec::new();
    for (index, change) in changes.iter().enumerate() {
        if let Err(message) = apply(&mut changed, change) {
            problems.push(diagnostic(
                Severity::Error,
                "invalid-change",
                format!("/changes/{index}"),
                None,
                message,
                None,
            ));
        }
    }
    if problems.is_empty() {
        Ok(changed)
    } else {
        Err(problems)
    }
}

fn missing(id: &str) -> String {
    format!("no element has the id {id:?}")
}

fn apply(spec: &mut VisualSpec, change: &Change) -> Result<(), String> {
    match change {
        Change::SetText { id, text } => {
            spec.find_mut(id).ok_or_else(|| missing(id))?.text = Some(text.clone());
        }
        Change::SetStyle { id, style } => {
            spec.find_mut(id)
                .ok_or_else(|| missing(id))?
                .style
                .merge(style);
        }
        Change::SetTheme { theme } => spec.theme.merge(theme),
        Change::AddElement {
            parent,
            index,
            element,
            placement,
        } => {
            let taken = spec
                .walk()
                .iter()
                .map(|(existing, _)| existing.id.clone())
                .chain(spec.relations.iter().map(|relation| relation.id.clone()))
                .collect::<std::collections::HashSet<_>>();
            let mut added = vec![&**element];
            while let Some(next) = added.pop() {
                if taken.contains(&next.id) {
                    return Err(format!("the id {:?} is already used", next.id));
                }
                added.extend(next.children.iter());
            }
            let siblings = match parent {
                None => &mut spec.elements,
                Some(parent) => {
                    let group = spec.find_mut(parent).ok_or_else(|| missing(parent))?;
                    if group.kind != ElementKind::Group {
                        return Err(format!(
                            "{parent:?} is a {}, not a group",
                            group.kind.name()
                        ));
                    }
                    &mut group.children
                }
            };
            let at = index.unwrap_or(siblings.len()).min(siblings.len());
            siblings.insert(at, (**element).clone());
            if let Some(placement) = placement {
                spec.placement.insert(element.id.clone(), placement.clone());
            }
        }
        Change::RemoveElement { id } => {
            fn remove(elements: &mut Vec<Element>, id: &str) -> Option<Element> {
                if let Some(position) = elements.iter().position(|element| element.id == id) {
                    return Some(elements.remove(position));
                }
                elements
                    .iter_mut()
                    .find_map(|element| remove(&mut element.children, id))
            }
            let removed = remove(&mut spec.elements, id).ok_or_else(|| missing(id))?;
            let mut gone = vec![&removed];
            while let Some(next) = gone.pop() {
                spec.placement.remove(&next.id);
                gone.extend(next.children.iter());
            }
        }
        Change::SetPlacement { id, placement } => {
            if spec.find(id).is_none() {
                return Err(missing(id));
            }
            spec.placement.insert(id.clone(), placement.clone());
        }
        Change::SetData { id, data } => match id {
            None => spec.data = Some(data.clone()),
            Some(id) => spec.find_mut(id).ok_or_else(|| missing(id))?.data = Some(data.clone()),
        },
        Change::SetRelation { relation } => {
            match spec
                .relations
                .iter_mut()
                .find(|existing| existing.id == relation.id)
            {
                Some(existing) => *existing = relation.clone(),
                None => spec.relations.push(relation.clone()),
            }
        }
        Change::SetAsset { id, asset } => {
            spec.assets.insert(id.clone(), asset.clone());
        }
    }
    Ok(())
}

/// Reads a list of changes from JSON: an array, or one change.
pub fn parse_changes(text: &str) -> Result<Vec<Change>, Vec<Diagnostic>> {
    let value: Value = serde_json::from_str(text).map_err(|problem| {
        vec![diagnostic(
            Severity::Error,
            "schema",
            format!("line {} column {}", problem.line(), problem.column()),
            None,
            problem.to_string(),
            None,
        )]
    })?;
    let list = match value {
        Value::Array(items) => items,
        single => vec![single],
    };
    list.into_iter()
        .enumerate()
        .map(|(index, item)| {
            serde_json::from_value::<Change>(item).map_err(|problem| {
                vec![diagnostic(
                    Severity::Error,
                    "schema",
                    format!("/changes/{index}"),
                    None,
                    problem.to_string(),
                    Some("ops: set_text, set_style, set_theme, add_element, remove_element, set_placement, set_data, set_relation, set_asset"),
                )]
            })
        })
        .collect()
}
