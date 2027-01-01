//! The content stream interpreter's methods. `Interpreter` and its state
//! are defined in `pdf.rs`; this file runs a list of operations within the
//! page's budget and dispatches each operator, and each child module adds
//! an `impl Interpreter` block for one kind of operator. Child modules of
//! `pdf` see its private fields and helpers, so the methods moved here
//! unchanged; those called from another file are `pub(in crate::pdf)`.

mod actual_text;
mod annotation;
mod color;
mod ext_gstate;
mod image;
mod optional_content;
mod path;
mod resource;
mod shading;
mod text;
mod xobject;

use lopdf::Object;
use lopdf::content::Operation;

use crate::error::Result;
use crate::ir::{IDENTITY, LineCap, LineJoin, compose};
use crate::pdf::codec::normalize_inline_image;
use crate::pdf::content::ContentChunks;
use crate::pdf::form::{cmyk_paint, gray_paint, rgb_paint};
use crate::pdf::{
    Interpreter, MAX_FORM_DEPTH, MAX_GRAPHICS_STACK, MAX_PAGE_MESH_TRIANGLES, MAX_PDF_PAGE_NODES,
    MAX_PDF_PAGE_OPERATIONS, SavedGraphicsState, integer, inverse_matrix, matrix_operands, name,
    number, numbers, operand_signature, string_bytes,
};

impl Interpreter<'_, '_> {
    fn interpret(&mut self, operations: &[Operation], depth: usize) -> Result<()> {
        let effective_depth = self.nesting + depth;
        if effective_depth > MAX_FORM_DEPTH {
            self.page.warn(format!(
                "PDF content is nested more than {MAX_FORM_DEPTH} levels deep (forms, patterns, soft masks or Type3 glyphs); the deeper levels were not drawn"
            ));
            return Ok(());
        }
        let previous_depth = std::mem::replace(&mut self.current_depth, effective_depth);
        let mut result = Ok(());
        for operation in operations {
            if self.node_counter >= MAX_PDF_PAGE_NODES - MAX_PAGE_MESH_TRIANGLES {
                self.page.warn(
                    "PDF page reached its bounded content-node budget; remaining content operators were omitted to reserve mesh-rendering capacity",
                );
                break;
            }
            if !self.charge_operations(1) {
                break;
            }
            result = self.operator(operation, depth);
            if result.is_err() {
                break;
            }
        }
        self.current_depth = previous_depth;
        result
    }

    /// Parse `content` piece by piece and draw each piece. A piece that
    /// cannot be parsed ends the stream with a page warning; what came
    /// before it stays drawn.
    pub(in crate::pdf) fn interpret_content(&mut self, content: &[u8], depth: usize) -> Result<()> {
        let enclosing_actual_text = self.actual_text.is_some();
        let mut chunks = ContentChunks::new(content);
        while let Some(chunk) = chunks.next_chunk(self.content_limit, self.page) {
            match chunk {
                Ok(operations) => self.interpret(&operations, depth)?,
                Err(error) => {
                    self.page.warn(format!(
                        "PDF content stream could not be read from byte {}: {error}; the rest of it was not drawn",
                        chunks.chunk_start
                    ));
                    break;
                }
            }
            if !self.charge_operations(0) {
                break;
            }
        }
        if !enclosing_actual_text {
            self.abandon_actual_text();
        }
        Ok(())
    }

    /// Count `cost` against the page's operator budget. Returns false, after
    /// warning once, when the budget is spent and drawing should stop.
    fn charge_operations(&mut self, cost: usize) -> bool {
        let done = self.budget.operations.get();
        if done >= MAX_PDF_PAGE_OPERATIONS {
            self.page.warn(format!(
                "PDF page needs more than {MAX_PDF_PAGE_OPERATIONS} content operations (including nested forms, patterns and Type3 glyphs); the rest of the page was not drawn"
            ));
            return false;
        }
        self.budget.operations.set(done.saturating_add(cost));
        true
    }

