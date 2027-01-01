//! Text operators: moving the text position (`Td`, `TD`, `T*`, `'`, `"`),
//! showing strings (`Tj`, `TJ`) with their glyph advances, Type3 glyph
//! programs, and the text clip that `ET` installs for clipping render modes.

use crate::pdf::content::decoded_content;
use std::rc::Rc;

use lopdf::Object;

use crate::ir::{
    IDENTITY, Matrix, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun, compose,
};
use crate::pdf::cmap::bytes_to_u32;
use crate::pdf::font::{Type3Font, build_resource_font_decoders};
use crate::pdf::font_name::{
    displayed_text, needs_embedded_glyphs, pdf_font_stack, should_outline_pdf_text,
    stable_pdf_symbol_fallback, with_generic_family,
};
use crate::pdf::{
    Interpreter, MAX_PDF_PAGE_TEXT_BYTES, NESTED_CONTENT_COST, PathBuilder, PendingTextClip,
    TextState, matrix_maximum_scale, number, rebase_pattern_paint, rectangle_path, string_bytes,
};

impl Interpreter<'_, '_> {
    pub(in crate::pdf) fn apply_pending_text_clips(&mut self) {
        let mut pending = std::mem::take(&mut self.text.pending_clips).into_iter();
        let Some(first) = pending.next() else {
            return;
        };
        let parent_id = self.state.clip_id.clone();
        self.clip_counter += 1;
        let id = format!("pdf-text-clip-{}-{}", self.page.number, self.clip_counter);
        self.page.clips.push(crate::ir::ClipPath {
            id: id.clone(),
            d: first.d,
            transform: first.transform,
            fill_rule: "nonzero".into(),
            parent_id,
            additional_paths: pending
                .map(|pending| crate::ir::ClipMember {
                    d: pending.d,
                    transform: pending.transform,
                    fill_rule: "nonzero".into(),
                })
                .collect(),
        });
        self.state.clip_id = Some(id);
    }

    pub(in crate::pdf) fn move_text(&mut self, x: f64, y: f64) {
        let translation = [1.0, 0.0, 0.0, 1.0, x, y];
        self.text.line_matrix = compose(self.text.line_matrix, translation);
        self.text.text_matrix = self.text.line_matrix;
    }

    pub(in crate::pdf) fn show_text(&mut self, bytes: &[u8]) {
        let shown = self.budget.text_bytes.get();
        let allowed = MAX_PDF_PAGE_TEXT_BYTES.saturating_sub(shown);
        if bytes.len() > allowed {
            self.page.warn(format!(
                "PDF page shows more than {MAX_PDF_PAGE_TEXT_BYTES} bytes of text; the rest was not drawn"
            ));
        }
        let bytes = &bytes[..bytes.len().min(allowed)];
        if bytes.is_empty() {
            return;
        }
        self.budget.text_bytes.set(shown + bytes.len());
        let translated = self.fonts.get(&self.text.font_name).and_then(|decoder| {
            match (&decoder.cid_cmap, &decoder.predefined_cmap) {
                (Some(cmap), _) => Some(cmap.translate(bytes)),
                (None, Some(cmap)) => Some(cmap.translate(bytes)),
                (None, None) => None,
            }
        });
        let bytes = translated.as_deref().unwrap_or(bytes);
        let Some((vertical, code_length, widths, default_width)) =
            self.fonts.get(&self.text.font_name).and_then(|decoder| {
                decoder.vertical.clone().map(|vertical| {
                    (
                        vertical,
                        decoder.code_length(),
                        decoder.widths.clone(),
                        decoder.default_width,
                    )
                })
            })
        else {
            self.show_text_run(bytes);
            return;
        };
        // Vertical writing (PDF32000 9.7.4.3): each glyph is drawn with its
        // horizontal origin at the vertical origin minus the position
        // vector, and the pen then moves down by the glyph's own vertical
        // displacement plus the character spacing.
        let font_size = self.text.font_size;
        for code in bytes.chunks(code_length) {
            let cid = bytes_to_u32(code);
            let horizontal_width = widths.get(&cid).copied().unwrap_or(default_width);
            let (w1, vx, vy) = vertical.metrics.get(&cid).copied().unwrap_or((
                vertical.default_w1,
                horizontal_width / 2.0,
                vertical.default_vy,
            ));
            let origin = self.text.text_matrix;
            self.text.text_matrix = compose(
                origin,
                [
                    1.0,
                    0.0,
                    0.0,
                    1.0,
                    -vx / 1_000.0 * font_size * self.text.horizontal_scale,
                    -vy / 1_000.0 * font_size,
                ],
            );
            if let Some(turn) = self.vertical_form(code, horizontal_width) {
                self.text.text_matrix = compose(self.text.text_matrix, turn);
            }
            self.show_text_run(code);
            let is_space = self
                .fonts
                .get(&self.text.font_name)
                .is_some_and(|decoder| decoder.is_word_space(code));
            let word_spacing = if is_space {
                self.text.word_spacing
            } else {
                0.0
            };
            let advance = w1 / 1_000.0 * font_size + self.text.character_spacing + word_spacing;
            self.text.text_matrix = compose(origin, [1.0, 0.0, 0.0, 1.0, 0.0, advance]);
        }
    }

