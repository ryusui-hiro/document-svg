//! The XObject operator `Do` for form XObjects: looking the XObject up,
//! checking its optional content, and drawing a form's content stream
//! inside its matrix, bounding box clip, group and soft mask. Image
//! XObjects go on to `image.rs`.

use crate::pdf::content::decoded_content;
use lopdf::{Dictionary, Object, ObjectId, Stream};

use crate::error::Result;
use crate::ir::{IDENTITY, Node, SourceMeta, compose, transform_point};
use crate::pdf::blend::{apply_path_knockout_masks, children_are_opaque_normal};
use crate::pdf::document::page_resource_dicts;
use crate::pdf::font::build_resource_font_decoders;
use crate::pdf::form::set_paint_opacity;
use crate::pdf::{
    Interpreter, NESTED_CONTENT_COST, inverse_matrix, matrix_operands, numbers, rectangle_path,
};

impl Interpreter<'_, '_> {
    pub(in crate::pdf) fn draw_xobject(&mut self, name: &[u8], depth: usize) -> Result<()> {
        let Some((object_id, stream)) = self.lookup_xobject(name) else {
            self.page.warn(format!(
                "PDF XObject {} was not found",
                String::from_utf8_lossy(name)
            ));
            return Ok(());
        };
        if self.marked_content_hidden || !self.xobject_oc_visible(&stream.dict) {
            return Ok(());
        }
        let subtype = stream
            .dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .unwrap_or_default();
        if subtype == b"Image" {
            self.draw_image(&stream, name)?;
        } else if subtype == b"Form" {
            if let Some(object_id) = object_id
                && !self.visited_forms.insert(object_id)
            {
                self.page.warn(format!(
                    "PDF Form XObject {} {} draws itself; the repeated drawing was skipped",
                    object_id.0, object_id.1
                ));
                return Ok(());
            }
            if !self.charge_operations(NESTED_CONTENT_COST) {
                if let Some(object_id) = object_id {
                    self.visited_forms.remove(&object_id);
                }
                return Ok(());
            }
            let previous_state = self.state.clone();
            let previous_content_base_ctm = self.content_base_ctm;
            let form_matrix = stream
                .dict
                .get(b"Matrix")
                .and_then(Object::as_array)
                .ok()
                .and_then(|matrix| matrix_operands(matrix))
                .unwrap_or(IDENTITY);
            self.state.ctm = compose(self.state.ctm, form_matrix);
            self.content_base_ctm = self.state.ctm;
            let group = stream
                .dict
                .get_deref(b"Group", self.document)
                .and_then(Object::as_dict)
                .ok()
                .cloned();
            let node_start = self.page.nodes.len();
            if group.is_some() {
                self.state.fill_alpha = 1.0;
                self.state.stroke_alpha = 1.0;
                self.state.blend_mode = "normal".into();
                self.state.mask_id = None;
                set_paint_opacity(&mut self.state.fill, 1.0);
                set_paint_opacity(&mut self.state.stroke, 1.0);
            }
            if group.is_none() {
                self.clip_to_form_box(&stream.dict);
            }
            let form_resources = stream
                .dict
                .get_deref(b"Resources", self.document)
                .and_then(Object::as_dict)
                .ok()
                .cloned();
            let form_fonts = build_resource_font_decoders(
                self.document,
                form_resources.as_ref(),
                self.content_limit,
                self.page,
            );
            let mut previous_fonts = Vec::with_capacity(form_fonts.len());
            for (font_name, decoder) in form_fonts {
                let previous = self.fonts.insert(font_name.clone(), decoder);
                previous_fonts.push((font_name, previous));
            }
            let mut pushed_resources = false;
            if let Some(resources) = form_resources {
                self.resources.push(resources.clone());
                pushed_resources = true;
            }
            // A form whose data cannot be decoded is left out with a warning,
            // as PDF viewers leave it out, rather than failing the page; the
            // resources and fonts pushed above are still restored below.
            let content = match decoded_content(&stream, self.content_limit) {
                Ok(content) => content,
                Err(error) => {
                    self.page.warn(format!(
                        "PDF Form XObject {} could not be decoded and was skipped: {error}",
                        String::from_utf8_lossy(name)
                    ));
                    Vec::new()
                }
            };
            // A form starts with no saved state of its own (PDF32000 8.10.1):
            // a `q` it leaves open must not be what the page's next `Q`
            // restores, nor may a stray `Q` in it take the page's.
            let outer_stack = std::mem::take(&mut self.stack);
            let outer_unsaved = std::mem::take(&mut self.unsaved_states);
            let outer_text = self.text.saved_parameters();
            // A path or a clip the form starts and never paints ends with it.
            let previous_path = std::mem::take(&mut self.path);
            let previous_clip_rule = self.pending_clip_rule.take();
            let interpret_result = self.interpret_content(&content, depth + 1);
            self.path = previous_path;
            self.pending_clip_rule = previous_clip_rule;
            self.stack = outer_stack;
            self.unsaved_states = outer_unsaved;
            self.text.restore_parameters(outer_text);
            if pushed_resources {
                self.resources.pop();
            }
            for (font_name, previous) in previous_fonts {
                if let Some(previous) = previous {
                    self.fonts.insert(font_name, previous);
                } else {
                    self.fonts.remove(&font_name);
                }
            }
            self.content_base_ctm = previous_content_base_ctm;
            interpret_result?;
            self.state = previous_state.clone();
            if let Some(group) = group {
                let isolated = group.get(b"I").and_then(Object::as_bool).unwrap_or(false);
                let knockout = group.get(b"K").and_then(Object::as_bool).unwrap_or(false);
                let mut children = self.page.nodes.split_off(node_start);
                let knockout_is_source_over_equivalent =
                    knockout && children_are_opaque_normal(&children);
                if knockout
                    && !knockout_is_source_over_equivalent
                    && !apply_path_knockout_masks(self.page, &mut children, &mut self.mask_counter)
                {
                    self.page.warn(
                        "PDF knockout transparency Form group contains non-path effects that cannot be masked natively",
                    );
                }
                let clip_id = stream
                    .dict
                    .get(b"BBox")
                    .and_then(Object::as_array)
                    .ok()
                    .map(|bbox| numbers(bbox, 4))
                    .filter(|bbox| bbox.len() == 4)
                    .map(|bbox| {
                        self.clip_counter += 1;
                        let id = format!("pdf-clip-{}-{}", self.page.number, self.clip_counter);
                        self.page.clips.push(crate::ir::ClipPath {
                            id: id.clone(),
                            d: rectangle_path(
                                bbox[0],
                                bbox[1],
                                bbox[2] - bbox[0],
                                bbox[3] - bbox[1],
                            ),
                            transform: compose(
                                self.page_matrix,
                                compose(previous_state.ctm, form_matrix),
                            ),
                            fill_rule: "nonzero".into(),
                            parent_id: None,
                            additional_paths: Vec::new(),
                        });
                        id
                    });
                self.node_counter += 1;
                self.page.nodes.push(Node::Group {
                    id: format!("pdf-group-{}-{}", self.page.number, self.node_counter),
                    nodes: children,
                    transform: IDENTITY,
                    opacity: previous_state.fill_alpha,
                    clip_id,
                    meta: SourceMeta {
                        kind: "transparency-group".into(),
                        source_id: format!(
                            "page:{}:xobject:{}",
                            self.page.number,
                            String::from_utf8_lossy(name)
                        ),
                        blend_mode: previous_state.blend_mode.clone(),
                        mask_id: previous_state.mask_id.clone().unwrap_or_default(),
                        alpha_is_shape: previous_state.alpha_is_shape,
                        isolation: isolated,
                        ..SourceMeta::default()
                    },
                });
            }
            if let Some(object_id) = object_id {
                self.visited_forms.remove(&object_id);
            }
        } else {
            self.page.warn(format!(
                "PDF XObject subtype {} is not supported",
                String::from_utf8_lossy(subtype)
            ));
        }
        Ok(())
    }

