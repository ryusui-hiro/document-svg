//! References from dimension and leader callouts. No values, inferred
//! measurements or free-floating labels enter the drawing from this pass.

use super::{HashMap, Instance, Param, Serialize, Walk};

/// Per file, not per occurrence, including repeated/nested placements.
const MAX_MEMBERS: usize = 50_000;
const MAX_LINKS: usize = 1_000;

#[derive(Clone, Debug, Serialize)]
struct Owner {
    id: String,
    entity: &'static str,
}

#[derive(Clone, Debug, Serialize)]
struct Reference {
    /// Outer to inner mapped items/subfigure occurrences. Empty on paper.
    placement: Vec<String>,
    occurrence: String,
    /// Join to inspect-p21 --text --json by literal id, not string value.
    literal: String,
    callouts: Vec<Owner>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct CalloutText {
    references: Vec<Reference>,
    truncated: bool,
}

impl CalloutText {
    pub(super) fn is_empty(&self) -> bool {
        self.references.is_empty() && !self.truncated
    }
}

/// Complex instances store the inherited part in a separate STYLED_ITEM.
pub(super) fn text_item(instance: &Instance) -> Option<u64> {
    if !instance.has("ANNOTATION_TEXT_OCCURRENCE") {
        return None;
    }
    if instance.complex {
        instance.record("STYLED_ITEM")?.params.get(1)?.reference()
    } else {
        instance.simple()?.params.get(2)?.reference()
    }
}

impl Walk<'_> {
    pub(super) fn callout_links(
        &mut self,
        id: u64,
        instance: &Instance,
        inherited: Option<usize>,
        placed: &mut HashMap<u64, usize>,
    ) {
        let Some(record) = instance.record("DRAUGHTING_CALLOUT") else {
            return;
        };
        let Some(contents) = record
            .params
            .get(usize::from(!instance.complex))
            .and_then(Param::list)
        else {
            return;
        };
        let layer = self.layer_for(&[id], inherited);
        if self.hidden_by(&[id], layer) || self.callout_text.truncated {
            return;
        }
        // Prefer the specific subtype over the inherited DRAUGHTING_CALLOUT.
        let entity = super::CALLOUTS
            .iter()
            .rev()
            .copied()
            .find(|name| instance.has(name))
            .unwrap_or("DRAUGHTING_CALLOUT");
        for member in contents {
            if self.budget.callout_members >= MAX_MEMBERS {
                self.callout_text.truncated = true;
                return;
            }
            self.budget.callout_members += 1;
            let Some(occurrence) = member.reference() else {
                continue;
            };
            let Some(literal) = self.r.ex.instances.get(&occurrence).and_then(text_item) else {
                continue;
            };
            let Some(source) = self.r.ex.instances.get(&literal) else {
                continue;
            };
            if !(source.has("TEXT_LITERAL") || source.has("TEXT_LITERAL_WITH_EXTENT")) {
                continue;
            }
            let ids = [occurrence, literal];
            if self.hidden_by(&ids, self.layer_for(&ids, layer)) {
                continue;
            }
            if self.budget.callout_links >= MAX_LINKS {
                self.callout_text.truncated = true;
                return;
            }
            self.budget.callout_links += 1;
            let rows = &mut self.callout_text.references;
            let index = *placed.entry(occurrence).or_insert_with(|| {
                // Stack starts with the sheet and ends with this callout
                // (or its styled wrapper), neither belongs in the placement.
                let placement = self.stack[1..self.stack.len() - 1]
                    .iter()
                    .map(|n| format!("#{n}"))
                    .collect();
                rows.push(Reference {
                    placement,
                    occurrence: format!("#{occurrence}"),
                    literal: format!("#{literal}"),
                    callouts: Vec::new(),
                });
                rows.len() - 1
            });
            rows[index].callouts.push(Owner {
                id: format!("#{id}"),
                entity,
            });
        }
    }
}
