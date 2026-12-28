//! Graphics state parameters set by `d` and by `gs`: the dash pattern, the
//! entries of an ExtGState dictionary (line style, alpha, blend mode,
//! transfer and font), and the soft mask an ExtGState installs.

use crate::pdf::content::decoded_content;
use std::rc::Rc;

use lopdf::Object;

use crate::error::{Error, Result};
use crate::ir::{IDENTITY, LineCap, LineJoin, Node, Page, Paint, SourceMeta, Stroke, compose};
use crate::pdf::blend::{gray_luminosity_mask_colours, known_pdf_blend_mode, pdf_blend_mode};
use crate::pdf::codec::soft_mask_transfer_values;
use crate::pdf::color::components_to_color;
use crate::pdf::document::page_resource_dicts;
use crate::pdf::font::{build_font_decoder, build_resource_font_decoders};
use crate::pdf::form::set_paint_opacity;
use crate::pdf::transfer::Transfer;
use crate::pdf::{
    GraphicsState, Interpreter, NESTED_CONTENT_COST, PathBuilder, TextState, integer,
    matrix_operands, number, numbers, rectangle_path,
};

impl Interpreter<'_, '_> {
    pub(in crate::pdf) fn apply_dash(&mut self, operands: &[Object]) {
        self.state.dash_array = operands
            .first()
            .and_then(|object| object.as_array().ok())
            .map(|values| {
                values
                    .iter()
                    .filter_map(|value| number(Some(value)))
                    .collect()
            })
            .unwrap_or_default();
        self.state.dash_offset = number(operands.get(1)).unwrap_or(0.0);
    }