    fn lookup_xobject(&self, name: &[u8]) -> Option<(Option<ObjectId>, Stream)> {
        for resources in self
            .resources
            .iter()
            .rev()
            .chain(page_resource_dicts(self.document, self.page_id))
        {
            let Ok(xobjects) = resources
                .get_deref(b"XObject", self.document)
                .and_then(Object::as_dict)
            else {
                continue;
            };
            if let Ok(object) = xobjects.get(name) {
                let object_id = object.as_reference().ok();
                if let Ok((_, resolved)) = self.document.dereference(object)
                    && let Ok(stream) = resolved.as_stream()
                {
                    return Some((object_id, stream.clone()));
                }
            }
        }
        None
    }

    /// Clips what follows to the `/BBox` of a form (ISO 32000-1 8.10.1). A
    /// box with the whole page in it needs no clip.
    pub(super) fn clip_to_form_box(&mut self, dictionary: &Dictionary) {
        let Some(bbox) = dictionary
            .get(b"BBox")
            .and_then(Object::as_array)
            .ok()
            .map(|values| numbers(values, 4))
            .filter(|values| values.len() == 4)
        else {
            return;
        };
        let transform = compose(self.page_matrix, self.state.ctm);
        if let Some(inverse) = inverse_matrix(transform) {
            let (left, right) = (bbox[0].min(bbox[2]), bbox[0].max(bbox[2]));
            let (bottom, top) = (bbox[1].min(bbox[3]), bbox[1].max(bbox[3]));
            let (width, height) = (self.page.width, self.page.height);
            let inside = [(0.0, 0.0), (width, 0.0), (0.0, height), (width, height)]
                .into_iter()
                .map(|(x, y)| transform_point(inverse, x, y))
                .all(|(x, y)| x >= left && x <= right && y >= bottom && y <= top);
            if inside {
                return;
            }
        }
        self.clip_counter += 1;
        let id = format!("pdf-clip-{}-{}", self.page.number, self.clip_counter);
        self.page.clips.push(crate::ir::ClipPath {
            id: id.clone(),
            d: rectangle_path(bbox[0], bbox[1], bbox[2] - bbox[0], bbox[3] - bbox[1]),
            transform,
            fill_rule: "nonzero".into(),
            parent_id: self.state.clip_id.take(),
            additional_paths: Vec::new(),
        });
        self.state.clip_id = Some(id);
    }
}
