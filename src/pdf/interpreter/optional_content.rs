//! Optional content: whether an optional content group or membership
//! dictionary is visible, including visibility expressions, for marked
//! content (`BDC` with `/OC`), XObjects and annotations.

use lopdf::{Dictionary, Object, ObjectId};

use crate::pdf::Interpreter;

impl Interpreter<'_, '_> {
    /// Whether an already-resolved optional content group or membership
    /// dictionary is visible under this document's default configuration.
    pub(in crate::pdf) fn is_oc_visible(
        &self,
        object_id: Option<ObjectId>,
        object: &Object,
    ) -> bool {
        let Ok(dictionary) = object.as_dict() else {
            return true;
        };
        let type_name = dictionary
            .get(b"Type")
            .and_then(Object::as_name)
            .unwrap_or_default();
        if type_name == b"OCMD" {
            // A visibility expression, when present, takes precedence over
            // /OCGs and /P (ISO 32000-1 8.11.2.2).
            if let Ok(expression) = dictionary.get(b"VE")
                && let Some(visible) = self.visibility_expression(expression, 0)
            {
                return visible;
            }
            let policy = dictionary
                .get(b"P")
                .and_then(Object::as_name)
                .unwrap_or(b"AnyOn");
            // /OCGs names either a single OCG or an array of them (PDF32000
            // 8.11.2.3), and either form can itself be an indirect
            // reference. The array's own elements (or the lone OCG) must
            // stay references here rather than being resolved to their
            // dictionaries early: each one is re-dereferenced below
            // specifically to keep its object ID, which the hidden-group
            // lookup needs and an already-resolved dictionary has lost.
            let members = match dictionary.get(b"OCGs") {
                Ok(Object::Array(items)) => items.clone(),
                Ok(reference @ Object::Reference(_)) => {
                    match self.document.dereference(reference) {
                        Ok((_, Object::Array(items))) => items.clone(),
                        Ok(_) => vec![reference.clone()],
                        Err(_) => Vec::new(),
                    }
                }
                Ok(other) => vec![other.clone()],
                Err(_) => Vec::new(),
            };
            if members.is_empty() {
                return true;
            }
            let states = members
                .iter()
                .filter_map(|member| {
                    self.document.dereference(member).ok().map(|(_, resolved)| {
                        self.is_oc_visible(member.as_reference().ok(), resolved)
                    })
                })
                .collect::<Vec<_>>();
            return match policy {
                b"AllOn" => states.iter().all(|visible| *visible),
                b"AnyOff" => states.iter().any(|visible| !*visible),
                b"AllOff" => states.iter().all(|visible| !*visible),
                _ => states.iter().any(|visible| *visible),
            };
        }
        object_id.is_none_or(|id| !self.hidden_ocgs.contains(&id))
    }

    /// Evaluate an OCMD visibility expression: `[/And e1 e2 ...]`,
    /// `[/Or e1 e2 ...]` or `[/Not e]`, where each operand is an optional
    /// content group or another expression. `None` when the expression is
    /// malformed, so the caller can fall back to /OCGs and /P.
    fn visibility_expression(&self, expression: &Object, depth: usize) -> Option<bool> {
        const MAX_EXPRESSION_DEPTH: usize = 32;
        if depth > MAX_EXPRESSION_DEPTH {
            return None;
        }
        let reference = expression.as_reference().ok();
        let (_, resolved) = self.document.dereference(expression).ok()?;
        let Object::Array(items) = resolved else {
            // A lone operand: an optional content group.
            return resolved
                .as_dict()
                .is_ok()
                .then(|| self.is_oc_visible(reference, resolved));
        };
        let (operator, operands) = items.split_first()?;
        let mut values = operands
            .iter()
            .map(|operand| self.visibility_expression(operand, depth + 1));
        match operator.as_name().ok()? {
            b"And" => values.try_fold(true, |all, value| Some(all & value?)),
            b"Or" => values.try_fold(false, |any, value| Some(any | value?)),
            b"Not" if operands.len() == 1 => values.next()?.map(|value| !value),
            _ => None,
        }
    }

    /// Whether an XObject's own `/OC` entry (as opposed to a `BDC /OC`
    /// marked-content wrapper around the `Do` that draws it) keeps it
    /// visible.
    pub(in crate::pdf) fn xobject_oc_visible(&self, dictionary: &Dictionary) -> bool {
        let Ok(reference) = dictionary.get(b"OC") else {
            return true;
        };
        match self.document.dereference(reference) {
            Ok((_, resolved)) => self.is_oc_visible(reference.as_reference().ok(), resolved),
            Err(_) => true,
        }
    }
}