    pub(in crate::pdf) fn apply_ext_gstate(&mut self, name: &[u8]) -> Result<()> {
        let mut soft_mask = None::<Object>;
        let mut font = None::<Vec<Object>>;
        for resources in self
            .resources
            .iter()
            .rev()
            .chain(page_resource_dicts(self.document, self.page_id))
        {
            let Ok(states) = resources
                .get_deref(b"ExtGState", self.document)
                .and_then(Object::as_dict)
            else {
                continue;
            };
            let Ok(value) = states.get(name) else {
                continue;
            };
            let Ok((_, value)) = self.document.dereference(value) else {
                continue;
            };
            let Ok(dictionary) = value.as_dict() else {
                continue;
            };
            if let Ok(alpha) = dictionary.get(b"ca").and_then(Object::as_float) {
                self.state.fill_alpha = f64::from(alpha).clamp(0.0, 1.0);
                set_paint_opacity(&mut self.state.fill, self.state.fill_alpha);
            }
            if let Ok(alpha) = dictionary.get(b"CA").and_then(Object::as_float) {
                self.state.stroke_alpha = f64::from(alpha).clamp(0.0, 1.0);
                set_paint_opacity(&mut self.state.stroke, self.state.stroke_alpha);
            }
            if let Some(width) = number(dictionary.get(b"LW").ok()) {
                self.state.line_width = width.max(0.0);
            }
            if let Some(cap) = integer(dictionary.get(b"LC").ok()) {
                self.state.line_cap = match cap {
                    1 => LineCap::Round,
                    2 => LineCap::Square,
                    _ => LineCap::Butt,
                };
            }
            if let Some(join) = integer(dictionary.get(b"LJ").ok()) {
                self.state.line_join = match join {
                    1 => LineJoin::Round,
                    2 => LineJoin::Bevel,
                    _ => LineJoin::Miter,
                };
            }
            if let Some(limit) = number(dictionary.get(b"ML").ok()) {
                self.state.miter_limit = limit.max(1.0);
            }
            if let Ok(dash) = dictionary.get(b"D").and_then(Object::as_array) {
                self.state.dash_array = dash
                    .first()
                    .and_then(|object| object.as_array().ok())
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(|value| number(Some(value)))
                            .collect()
                    })
                    .unwrap_or_default();
                self.state.dash_offset = number(dash.get(1)).unwrap_or(0.0);
            }
            if let Ok(alpha_is_shape) = dictionary.get(b"AIS").and_then(Object::as_bool) {
                self.state.alpha_is_shape = alpha_is_shape;
            }
            if let Ok(blend) = dictionary.get(b"BM") {
                // An array lists blend modes in order of preference; the
                // first one the renderer recognises applies (ISO 32000-1
                // 11.6.3), and Normal when none of them is known.
                let blend = match blend {
                    Object::Name(name) => Some(pdf_blend_mode(name)),
                    Object::Array(values) => Some(
                        values
                            .iter()
                            .filter_map(|value| value.as_name().ok())
                            .find_map(known_pdf_blend_mode)
                            .unwrap_or("normal")
                            .to_string(),
                    ),
                    _ => None,
                };
                if let Some(blend) = blend {
                    self.state.blend_mode = blend;
                }
            }
            // /TR2 says the same as /TR and wins over it.
            if let Some(transfer) = [b"TR2".as_slice(), b"TR"]
                .into_iter()
                .find_map(|key| dictionary.get(key).ok())
            {
                self.state.transfer = Transfer::of(self.document, transfer).map(Rc::new);
            }
            soft_mask = dictionary.get(b"SMask").ok().cloned();
            font = dictionary
                .get_deref(b"Font", self.document)
                .and_then(Object::as_array)
                .ok()
                .cloned();
            break;
        }
        if let Some(font) = font {
            self.set_font(name, &font);
        }
        if let Some(soft_mask) = soft_mask {
            self.apply_soft_mask(&soft_mask)?;
        }
        Ok(())
    }

    /// The colour to fill with, after the transfer functions.
    pub(in crate::pdf) fn shown_fill(&self) -> Paint {
        self.shown(&self.state.fill)
    }

    /// The colour to stroke with, after the transfer functions.
    pub(in crate::pdf) fn shown_stroke(&self) -> Paint {
        self.shown(&self.state.stroke)
    }

    pub(in crate::pdf) fn shown(&self, paint: &Paint) -> Paint {
        match &self.state.transfer {
            Some(transfer) => transfer.paint(paint),
            None => paint.clone(),
        }
    }

    /// `/Font [font size]`: what `Tf` sets, with the font itself in place of
    /// its name.
    fn set_font(&mut self, state_name: &[u8], font: &[Object]) {
        let Some(dictionary) = font
            .first()
            .and_then(|font| self.document.dereference(font).ok())
            .and_then(|(_, font)| font.as_dict().ok())
        else {
            return;
        };
        // A resource name cannot hold a zero byte, so this meets no other.
        let mut key = b"\0gs/".to_vec();
        key.extend_from_slice(state_name);
        if !self.fonts.contains_key(&key) {
            let decoder = build_font_decoder(
                self.document,
                state_name,
                dictionary,
                self.content_limit,
                self.page,
            );
            self.fonts.insert(key.clone(), decoder);
        }
        self.text.font_name = key;
        let size = number(font.get(1)).unwrap_or(12.0);
        self.text.font_size = size.abs();
        self.text.font_size_negative = size < 0.0;
    }

    fn apply_soft_mask(&mut self, object: &Object) -> Result<()> {
        let (_, object) = self.document.dereference(object)?;
        if object.as_name().ok() == Some(b"None") {
            self.state.mask_id = None;
            return Ok(());
        }
        let dictionary = object.as_dict()?;
        let mask_type = match dictionary
            .get(b"S")
            .and_then(Object::as_name)
            .unwrap_or(b"Luminosity")
        {
            b"Alpha" => "alpha",
            _ => "luminance",
        };
        let group_object = dictionary
            .get(b"G")
            .map_err(|_| Error::InvalidInput("PDF soft mask dictionary has no /G form".into()))?;
        let (group_id, group_object) = self.document.dereference(group_object)?;
        if group_id.is_some_and(|id| self.visited_forms.contains(&id)) {
            self.page.warn(
                "PDF soft mask is drawn from inside its own mask group; the inner soft mask was ignored",
            );
            self.state.mask_id = None;
            return Ok(());
        }
        if !self.charge_operations(NESTED_CONTENT_COST) {
            self.state.mask_id = None;
            return Ok(());
        }
        let group_stream = group_object.as_stream()?.clone();
        if group_stream
            .dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .unwrap_or_default()
            != b"Form"
        {
            return Err(Error::InvalidInput(
                "PDF soft mask /G is not a Form XObject".into(),
            ));
        }
        let form_matrix = group_stream
            .dict
            .get(b"Matrix")
            .and_then(Object::as_array)
            .ok()
            .and_then(|values| matrix_operands(values))
            .unwrap_or(IDENTITY);
        let resources = group_stream
            .dict
            .get_deref(b"Resources", self.document)
            .and_then(Object::as_dict)
            .ok()
            .cloned();
        let group_dictionary = group_stream
            .dict
            .get_deref(b"Group", self.document)
            .and_then(Object::as_dict)
            .ok();
        let group_color_space = group_dictionary
            .and_then(|group| group.get(b"CS").ok())
            .cloned();
        let form_bbox = group_stream
            .dict
            .get(b"BBox")
            .and_then(Object::as_array)
            .ok()
            .map(|values| numbers(values, 4))
            .filter(|values| values.len() == 4);
        let content = match decoded_content(&group_stream, self.content_limit) {
            Ok(content) => content,
            Err(error) => {
                self.page.warn(format!(
                    "PDF soft mask group could not be decoded; the soft mask was ignored: {error}"
                ));
                self.state.mask_id = None;
                return Ok(());
            }
        };
        let mut mask_page = Page::new(
            self.page.number,
            self.page.width,
            self.page.height,
            "pdf-soft-mask",
        );
        let mut mask_fonts = self.fonts.clone();
        mask_fonts.extend(build_resource_font_decoders(
            self.document,
            resources.as_ref(),
            self.content_limit,
            &mut mask_page,
        ));
        let mut mask_interpreter = Interpreter {
            document: self.document,
            page: &mut mask_page,
            page_matrix: self.page_matrix,
            page_id: self.page_id,
            fonts: mask_fonts,
            resources: resources.into_iter().collect(),
            state: GraphicsState {
                ctm: compose(self.state.ctm, form_matrix),
                ..GraphicsState::default()
            },
            content_base_ctm: compose(self.state.ctm, form_matrix),
            stack: Vec::new(),
            path: PathBuilder::default(),
            pending_clip_rule: None,
            text: TextState::default(),
            node_counter: self.node_counter,
            text_array_nodes: None,
            clip_counter: self.clip_counter,
            mask_counter: self.mask_counter,
            compatibility_depth: self.compatibility_depth,
            visited_forms: self.visited_forms.clone(),
            visited_patterns: self.visited_patterns.clone(),
            mesh_output_count: Rc::clone(&self.mesh_output_count),
            hidden_ocgs: self.hidden_ocgs.clone(),
            marked_content_hidden: false,
            marked_content_stack: Vec::new(),
            actual_text: None,
            content_limit: self.content_limit,
            outline_embedded_pdf_text: self.outline_embedded_pdf_text,
            nesting: self.current_depth + 1,
            current_depth: 0,
            budget: Rc::clone(&self.budget),
            unsaved_states: 0,
            uncoloured_glyph: false,
        };
        if let Some(group_id) = group_id {
            mask_interpreter.visited_forms.insert(group_id);
        }
        mask_interpreter.interpret_content(&content, 0)?;
        self.node_counter = mask_interpreter.node_counter;
        self.clip_counter = mask_interpreter.clip_counter;
        self.mask_counter = mask_interpreter.mask_counter;
        drop(mask_interpreter);
        self.mask_counter += 1;
        let mask_id = format!("pdf-mask-{}-{}", self.page.number, self.mask_counter);
        let mask_transform = compose(self.page_matrix, compose(self.state.ctm, form_matrix));
        let mut mask_nodes = mask_page.nodes;
        if let Some(bbox) = form_bbox {
            self.clip_counter += 1;
            let clip_id = format!("pdf-clip-{}-{}", self.page.number, self.clip_counter);
            mask_page.clips.push(crate::ir::ClipPath {
                id: clip_id.clone(),
                d: rectangle_path(bbox[0], bbox[1], bbox[2] - bbox[0], bbox[3] - bbox[1]),
                transform: mask_transform,
                fill_rule: "nonzero".into(),
                parent_id: None,
                additional_paths: Vec::new(),
            });
            mask_nodes = vec![Node::Group {
                id: format!("{mask_id}-group"),
                nodes: mask_nodes,
                transform: IDENTITY,
                opacity: 1.0,
                clip_id: Some(clip_id),
                meta: SourceMeta {
                    kind: "soft-mask-group".into(),
                    ..SourceMeta::default()
                },
            }];
        }
        self.page.clips.extend(mask_page.clips);
        self.page.masks.extend(mask_page.masks);
        let transfer_values = dictionary.get(b"TR").ok().map_or_else(
            || Some(Vec::new()),
            |transfer| soft_mask_transfer_values(self.document, transfer),
        );
        if dictionary.get(b"TR").is_ok() && transfer_values.is_none() {
            self.page
                .warn("PDF soft-mask transfer function /TR is unsupported");
        }
        // A luminosity group is composited over its backdrop colour /BC,
        // black by default, and the mask takes the backdrop's value wherever
        // the group paints nothing -- outside its /BBox too (PDF
        // 32000-1:2008 11.6.5.2). An SVG mask is transparent there instead,
        // which is only the same thing for a black backdrop with no /TR, so
        // otherwise the backdrop is painted under the whole page.
        let backdrop = dictionary
            .get(b"BC")
            .and_then(Object::as_array)
            .ok()
            .map(|backdrop| numbers(backdrop, usize::MAX));
        let has_transfer = transfer_values
            .as_ref()
            .is_some_and(|values| !values.is_empty());
        if mask_type == "luminance" && (backdrop.is_some() || has_transfer) {
            let color = backdrop.map_or_else(
                || "#000000".to_string(),
                |components| {
                    components_to_color(self.document, group_color_space.as_ref(), &components)
                },
            );
            mask_nodes.insert(
                0,
                Node::Path {
                    id: format!("{mask_id}-backdrop"),
                    d: rectangle_path(0.0, 0.0, self.page.width, self.page.height),
                    fill_rule: "nonzero".into(),
                    fill: Paint::solid(color),
                    stroke: Stroke::default(),
                    transform: IDENTITY,
                    clip_id: None,
                    meta: SourceMeta {
                        kind: "mask-backdrop".into(),
                        ..SourceMeta::default()
                    },
                },
            );
        }
        if mask_type == "luminance" {
            gray_luminosity_mask_colours(&mut mask_nodes);
        }
        self.page.masks.push(crate::ir::MaskDefinition {
            id: mask_id.clone(),
            mask_type: mask_type.into(),
            nodes: mask_nodes,
            transfer_values: transfer_values.unwrap_or_default(),
        });
        for warning in mask_page.warnings {
            self.page.warn(format!("soft mask: {warning}"));
        }
        self.state.mask_id = Some(mask_id);
        Ok(())
    }
}