    /// Where the glyph a browser has for a character of vertical text has to
    /// go. The font in the file has forms of its own for these (`、` in the
    /// upper right of its square, `「` and `ー` turned), but text drawn in
    /// another font gets the horizontal ones.
    fn vertical_form(&self, code: &[u8], width: f64) -> Option<Matrix> {
        let decoder = self.fonts.get(&self.text.font_name)?;
        if should_outline_pdf_text(
            decoder.requires_outline,
            decoder.font_data.is_some(),
            self.outline_embedded_pdf_text,
        ) || !decoder.may_be_vertical_form(bytes_to_u32(code))
        {
            return None;
        }
        let (text, _) = decoder.decode(code);
        let mut characters = text.chars();
        let (Some(character), None) = (characters.next(), characters.next()) else {
            return None;
        };
        let size = self.text.font_size;
        let shift = |by: f64| Some([1.0, 0.0, 0.0, 1.0, by * size, by * size]);
        match character {
            '、' | '。' | '，' | '．' => shift(0.6),
            'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'っ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ' | 'ゕ' | 'ゖ'
            | 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ッ' | 'ャ' | 'ュ' | 'ョ' | 'ヮ' | 'ヵ' | 'ヶ' => {
                shift(0.1)
            }
            'ー' | '―' | '—' | '–' | '‐' | '〜' | '～' | '－' | '−' | '…' | '‥' | '：' | '＝'
            | '｜' | '（' | '）' | '〔' | '〕' | '［' | '］' | '｛' | '｝' | '〈' | '〉' | '《'
            | '》' | '「' | '」' | '『' | '』' | '【' | '】' | '〖' | '〗' => {
                // A quarter turn clockwise about the middle of the square.
                let x = width / 2_000.0 * size * self.text.horizontal_scale;
                let y = 0.38 * size;
                Some([0.0, -1.0, 1.0, 0.0, x - y, y + x])
            }
            _ => None,
        }
    }

    fn show_text_run(&mut self, bytes: &[u8]) {
        let has_fill = matches!(self.text.rendering_mode, 0 | 2 | 4 | 6);
        let has_stroke = matches!(self.text.rendering_mode, 1 | 2 | 5 | 6);
        let pattern_clip = self.selected_pattern_clip(has_fill, has_stroke);
        let paint_clip_id = self.install_pattern_bbox_clip(pattern_clip);
        let decoder = self.fonts.get(&self.text.font_name);
        let (text, replacement) = decoder.map_or_else(
            || (bytes.iter().map(|byte| char::from(*byte)).collect(), true),
            |decoder| decoder.decode(bytes),
        );
        if replacement {
            self.page.warn(format!(
                "font {} required replacement glyphs while decoding text",
                String::from_utf8_lossy(&self.text.font_name)
            ));
        }
        if self.marked_content_hidden {
            self.advance_text_bytes(bytes, &text);
            return;
        }
        if let Some(type3) = decoder.and_then(|decoder| decoder.type3.clone()) {
            // A CharProc always paints, so mode 3 (invisible) is the one
            // mode this glyph program cannot approximate: draw nothing
            // rather than a visible glyph an invisible-text mode promised
            // would not appear.
            if self.text.rendering_mode == 3 {
                self.advance_text_bytes(bytes, &text);
                return;
            }
            if self.text.rendering_mode != 0 {
                self.page.warn(format!(
                    "PDF Type3 text rendering mode {} is approximated by its CharProc paint operators",
                    self.text.rendering_mode
                ));
            }
            self.render_type3_text(bytes, &text, &type3);
            self.advance_text_bytes(bytes, &text);
            return;
        }
        self.node_counter += 1;
        let mut font_family = decoder
            .map(|decoder| decoder.family.clone())
            .unwrap_or_else(|| "Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif".into());
        let stable_symbol = stable_pdf_symbol_fallback(&font_family, &text);
        font_family = with_generic_family(
            pdf_font_stack(&font_family),
            decoder.and_then(|decoder| decoder.generic_family),
        );
        if stable_symbol.is_some() {
            font_family = "Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif".into();
        }
        let compensation = [
            self.text.horizontal_scale,
            0.0,
            0.0,
            -1.0,
            0.0,
            self.text.rise,
        ];
        let transform = compose(
            self.page_matrix,
            compose(self.state.ctm, compose(self.text.text_matrix, compensation)),
        );
        let mut outline_failure = None;
        let explicit_fidelity_outline = self.text.rendering_mode != 3
            && decoder.is_some_and(|decoder| {
                !decoder.requires_outline
                    && should_outline_pdf_text(
                        decoder.requires_outline,
                        decoder.font_data.is_some(),
                        self.outline_embedded_pdf_text,
                    )
                    && stable_symbol.is_none()
            });
        let outline_path = if self.text.rendering_mode == 3 {
            None
        } else {
            decoder
                .filter(|decoder| {
                    // Where the file does not say which character a code is,
                    // the embedded glyph is all there is to show.
                    should_outline_pdf_text(
                        decoder.requires_outline
                            || (decoder.font_data.is_some()
                                && (replacement || needs_embedded_glyphs(&text))),
                        decoder.font_data.is_some(),
                        self.outline_embedded_pdf_text,
                    ) && stable_symbol.is_none()
                })
                .and_then(|decoder| {
                    match decoder.outline_path(
                        bytes,
                        self.text.character_spacing / self.text.font_size.max(1e-12),
                        self.text.word_spacing / self.text.font_size.max(1e-12),
                    ) {
                        Ok(path) => Some(path),
                        Err(reason) => {
                            outline_failure = Some(reason);
                            None
                        }
                    }
                })
        };
        if let Some(path_data) = outline_path {
            if path_data.is_empty() {
                self.advance_text_bytes(bytes, &text);
                return;
            }
            let glyph_matrix = [
                self.text.font_size * self.text.horizontal_scale,
                0.0,
                0.0,
                self.text.font_size,
                0.0,
                self.text.rise,
            ];
            let glyph_space_scale =
                matrix_maximum_scale(compose(self.text.text_matrix, glyph_matrix)).max(1e-12);
            let glyph_transform = compose(
                self.page_matrix,
                compose(self.state.ctm, compose(self.text.text_matrix, glyph_matrix)),
            );
            if matches!(self.text.rendering_mode, 4..=7) {
                self.text.pending_clips.push(PendingTextClip {
                    d: path_data.clone(),
                    transform: glyph_transform,
                });
            }
            if self.text.rendering_mode == 7 {
                self.advance_text_bytes(bytes, &text);
                return;
            }
            // Pattern paints are defined in the space of the CTM, but the
            // outline sits in glyph space: rebase them so that the tiles
            // keep their size and phase instead of growing with the font.
            let glyph_space = compose(self.state.ctm, compose(self.text.text_matrix, glyph_matrix));
            let fill = if has_fill {
                let fill = self.shown_fill();
                rebase_pattern_paint(&mut self.page.patterns, &fill, self.state.ctm, glyph_space)
            } else {
                Paint::None
            };
            let stroke_paint = if has_stroke {
                let stroke = self.shown_stroke();
                rebase_pattern_paint(
                    &mut self.page.patterns,
                    &stroke,
                    self.state.ctm,
                    glyph_space,
                )
            } else {
                Paint::None
            };
            self.page.nodes.push(Node::Path {
                id: format!(
                    "pdf-text-outline-{}-{}",
                    self.page.number, self.node_counter
                ),
                d: path_data,
                fill_rule: "nonzero".into(),
                fill,
                stroke: Stroke {
                    paint: stroke_paint,
                    width: self.stroke_width() / glyph_space_scale,
                    line_cap: self.state.line_cap,
                    line_join: self.state.line_join,
                    miter_limit: self.state.miter_limit,
                    dash_array: self
                        .state
                        .dash_array
                        .iter()
                        .map(|value| value / glyph_space_scale)
                        .collect(),
                    dash_offset: self.state.dash_offset / glyph_space_scale,
                },
                transform: glyph_transform,
                clip_id: paint_clip_id.clone(),
                meta: SourceMeta {
                    kind: "text-outline".into(),
                    source_id: format!(
                        "page:{}:font:{}",
                        self.page.number,
                        String::from_utf8_lossy(&self.text.font_name)
                    ),
                    semantic_role: "text".into(),
                    alt_text: decoder
                        .and_then(|font| font.japan1_labels.as_ref())
                        .map_or_else(|| text.clone(), |labels| labels.decode(bytes)),
                    blend_mode: self.state.blend_mode.clone(),
                    mask_id: self.state.mask_id.clone().unwrap_or_default(),
                    alpha_is_shape: self.state.alpha_is_shape,
                    ..SourceMeta::default()
                },
            });
            if explicit_fidelity_outline {
                self.page.warn(format!(
                    "embedded font {} was outlined by explicit fidelity mode; verify the source font's outline and embedding rights",
                    decoder.map_or("unknown", |decoder| decoder.family.as_str())
                ));
            }
            self.advance_text_bytes(bytes, &text);
            return;
        }
        if self.text.rendering_mode != 3
            && decoder.is_some_and(|decoder| decoder.requires_outline)
            && stable_symbol.is_none()
        {
            self.page.warn(format!(
                "embedded custom font {} is emitted as editable fallback text: {}",
                decoder.map_or("unknown", |decoder| decoder.family.as_str()),
                outline_failure.unwrap_or("glyph outline recovery is pending")
            ));
        }
        if self.text.rendering_mode > 3 {
            self.page.warn(format!(
                "PDF text rendering mode {} requires an unavailable glyph-outline clip; the box of the text stands in for it",
                self.text.rendering_mode
            ));
            let em = self.text.font_size;
            let advance = self.fonts.get(&self.text.font_name).map_or(em, |decoder| {
                decoder.width(bytes) * em
                    + decoder.code_count(bytes) as f64 * self.text.character_spacing
            });
            self.text.pending_clips.push(PendingTextClip {
                d: rectangle_path(0.0, self.text.rise - 0.25 * em, advance, 1.2 * em),
                transform: compose(
                    self.page_matrix,
                    compose(
                        self.state.ctm,
                        compose(
                            self.text.text_matrix,
                            [self.text.horizontal_scale, 0.0, 0.0, 1.0, 0.0, 0.0],
                        ),
                    ),
                ),
            });
            if self.text.rendering_mode == 7 {
                self.advance_text_bytes(bytes, &text);
                return;
            }
        }
        let text_space_scale =
            matrix_maximum_scale(compose(self.text.text_matrix, compensation)).max(1e-12);
        let horizontal_scale = self.text.horizontal_scale.abs().max(1e-12);
        let glyph_width = decoder.map_or(bytes.len() as f64 * 0.5, |decoder| decoder.width(bytes));
        let character_count =
            decoder.map_or(bytes.len(), |decoder| decoder.code_count(bytes)) as f64;
        let spaces = decoder.map_or(0, |decoder| decoder.word_space_count(bytes)) as f64;
        let target_advance = glyph_width * self.text.font_size
            + (character_count * self.text.character_spacing + spaces * self.text.word_spacing)
                / horizontal_scale;
        // As for outlines: the text node sits in text space, so pattern
        // paints are rebased onto it to keep their page-space tiling.
        let text_space = compose(self.state.ctm, compose(self.text.text_matrix, compensation));
        let text_fill = if has_fill {
            let fill = self.shown_fill();
            rebase_pattern_paint(&mut self.page.patterns, &fill, self.state.ctm, text_space)
        } else {
            Paint::None
        };
        let text_stroke = if has_stroke {
            let stroke = self.shown_stroke();
            rebase_pattern_paint(&mut self.page.patterns, &stroke, self.state.ctm, text_space)
        } else {
            Paint::None
        };
        let node_id = format!("pdf-text-{}-{}", self.page.number, self.node_counter);
        if let Some(shown) = &mut self.text_array_nodes {
            shown.push(node_id.clone());
        }
        self.page.nodes.push(Node::Text {
            id: node_id,
            x: 0.0,
            y: 0.0,
            runs: vec![TextRun {
                text: displayed_text(stable_symbol.unwrap_or(&text)).into_owned(),
                font_family,
                font_size: self.text.font_size,
                bold: decoder.is_some_and(|decoder| decoder.bold),
                italic: decoder.is_some_and(|decoder| decoder.italic),
                fill: text_fill,
                baseline_shift: 0.0,
                glyph_x_offsets: decoder
                    .and_then(|decoder| {
                        decoder.glyph_x_offsets(
                            bytes,
                            self.text.font_size,
                            self.text.character_spacing,
                            self.text.word_spacing,
                            self.text.horizontal_scale,
                        )
                    })
                    .filter(|offsets| {
                        offsets.len() == stable_symbol.unwrap_or(&text).chars().count()
                    })
                    .unwrap_or_default(),
                target_advance: (target_advance.is_finite() && target_advance > 0.0)
                    .then_some(target_advance),
                underline: false,
                line_through: false,
                ..TextRun::default()
            }],
            anchor: TextAnchor::Start,
            transform,
            opacity: 1.0,
            stroke: Stroke {
                paint: text_stroke,
                width: self.stroke_width() / text_space_scale,
                line_cap: self.state.line_cap,
                line_join: self.state.line_join,
                miter_limit: self.state.miter_limit,
                dash_array: self
                    .state
                    .dash_array
                    .iter()
                    .map(|value| value / text_space_scale)
                    .collect(),
                dash_offset: self.state.dash_offset / text_space_scale,
            },
            clip_id: paint_clip_id,
            meta: SourceMeta {
                kind: "text".into(),
                source_id: format!(
                    "page:{}:font:{}",
                    self.page.number,
                    String::from_utf8_lossy(&self.text.font_name)
                ),
                semantic_role: "text".into(),
                alt_text: text.clone(),
                blend_mode: self.state.blend_mode.clone(),
                mask_id: self.state.mask_id.clone().unwrap_or_default(),
                alpha_is_shape: self.state.alpha_is_shape,
                ..SourceMeta::default()
            },
        });
        self.advance_text_bytes(bytes, &text);
    }

    fn render_type3_text(&mut self, bytes: &[u8], text: &str, font: &Type3Font) {
        let Some(decoder) = self.fonts.get(&self.text.font_name) else {
            return;
        };
        let widths = decoder.widths.clone();
        let default_width = decoder.default_width;
        let code_width = |code: u8| {
            widths
                .get(&u32::from(code))
                .copied()
                .unwrap_or(default_width)
                / 1_000.0
        };
        let mut x_offset = 0.0;
        let mut glyph_nodes = Vec::new();
        for code in bytes {
            if font.glyphs.contains_key(code) && !self.charge_operations(NESTED_CONTENT_COST) {
                break;
            }
            let word_spacing = if *code == b' ' {
                self.text.word_spacing / self.text.font_size.max(1e-12)
            } else {
                0.0
            };
            let advance = code_width(*code)
                + self.text.character_spacing / self.text.font_size.max(1e-12)
                + word_spacing;
            let start = x_offset;
            x_offset += advance;
            let Some(stream) = font.glyphs.get(code) else {
                if !char::from(*code).is_whitespace() {
                    self.page.warn(format!(
                        "PDF Type3 font {} has no CharProc for code {code}",
                        String::from_utf8_lossy(&self.text.font_name)
                    ));
                }
                continue;
            };
            let glyph_matrix = [
                self.text.font_size * self.text.horizontal_scale,
                0.0,
                0.0,
                self.text.font_size,
                0.0,
                self.text.rise,
            ];
            let placement = [1.0, 0.0, 0.0, 1.0, start, 0.0];
            let total = compose(
                self.page_matrix,
                compose(
                    self.state.ctm,
                    compose(
                        self.text.text_matrix,
                        compose(glyph_matrix, compose(placement, font.font_matrix)),
                    ),
                ),
            );
            let mut glyph_page = Page::new(
                self.page.number,
                self.page.width,
                self.page.height,
                "pdf-type3-glyph",
            );
            let mut glyph_fonts = self.fonts.clone();
            glyph_fonts.extend(build_resource_font_decoders(
                self.document,
                font.resources.as_ref(),
                self.content_limit,
                &mut glyph_page,
            ));
            let content = match decoded_content(stream, self.content_limit) {
                Ok(content) => content,
                Err(error) => {
                    self.page.warn(format!(
                        "PDF Type3 glyph stream could not be decoded: {error}"
                    ));
                    continue;
                }
            };
            let mut initial_state = self.state.clone();
            initial_state.ctm = IDENTITY;
            initial_state.clip_id = None;
            initial_state.blend_mode = "normal".into();
            initial_state.mask_id = None;
            // The glyph is drawn in glyph space; a pattern chosen for the
            // text keeps the size and phase it has on the page.
            let glyph_space = compose(
                self.state.ctm,
                compose(
                    self.text.text_matrix,
                    compose(glyph_matrix, compose(placement, font.font_matrix)),
                ),
            );
            initial_state.fill = rebase_pattern_paint(
                &mut self.page.patterns,
                &self.state.fill,
                self.state.ctm,
                glyph_space,
            );
            initial_state.stroke = rebase_pattern_paint(
                &mut self.page.patterns,
                &self.state.stroke,
                self.state.ctm,
                glyph_space,
            );
            let mut glyph_interpreter = Interpreter {
                document: self.document,
                page: &mut glyph_page,
                page_matrix: total,
                page_id: self.page_id,
                fonts: glyph_fonts,
                resources: font.resources.clone().into_iter().collect(),
                state: initial_state,
                content_base_ctm: IDENTITY,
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
            let interpretation = glyph_interpreter.interpret_content(&content, 0);
            self.node_counter = glyph_interpreter.node_counter;
            self.clip_counter = glyph_interpreter.clip_counter;
            self.mask_counter = glyph_interpreter.mask_counter;
            drop(glyph_interpreter);
            if let Err(error) = interpretation {
                self.page
                    .warn(format!("PDF Type3 glyph could not be interpreted: {error}"));
            }
            glyph_nodes.append(&mut glyph_page.nodes);
            self.page.clips.append(&mut glyph_page.clips);
            self.page.masks.append(&mut glyph_page.masks);
            self.page.patterns.append(&mut glyph_page.patterns);
            for warning in glyph_page.warnings {
                if warning.starts_with("Type3 glyph: ") {
                    self.page.warn(warning);
                } else {
                    self.page.warn(format!("Type3 glyph: {warning}"));
                }
            }
        }
        if glyph_nodes.is_empty() {
            return;
        }
        self.node_counter += 1;
        self.page.nodes.push(Node::Group {
            id: format!("pdf-type3-text-{}-{}", self.page.number, self.node_counter),
            nodes: glyph_nodes,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: self.state.clip_id.clone(),
            meta: SourceMeta {
                kind: "type3-text".into(),
                source_id: format!(
                    "page:{}:font:{}",
                    self.page.number,
                    String::from_utf8_lossy(&self.text.font_name)
                ),
                semantic_role: "text".into(),
                alt_text: text.into(),
                blend_mode: self.state.blend_mode.clone(),
                mask_id: self.state.mask_id.clone().unwrap_or_default(),
                alpha_is_shape: self.state.alpha_is_shape,
                ..SourceMeta::default()
            },
        });
    }

    /// Shows text with a negative `Tf` size: the glyphs and their advances
    /// are scaled by the negative size, which turns text space by 180°.
    /// The size is kept positive everywhere else, so the text matrix is
    /// turned for the duration of the show and turned back afterwards; a
    /// half turn is its own inverse, so the advance comes out reversed.
    pub(in crate::pdf) fn with_signed_font_size(&mut self, show: impl FnOnce(&mut Self)) {
        if !self.text.font_size_negative {
            show(self);
            return;
        }
        const HALF_TURN: Matrix = [-1.0, 0.0, 0.0, -1.0, 0.0, 0.0];
        self.text.text_matrix = compose(self.text.text_matrix, HALF_TURN);
        show(self);
        self.text.text_matrix = compose(self.text.text_matrix, HALF_TURN);
    }

    pub(in crate::pdf) fn show_text_array(&mut self, operand: Option<&Object>) {
        let Some(array) = operand.and_then(|object| object.as_array().ok()) else {
            return;
        };
        // The strings of one array become separate text nodes. Record that
        // one operator drew them, so that a number the array splits for
        // kerning ("[(2,) -1.1 (0) -12.3 (5)] TJ") can be read as one.
        let outer = self.text_array_nodes.replace(Vec::new());
        self.show_text_array_items(array);
        if let Some(shown) = std::mem::replace(&mut self.text_array_nodes, outer)
            && shown.len() > 1
        {
            self.page.text_sequences.push(shown);
        }
    }

    fn show_text_array_items(&mut self, array: &[Object]) {
        for item in array {
            if let Some(bytes) = string_bytes(Some(item)) {
                self.show_text(bytes);
            } else if let Some(adjustment) = number(Some(item)) {
                let vertical = self
                    .fonts
                    .get(&self.text.font_name)
                    .is_some_and(|decoder| decoder.vertical.is_some());
                if vertical {
                    // In vertical writing a TJ number moves the pen down.
                    let shift = -adjustment / 1_000.0 * self.text.font_size;
                    self.text.text_matrix =
                        compose(self.text.text_matrix, [1.0, 0.0, 0.0, 1.0, 0.0, shift]);
                } else {
                    self.advance_text(
                        "",
                        -adjustment / 1_000.0 * self.text.font_size * self.text.horizontal_scale,
                    );
                }
            }
        }
    }

    fn advance_text(&mut self, text: &str, extra: f64) {
        let character_count = text.chars().count() as f64;
        let spaces = text.chars().filter(|character| *character == ' ').count() as f64;
        let advance = character_count * self.text.font_size * 0.5 * self.text.horizontal_scale
            + character_count * self.text.character_spacing
            + spaces * self.text.word_spacing
            + extra;
        self.text.text_matrix = compose(self.text.text_matrix, [1.0, 0.0, 0.0, 1.0, advance, 0.0]);
    }

    fn advance_text_bytes(&mut self, bytes: &[u8], text: &str) {
        let decoder = self.fonts.get(&self.text.font_name);
        let glyph_width = decoder.map_or(bytes.len() as f64 * 0.5, |decoder| decoder.width(bytes));
        let character_count =
            decoder.map_or(bytes.len(), |decoder| decoder.code_count(bytes)) as f64;
        let spaces = decoder.map_or_else(
            || text.chars().filter(|character| *character == ' ').count(),
            |decoder| decoder.word_space_count(bytes),
        ) as f64;
        let advance = glyph_width * self.text.font_size * self.text.horizontal_scale
            + character_count * self.text.character_spacing
            + spaces * self.text.word_spacing;
        self.text.text_matrix = compose(self.text.text_matrix, [1.0, 0.0, 0.0, 1.0, advance, 0.0]);
    }
}
