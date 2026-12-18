//! Named resources: looking a name up in the resource dictionaries of the
//! current content stream, innermost first, with the object id it came
//! from when it was an indirect reference.

use lopdf::{Object, ObjectId};

use crate::pdf::Interpreter;
use crate::pdf::document::page_resource_dicts;

impl Interpreter<'_, '_> {
    pub(in crate::pdf) fn lookup_named_resource(
        &self,
        category: &[u8],
        name: &[u8],
    ) -> Option<Object> {
        self.lookup_named_resource_with_id(category, name)
            .map(|(_, object)| object)
    }

    pub(in crate::pdf) fn lookup_named_resource_with_id(
        &self,
        category: &[u8],
        name: &[u8],
    ) -> Option<(Option<ObjectId>, Object)> {
        self.named_resource_ref(category, name)
            .map(|(id, object)| (id, object.clone()))
    }

    // Inspect marked-content properties without cloning a potentially large
    // resource for each occurrence on the page.
    pub(in crate::pdf) fn named_resource_ref(
        &self,
        category: &[u8],
        name: &[u8],
    ) -> Option<(Option<ObjectId>, &Object)> {
        for resources in self
            .resources
            .iter()
            .rev()
            .chain(page_resource_dicts(self.document, self.page_id))
        {
            let Ok(values) = resources
                .get_deref(category, self.document)
                .and_then(Object::as_dict)
            else {
                continue;
            };
            if let Ok(object) = values.get(name)
                && let Ok((_, resolved)) = self.document.dereference(object)
            {
                return Some((object.as_reference().ok(), resolved));
            }
        }
        None
    }
}