    /// The operands an operator with a fixed signature is run with, as
    /// poppler and pdf.js read them: extra leading operands are dropped,
    /// and an operator with too few operands or one of the wrong type is
    /// skipped. Operators without a fixed signature get every operand.
    fn checked_operands<'operation>(
        &mut self,
        operation: &'operation Operation,
    ) -> Option<&'operation [Object]> {
        let operands = operation.operands.as_slice();
        let Some(signature) = operand_signature(&operation.operator) else {
            return Some(operands);
        };
        let Some(start) = operands.len().checked_sub(signature.len()) else {
            self.page.warn(format!(
                "PDF operator {} has too few operands and was ignored",
                operation.operator
            ));
            return None;
        };
        let used = &operands[start..];
        if !used
            .iter()
            .zip(signature)
            .all(|(operand, kind)| kind.accepts(operand))
        {
            self.page.warn(format!(
                "PDF operator {} has an operand of the wrong type and was ignored",
                operation.operator
            ));
            return None;
        }
        if start > 0 {
            self.page.warn(format!(
                "PDF operator {} has extra operands; the last {} were used",
                operation.operator,
                signature.len()
            ));
        }
        Some(used)
    }

    fn operator(&mut self, operation: &Operation, depth: usize) -> Result<()> {
        let Some(operands) = self.checked_operands(operation) else {
            return Ok(());
        };
        if self.uncoloured_glyph
            && matches!(
                operation.operator.as_str(),
                "g" | "G" | "rg" | "RG" | "k" | "K" | "cs" | "CS" | "sc" | "SC" | "scn" | "SCN"
            )
        {
            return Ok(());
        }
        match operation.operator.as_str() {
            "d1" if self.nesting > 0 && self.page.source_format == "pdf-type3-glyph" => {
                self.uncoloured_glyph = true;
            }
            "BX" => self.compatibility_depth = self.compatibility_depth.saturating_add(1),
            "EX" => self.compatibility_depth = self.compatibility_depth.saturating_sub(1),
            "q" => {
                if self.stack.len() >= MAX_GRAPHICS_STACK {
                    // Keep counting so each matching Q undoes one of these
                    // rather than restoring a state saved further out.
                    self.unsaved_states = self.unsaved_states.saturating_add(1);
                    self.page.warn(format!(
                        "PDF graphics states are nested more than {MAX_GRAPHICS_STACK} deep; the deeper q operators were ignored"
                    ));
                    return Ok(());
                }
                self.stack.push(SavedGraphicsState {
                    graphics: self.state.clone(),
                    text: self.text.saved_parameters(),
                });
            }
            "Q" => {
                if self.unsaved_states > 0 {
                    self.unsaved_states -= 1;
                } else if let Some(saved) = self.stack.pop() {
                    self.state = saved.graphics;
                    self.text.restore_parameters(saved.text);
                } else {
                    self.page.warn("PDF Q operator has no matching q");
                }
            }
            "cm" => {
                if let Some(matrix) = matrix_operands(operands) {
                    let previous = self.state.ctm;
                    let next = compose(previous, matrix);
                    let fill = self.state.fill.clone();
                    let stroke = self.state.stroke.clone();
                    self.state.fill = self.rebase_pattern_paint(&fill, previous, next);
                    self.state.stroke = self.rebase_pattern_paint(&stroke, previous, next);
                    // The clip of a pattern stays where it is on the page.
                    if let Some(inverse) = inverse_matrix(next) {
                        for clip in [
                            &mut self.state.fill_pattern_clip,
                            &mut self.state.stroke_pattern_clip,
                        ]
                        .into_iter()
                        .flatten()
                        {
                            clip.matrix = compose(inverse, compose(previous, clip.matrix));
                        }
                    }
                    self.state.ctm = next;
                }
            }
            "w" => self.state.line_width = number(operands.first()).unwrap_or(1.0).max(0.0),
            "J" => {
                self.state.line_cap = match integer(operands.first()).unwrap_or(0) {
                    1 => LineCap::Round,
                    2 => LineCap::Square,
                    _ => LineCap::Butt,
                };
            }
            "j" => {
                self.state.line_join = match integer(operands.first()).unwrap_or(0) {
                    1 => LineJoin::Round,
                    2 => LineJoin::Bevel,
                    _ => LineJoin::Miter,
                };
            }
            "M" => self.state.miter_limit = number(operands.first()).unwrap_or(10.0).max(1.0),
            "d" => self.apply_dash(operands),
            "m" => self.path.command("M", &numbers(operands, 2)),
            "l" => self.path.command("L", &numbers(operands, 2)),
            "c" => self.path.command("C", &numbers(operands, 6)),
            "v" => {
                let values = numbers(operands, 4);
                if values.len() == 4
                    && let Some((current_x, current_y)) = self.path.current_point
                {
                    self.path.command(
                        "C",
                        &[
                            current_x, current_y, values[0], values[1], values[2], values[3],
                        ],
                    );
                }
            }
            "y" => {
                let values = numbers(operands, 4);
                if values.len() == 4 {
                    self.path.command(
                        "C",
                        &[
                            values[0], values[1], values[2], values[3], values[2], values[3],
                        ],
                    );
                }
            }
            "h" => self.path.command("Z", &[]),
            "re" => {
                let values = numbers(operands, 4);
                if values.len() == 4 {
                    let [x, y, width, height] = [values[0], values[1], values[2], values[3]];
                    self.path.add_rect(x, y, width, height);
                }
            }
            "W" => self.pending_clip_rule = Some("nonzero".into()),
            "W*" => self.pending_clip_rule = Some("evenodd".into()),
            "S" => self.paint_path(false, true, false, "nonzero"),
            "s" => self.paint_path(false, true, true, "nonzero"),
            "f" | "F" => self.paint_path(true, false, false, "nonzero"),
            "f*" => self.paint_path(true, false, false, "evenodd"),
            "B" => self.paint_path(true, true, false, "nonzero"),
            "B*" => self.paint_path(true, true, false, "evenodd"),
            "b" => self.paint_path(true, true, true, "nonzero"),
            "b*" => self.paint_path(true, true, true, "evenodd"),
            "n" => self.finish_clip_and_clear(),
            "g" => {
                self.state.fill_color_space = Object::Name(b"DeviceGray".to_vec());
                self.state.fill_pattern_clip = None;
                self.state.fill = gray_paint(
                    number(operands.first()).unwrap_or(0.0),
                    self.state.fill_alpha,
                )
            }
            "G" => {
                self.state.stroke_color_space = Object::Name(b"DeviceGray".to_vec());
                self.state.stroke_pattern_clip = None;
                self.state.stroke = gray_paint(
                    number(operands.first()).unwrap_or(0.0),
                    self.state.stroke_alpha,
                )
            }
            "rg" => {
                self.state.fill_color_space = Object::Name(b"DeviceRGB".to_vec());
                self.state.fill_pattern_clip = None;
                self.state.fill = rgb_paint(&numbers(operands, 3), self.state.fill_alpha);
            }
            "RG" => {
                self.state.stroke_color_space = Object::Name(b"DeviceRGB".to_vec());
                self.state.stroke_pattern_clip = None;
                self.state.stroke = rgb_paint(&numbers(operands, 3), self.state.stroke_alpha);
            }
            "k" => {
                self.state.fill_color_space = Object::Name(b"DeviceCMYK".to_vec());
                self.state.fill_pattern_clip = None;
                self.state.fill = cmyk_paint(&numbers(operands, 4), self.state.fill_alpha);
            }
            "K" => {
                self.state.stroke_color_space = Object::Name(b"DeviceCMYK".to_vec());
                self.state.stroke_pattern_clip = None;
                self.state.stroke = cmyk_paint(&numbers(operands, 4), self.state.stroke_alpha);
            }
            "cs" => {
                if let Some(name) = name(operands.first()) {
                    self.state.fill_color_space = self.resolve_color_space_name(name);
                    self.state.fill_pattern_clip = None;
                }
            }
            "CS" => {
                if let Some(name) = name(operands.first()) {
                    self.state.stroke_color_space = self.resolve_color_space_name(name);
                    self.state.stroke_pattern_clip = None;
                }
            }
            "sc" | "scn" => self.set_current_color(false, operands),
            "SC" | "SCN" => self.set_current_color(true, operands),
            "BT" => {
                self.text.text_matrix = IDENTITY;
                self.text.line_matrix = IDENTITY;
                self.text.pending_clips.clear();
            }
            "Tf" => {
                self.text.font_name = name(operands.first()).unwrap_or_default().to_vec();
                let size = number(operands.get(1)).unwrap_or(12.0);
                self.text.font_size = size.abs();
                self.text.font_size_negative = size < 0.0;
            }
            "Tm" => {
                if let Some(matrix) = matrix_operands(operands) {
                    self.text.text_matrix = matrix;
                    self.text.line_matrix = matrix;
                }
            }
            "Td" => self.move_text(
                number(operands.first()).unwrap_or(0.0),
                number(operands.get(1)).unwrap_or(0.0),
            ),
            "TD" => {
                let y = number(operands.get(1)).unwrap_or(0.0);
                self.text.leading = -y;
                self.move_text(number(operands.first()).unwrap_or(0.0), y);
            }
            "T*" => self.move_text(0.0, -self.text.leading),
            "Tc" => self.text.character_spacing = number(operands.first()).unwrap_or(0.0),
            "Tw" => self.text.word_spacing = number(operands.first()).unwrap_or(0.0),
            "Tz" => self.text.horizontal_scale = number(operands.first()).unwrap_or(100.0) / 100.0,
            "TL" => self.text.leading = number(operands.first()).unwrap_or(0.0),
            "Ts" => self.text.rise = number(operands.first()).unwrap_or(0.0),
            "Tr" => self.text.rendering_mode = integer(operands.first()).unwrap_or(0),
            "Tj" => {
                if let Some(bytes) = string_bytes(operands.first()) {
                    self.with_signed_font_size(|interpreter| interpreter.show_text(bytes));
                }
            }
            "TJ" => self.with_signed_font_size(|interpreter| {
                interpreter.show_text_array(operands.first());
            }),
            "'" => {
                self.move_text(0.0, -self.text.leading);
                if let Some(bytes) = string_bytes(operands.first()) {
                    self.with_signed_font_size(|interpreter| interpreter.show_text(bytes));
                }
            }
            "\"" => {
                self.text.word_spacing = number(operands.first()).unwrap_or(0.0);
                self.text.character_spacing = number(operands.get(1)).unwrap_or(0.0);
                self.move_text(0.0, -self.text.leading);
                if let Some(bytes) = string_bytes(operands.get(2)) {
                    self.with_signed_font_size(|interpreter| interpreter.show_text(bytes));
                }
            }
            "Do" => {
                if let Some(name) = name(operands.first()) {
                    self.draw_xobject(name, depth)?;
                }
            }
            "gs" => {
                if let Some(name) = name(operands.first()) {
                    self.apply_ext_gstate(name)?;
                }
            }
            "sh" => {
                if let Some(name) = name(operands.first()) {
                    self.draw_shading(name)?;
                }
            }
            "BI" => {
                if let Some(Object::Stream(stream)) = operands.first() {
                    let inline_image = normalize_inline_image(stream.clone());
                    self.draw_image(&inline_image, b"inline")?;
                } else {
                    self.page.warn(
                        "PDF filtered inline image was skipped by the syntax decoder and needs native filter recovery",
                    );
                }
            }
            "ID" | "EI" => {}
            "ET" => self.apply_pending_text_clips(),
            "T_s" | "T_w" | "T_L" | "T_c" => {}
            "BDC" => {
                let tag = name(operands.first()).unwrap_or_default();
                let properties = match operands.get(1) {
                    Some(Object::Name(key)) => self.named_resource_ref(b"Properties", key),
                    Some(dict @ Object::Dictionary(_)) => Some((None, dict)),
                    _ => None,
                };
                let now_hidden = self.marked_content_hidden
                    || (tag == b"OC"
                        && properties.is_some_and(|(id, object)| !self.is_oc_visible(id, object)));
                let actual_text = properties
                    .filter(|_| !now_hidden)
                    .and_then(|(_, object)| object.as_dict().ok())
                    .and_then(|dictionary| self.read_actual_text(dictionary));
                if let Some(text) = actual_text {
                    self.begin_actual_text(text);
                }
                self.marked_content_stack.push(now_hidden);
                self.marked_content_hidden = now_hidden;
            }
            "BMC" => {
                self.marked_content_stack.push(self.marked_content_hidden);
            }
            "EMC" => {
                self.marked_content_stack.pop();
                self.marked_content_hidden =
                    self.marked_content_stack.last().copied().unwrap_or(false);
                self.end_actual_text();
            }
            unsupported
                if self.compatibility_depth == 0
                    && !matches!(unsupported, "ri" | "i" | "d0" | "d1" | "MP" | "DP") =>
            {
                self.page
                    .warn(format!("PDF operator {unsupported} is not yet implemented"));
            }
            _ => {}
        }
        Ok(())
    }
}
