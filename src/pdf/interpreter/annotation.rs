//! Annotations drawn after the page content: link annotations recorded as
//! hyperlinks with their borders, appearance streams placed in the
//! annotation rectangle, and the fallbacks drawn when an annotation has no
//! appearance (free text, text and choice fields, check boxes, radio and
//! push buttons, variable text).

use crate::pdf::content::decoded_content;
use std::collections::HashSet;

use lopdf::{Dictionary, Object, Stream};

use crate::error::Result;
use crate::ir::{
    Hyperlink, IDENTITY, LineCap, LineJoin, Node, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
    compose, transform_point,
};
use crate::pdf::annotation::{
    SYNTHESIZED_ANNOTATION_SUBTYPES, annotation_rect, free_text_appearance_style,
    synthesized_annotation_appearance, widget_box_appearance, wrap_free_text_annotation,
};
use crate::pdf::color::components_to_color;
use crate::pdf::font::build_resource_font_decoders;
use crate::pdf::form::{
    PdfChoiceOption, bounded_form_appearance, decode_pdf_annotation_text, pdf_choice_options,
    pdf_string_array, selected_choice_options,
};
use crate::pdf::{
    GraphicsState, Interpreter, MAX_PDF_ANNOTATIONS_PER_PAGE, MAX_PDF_CHOICE_OPTIONS,
    MAX_PDF_CHOICE_TEXT_BYTES, MAX_PDF_DEFAULT_APPEARANCE_BYTES, MAX_PDF_FORM_VALUE_BYTES,
    MAX_PDF_PAGE_NODES, integer, matrix_operands, number, numbers, rectangle_path, string_bytes,
};

/// How the text of a field without an appearance is laid out.
#[derive(Clone, Copy)]
enum FieldLayout {
    /// From the top, wrapped.
    Lines,
    /// One line, centred in the field's height.
    SingleLine,
    /// One character in each of so many equal cells.
    Comb(usize),
}

impl Interpreter<'_, '_> {
    pub(in crate::pdf) fn render_annotations(&mut self) -> Result<()> {
        let Ok(page_dict) = self.document.get_dictionary(self.page_id) else {
            return Ok(());
        };
        let Ok(annots_obj) = page_dict.get_deref(b"Annots", self.document) else {
            return Ok(());
        };
        let Ok(annots) = annots_obj.as_array() else {
            return Ok(());
        };
        if annots.len() > MAX_PDF_ANNOTATIONS_PER_PAGE {
            self.page.warn(format!(
                "PDF page has {} annotations; only the first {MAX_PDF_ANNOTATIONS_PER_PAGE} were considered",
                annots.len()
            ));
        }
        for annot_ref in annots.iter().take(MAX_PDF_ANNOTATIONS_PER_PAGE) {
            if self.node_counter >= MAX_PDF_PAGE_NODES {
                self.page.warn(format!(
                    "PDF page output reached the {MAX_PDF_PAGE_NODES}-node annotation limit; remaining annotations were omitted"
                ));
                break;
            }
            let Ok((_, annot_obj)) = self.document.dereference(annot_ref) else {
                continue;
            };
            let Ok(annot_dict) = annot_obj.as_dict() else {
                continue;
            };
            let subtype = annot_dict
                .get_deref(b"Subtype", self.document)
                .ok()
                .and_then(|o| o.as_name().ok())
                .unwrap_or_default();
            if subtype == b"Popup" {
                continue;
            }
            let flags = annot_dict
                .get(b"F")
                .ok()
                .and_then(|o| o.as_i64().ok())
                .unwrap_or(0);
            // Hidden (2) and NoView (32) keep an annotation off the screen.
            // Invisible (1) only applies to a type the reader cannot draw
            // (ISO 32000-1 12.5.3); an annotation with an appearance stream
            // is drawn from it whatever its type, as PDF viewers do.
            if flags & 2 != 0 || flags & 32 != 0 {
                continue;
            }
            let no_rotate = flags & 16 != 0;
            // PDF32000 8.11.3.3: an annotation's own /OC hides it with its
            // optional content group, like an XObject's.
            if !self.xobject_oc_visible(annot_dict) {
                continue;
            }
            let appearance_dict = annot_dict
                .get_deref(b"AP", self.document)
                .ok()
                .and_then(|object| object.as_dict().ok());
            let has_appearance = appearance_dict.is_some();
            let normal_ap = appearance_dict
                .and_then(|appearance| appearance.get_deref(b"N", self.document).ok());
            let stream = normal_ap.and_then(|normal_ap| match normal_ap {
                Object::Stream(stream) => Some(stream.clone()),
                Object::Dictionary(subdict) => {
                    // /AS picks the state to draw. Without one, a lone state
                    // is drawn and otherwise `Off`, as poppler does: the first
                    // entry, which this used to take, is as often `On`.
                    let as_state = annot_dict
                        .get_deref(b"AS", self.document)
                        .ok()
                        .and_then(|object| object.as_name().ok());
                    let state_obj = match as_state {
                        Some(key) => subdict.get_deref(key, self.document).ok(),
                        None if subdict.len() == 1 => subdict.iter().find_map(|(_, value)| {
                            self.document
                                .dereference(value)
                                .ok()
                                .map(|(_, value)| value)
                        }),
                        None => subdict.get_deref(b"Off", self.document).ok(),
                    };
                    match state_obj {
                        Some(Object::Stream(stream)) => Some(stream.clone()),
                        _ => None,
                    }
                }
                _ => None,
            });
            // A Link is drawn only from its own explicit normal appearance
            // (ISO 32000-1 12.5.5), through the same path as any other
            // annotation; its destination and action are never followed or
            // written out. One with no /AP at all may still fall back to a
            // synthesized border; one whose /AP has no usable /N draws
            // nothing.
            if subtype == b"Link" {
                self.record_link_annotation(annot_dict);
            }
            if subtype == b"Link" && stream.is_none() {
                if !has_appearance {
                    self.draw_link_annotation_border(annot_dict);
                }
                continue;
            }
            if let Some(stream) = stream {
                let rect = annot_dict
                    .get_deref(b"Rect", self.document)
                    .ok()
                    .and_then(|object| object.as_array().ok())
                    .map(|array| numbers(array, 4))
                    .unwrap_or_default();
                if rect.len() == 4 {
                    if no_rotate {
                        self.draw_unrotated_annotation_appearance(&stream, &rect)?;
                    } else {
                        self.draw_annotation_appearance(&stream, &rect, true)?;
                    }
                }
            } else if subtype == b"FreeText" {
                self.draw_freetext_annotation_fallback(annot_dict)?;
            } else if subtype == b"Widget" {
                self.draw_widget_text_fallback(annot_dict)?;
            } else if SYNTHESIZED_ANNOTATION_SUBTYPES.contains(&subtype) {
                if let Some((appearance, rect)) =
                    synthesized_annotation_appearance(self.document, subtype, annot_dict)
                {
                    self.draw_annotation_appearance(&appearance, &rect, false)?;
                }
            } else if !subtype.is_empty() && !matches!(subtype, b"Popup" | b"Redact") {
                self.page.warn(format!(
                    "PDF {} annotation has no appearance stream and was not drawn",
                    String::from_utf8_lossy(subtype)
                ));
            }
        }
        Ok(())
    }

    /// Draws a Link annotation's own fallback border when it has no
    /// appearance stream of its own. PDF32000 12.5.4 leaves this entirely to
    /// the reader's discretion; poppler draws one whenever the annotation
    /// declares both a positive border width and an explicit `/C` colour,
    /// which this mirrors -- narrowly, since the overwhelmingly common case
    /// is a Link with neither set at all (most real documents rely on the
    /// *absence* of a visible border here), and drawing one regardless would
    /// put a spurious box around ordinary hyperlinks everywhere.
    /// Records a Link annotation's URI action as a page link with its area
    /// on the page. The target is recorded as written: it is never followed
    /// or opened, and the SVG does not carry it.
    fn record_link_annotation(&mut self, annot_dict: &Dictionary) {
        let Some(action) = annot_dict
            .get_deref(b"A", self.document)
            .ok()
            .and_then(|object| object.as_dict().ok())
        else {
            return;
        };
        let is_uri = action
            .get_deref(b"S", self.document)
            .ok()
            .and_then(|object| object.as_name().ok())
            == Some(b"URI".as_slice());
        let uri = action
            .get_deref(b"URI", self.document)
            .ok()
            .and_then(|object| string_bytes(Some(object)));
        let (true, Some(uri)) = (is_uri, uri) else {
            return;
        };
        let href = String::from_utf8_lossy(uri).trim().to_owned();
        if href.is_empty() || self.page.links.len() >= MAX_PDF_ANNOTATIONS_PER_PAGE {
            return;
        }
        let rect = annotation_rect(annot_dict, self.document).map(|rect| {
            let corners = [
                transform_point(self.page_matrix, rect[0], rect[1]),
                transform_point(self.page_matrix, rect[2], rect[1]),
                transform_point(self.page_matrix, rect[0], rect[3]),
                transform_point(self.page_matrix, rect[2], rect[3]),
            ];
            let left = corners
                .iter()
                .map(|point| point.0)
                .fold(f64::INFINITY, f64::min);
            let right = corners
                .iter()
                .map(|point| point.0)
                .fold(f64::NEG_INFINITY, f64::max);
            let top = corners
                .iter()
                .map(|point| point.1)
                .fold(f64::INFINITY, f64::min);
            let bottom = corners
                .iter()
                .map(|point| point.1)
                .fold(f64::NEG_INFINITY, f64::max);
            [left, top, right - left, bottom - top]
        });
        self.page.links.push(Hyperlink {
            href,
            text: String::new(),
            source_id: format!("page:{}:annotation:link", self.page.number),
            rect,
        });
    }

    fn draw_link_annotation_border(&mut self, annot_dict: &Dictionary) {
        let Ok(rect) = annot_dict
            .get_deref(b"Rect", self.document)
            .and_then(Object::as_array)
        else {
            return;
        };
        let rect = numbers(rect, 4);
        if rect.len() != 4 {
            return;
        }
        let width = annot_dict
            .get_deref(b"BS", self.document)
            .and_then(Object::as_dict)
            .ok()
            .and_then(|bs| number(bs.get(b"W").ok()))
            .or_else(|| {
                annot_dict
                    .get_deref(b"Border", self.document)
                    .and_then(Object::as_array)
                    .ok()
                    .and_then(|border| numbers(border, 3).get(2).copied())
            });
        let Some(width) = width.filter(|width| *width > 0.0) else {
            return;
        };
        let Ok(color) = annot_dict
            .get_deref(b"C", self.document)
            .and_then(Object::as_array)
        else {
            return;
        };
        let components = numbers(color, usize::MAX);
        if components.is_empty() {
            return;
        }
        let color_space = match components.len() {
            1 => Object::Name(b"DeviceGray".to_vec()),
            4 => Object::Name(b"DeviceCMYK".to_vec()),
            _ => Object::Name(b"DeviceRGB".to_vec()),
        };
        let color = components_to_color(self.document, Some(&color_space), &components);
        let x = rect[0].min(rect[2]);
        let y = rect[1].min(rect[3]);
        let box_width = (rect[2] - rect[0]).abs();
        let box_height = (rect[3] - rect[1]).abs();
        // A border as thick as this leaves no room for the link inside it;
        // viewers do not show it.
        if width * 2.0 > box_width.min(box_height) {
            return;
        }
        self.node_counter += 1;
        self.page.nodes.push(Node::Path {
            id: format!("pdf-link-border-{}-{}", self.page.number, self.node_counter),
            d: rectangle_path(x, y, box_width, box_height),
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint: Paint::solid(color),
                width,
                line_cap: LineCap::Butt,
                line_join: LineJoin::Miter,
                miter_limit: 10.0,
                dash_array: Vec::new(),
                dash_offset: 0.0,
            },
            transform: self.page_matrix,
            clip_id: None,
            meta: SourceMeta {
                kind: "annotation-border".into(),
                source_id: format!("page:{}:annotation:link", self.page.number),
                ..SourceMeta::default()
            },
        });
    }

    fn draw_freetext_annotation_fallback(&mut self, annot_dict: &Dictionary) -> Result<()> {
        let Some(rect) = annotation_rect(annot_dict, self.document) else {
            return Ok(());
        };
        let Some(contents) = annot_dict
            .get_deref(b"Contents", self.document)
            .ok()
            .and_then(|object| string_bytes(Some(object)))
        else {
            return Ok(());
        };
        if contents.len() > MAX_PDF_FORM_VALUE_BYTES {
            self.page.warn(format!(
                "PDF FreeText annotation contents exceed {MAX_PDF_FORM_VALUE_BYTES} bytes and were omitted"
            ));
            return Ok(());
        }
        let appearance = annot_dict
            .get_deref(b"DA", self.document)
            .ok()
            .and_then(|object| string_bytes(Some(object)))
            .filter(|appearance| appearance.len() <= MAX_PDF_DEFAULT_APPEARANCE_BYTES)
            .unwrap_or_default();
        if annot_dict
            .get_deref(b"DA", self.document)
            .ok()
            .and_then(|object| string_bytes(Some(object)))
            .is_some_and(|appearance| appearance.len() > MAX_PDF_DEFAULT_APPEARANCE_BYTES)
        {
            self.page.warn(format!(
                "PDF FreeText DA exceeds {MAX_PDF_DEFAULT_APPEARANCE_BYTES} bytes; default text styling was used"
            ));
        }
        let quadding = integer(annot_dict.get(b"Q").ok()).unwrap_or(0);
        if let Some((box_appearance, box_rect)) =
            synthesized_annotation_appearance(self.document, b"FreeText", annot_dict)
        {
            self.draw_annotation_appearance(&box_appearance, &box_rect, false)?;
        }
        self.draw_variable_text_fallback(
            &rect,
            decode_pdf_annotation_text(contents),
            appearance,
            (quadding, FieldLayout::Lines),
            "freetext",
            "PDF FreeText annotation without a normal appearance was rendered from Contents/DA with approximate layout",
        )?;
        if annot_dict.get(b"RC").is_ok() {
            self.page
                .warn("PDF FreeText rich-text RC styling was not applied");
        }
        Ok(())
    }

    fn draw_widget_text_fallback(&mut self, annot_dict: &Dictionary) -> Result<()> {
        let mut current = Some(annot_dict);
        let mut visited_parents = HashSet::new();
        let mut field_type = None;
        let mut value = None;
        let mut value_array = None;
        let mut value_limit_exceeded = false;
        let mut value_name = None;
        let mut choice_options = None;
        let mut choice_options_seen = false;
        let mut appearance = None;
        let mut appearance_limit_exceeded = false;
        let mut flags = None;
        let mut quadding = None;
        let mut rich_text = false;
        let mut max_length = None;
        let mut selected_indices = None;
        let appearance_state = annot_dict
            .get_deref(b"AS", self.document)
            .ok()
            .and_then(|object| object.as_name().ok())
            .map(ToOwned::to_owned);
        for _ in 0..64 {
            let Some(dictionary) = current else {
                break;
            };
            if field_type.is_none() {
                field_type = dictionary
                    .get_deref(b"FT", self.document)
                    .ok()
                    .and_then(|object| object.as_name().ok())
                    .map(ToOwned::to_owned);
            }
            if value.is_none()
                && value_array.is_none()
                && let Ok(object) = dictionary.get_deref(b"V", self.document)
            {
                if let Some(bytes) = string_bytes(Some(object)) {
                    if bytes.len() <= MAX_PDF_FORM_VALUE_BYTES {
                        value = Some(bytes.to_vec());
                    } else {
                        value_limit_exceeded = true;
                    }
                } else if let Ok(array) = object.as_array() {
                    value_array = pdf_string_array(self.document, array);
                    value_limit_exceeded = value_array.is_none();
                } else if let Object::Stream(stream) = object {
                    match decoded_content(stream, MAX_PDF_FORM_VALUE_BYTES) {
                        Ok(bytes) => value = Some(bytes),
                        Err(_) => value_limit_exceeded = true,
                    }
                }
            }
            if value_name.is_none() {
                value_name = dictionary
                    .get_deref(b"V", self.document)
                    .ok()
                    .and_then(|object| object.as_name().ok())
                    .map(ToOwned::to_owned);
            }
            if appearance.is_none()
                && let Some(bytes) = dictionary
                    .get_deref(b"DA", self.document)
                    .ok()
                    .and_then(|object| string_bytes(Some(object)))
            {
                if bytes.len() <= MAX_PDF_DEFAULT_APPEARANCE_BYTES {
                    appearance = Some(bytes.to_vec());
                } else {
                    appearance_limit_exceeded = true;
                }
            }
            if flags.is_none() {
                flags = dictionary
                    .get_deref(b"Ff", self.document)
                    .ok()
                    .and_then(|object| integer(Some(object)));
            }
            if quadding.is_none() {
                quadding = dictionary
                    .get_deref(b"Q", self.document)
                    .ok()
                    .and_then(|object| integer(Some(object)));
            }
            if max_length.is_none() {
                max_length = dictionary
                    .get_deref(b"MaxLen", self.document)
                    .ok()
                    .and_then(|object| integer(Some(object)));
            }
            if selected_indices.is_none() {
                selected_indices = dictionary
                    .get_deref(b"I", self.document)
                    .ok()
                    .and_then(|object| object.as_array().ok())
                    .map(|array| {
                        array
                            .iter()
                            .take(MAX_PDF_CHOICE_OPTIONS)
                            .filter_map(|index| integer(Some(index)))
                            .filter_map(|index| usize::try_from(index).ok())
                            .collect::<Vec<_>>()
                    });
            }
            if !choice_options_seen && let Ok(object) = dictionary.get_deref(b"Opt", self.document)
            {
                choice_options_seen = true;
                choice_options = pdf_choice_options(self.document, object);
            }
            rich_text |= dictionary.get_deref(b"RV", self.document).is_ok();
            let Some(parent_id) = dictionary
                .get(b"Parent")
                .ok()
                .and_then(|object| object.as_reference().ok())
            else {
                break;
            };
            if !visited_parents.insert(parent_id) {
                break;
            }
            current = self.document.get_dictionary(parent_id).ok();
        }
        let Some(field_type) = field_type else {
            return Ok(());
        };
        if value_limit_exceeded
            && (field_type.as_slice() == b"Tx" || field_type.as_slice() == b"Ch")
        {
            self.page.warn(format!(
                "PDF form field value or selection list exceeds the {MAX_PDF_FORM_VALUE_BYTES}-byte budget and was omitted"
            ));
            return Ok(());
        }
        if field_type.as_slice() == b"Btn" {
            let flags = flags.unwrap_or(0);
            if flags & (1 << 16) != 0 {
                return Ok(());
            }
            let radio = flags & (1 << 15) != 0;
            let state = appearance_state
                .as_deref()
                .or_else(|| (!radio).then_some(value_name.as_deref()).flatten());
            return self.draw_button_widget_fallback(annot_dict, radio, state);
        }
        if field_type.as_slice() == b"Ch" {
            let values = value_array
                .or_else(|| value.map(|value| vec![value]))
                .unwrap_or_default();
            self.draw_widget_box(annot_dict)?;
            let combo = flags.is_some_and(|flags| flags & (1 << 17) != 0);
            if !combo
                && let Some(options) = choice_options
                    .as_deref()
                    .filter(|options| !options.is_empty())
            {
                let (appearance, _) = bounded_form_appearance(appearance, self.document);
                let selected = selected_choice_options(options, &values, selected_indices);
                return self.draw_list_box_fallback(annot_dict, options, &selected, &appearance);
            }
            if values.is_empty() {
                return Ok(());
            }
            let mut text = String::new();
            for (index, selected) in values.iter().enumerate() {
                if index > 0 {
                    text.push('\n');
                }
                let display = choice_options
                    .as_deref()
                    .and_then(|options| {
                        selected_choice_options(
                            options,
                            std::slice::from_ref(selected),
                            selected_indices.clone(),
                        )
                        .first()
                        .map(|index| options[*index].display_value.as_slice())
                    })
                    .unwrap_or(selected);
                text.push_str(&decode_pdf_annotation_text(display));
                if text.len() > MAX_PDF_CHOICE_TEXT_BYTES {
                    self.page.warn(format!(
                        "PDF choice Widget selected text exceeds {MAX_PDF_CHOICE_TEXT_BYTES} bytes and was omitted"
                    ));
                    return Ok(());
                }
            }
            let (appearance, form_appearance_over_limit) =
                bounded_form_appearance(appearance, self.document);
            if appearance_limit_exceeded || form_appearance_over_limit {
                self.page.warn(format!(
                    "PDF choice Widget DA exceeds {MAX_PDF_DEFAULT_APPEARANCE_BYTES} bytes; default text styling was used"
                ));
            }
            let Some(rect) = annotation_rect(annot_dict, self.document) else {
                return Ok(());
            };
            let result = self.draw_variable_text_fallback(
                &rect,
                text,
                &appearance,
                (
 quadding.unwrap_or(0),
 if combo { FieldLayout::SingleLine } else { FieldLayout::Lines },
),
                "widget-choice",
                "PDF choice Widget without a normal appearance was rendered from V/Opt/DA with approximate layout",
            );
            if choice_options_seen && choice_options.is_none() {
                self.page
                    .warn("PDF choice Widget Opt entries were invalid or over the resource limit");
            }
            return result;
        }
        if field_type.as_slice() != b"Tx" {
            return Ok(());
        }
        self.draw_widget_box(annot_dict)?;
        let Some(value) = value else {
            return Ok(());
        };
        let password = flags.is_some_and(|flags| flags & (1 << 13) != 0);
        rich_text |= flags.is_some_and(|flags| flags & (1 << 25) != 0);
        let mut text = decode_pdf_annotation_text(&value);
        if password {
            let masked_length = text.chars().count().min(100_000);
            text = "•".repeat(masked_length);
            self.page
                .warn("PDF password Widget value was masked in the preview");
        }
        let (appearance, form_appearance_over_limit) =
            bounded_form_appearance(appearance, self.document);
        if appearance_limit_exceeded || form_appearance_over_limit {
            self.page.warn(format!(
                "PDF text Widget DA exceeds {MAX_PDF_DEFAULT_APPEARANCE_BYTES} bytes; default text styling was used"
            ));
        }
        let Some(rect) = annotation_rect(annot_dict, self.document) else {
            return Ok(());
        };
        let flags = flags.unwrap_or(0);
        let layout = if flags & (1 << 12) != 0 {
            FieldLayout::Lines
        } else {
            match max_length.and_then(|length| usize::try_from(length).ok()) {
                Some(cells) if flags & (1 << 24) != 0 && (1..=1_000).contains(&cells) => {
                    FieldLayout::Comb(cells)
                }
                _ => FieldLayout::SingleLine,
            }
        };
        let result = self.draw_variable_text_fallback(
            &rect,
            text,
            &appearance,
            (quadding.unwrap_or(0), layout),
            "widget-text",
            "PDF text Widget without a normal appearance was rendered from V/DA with approximate layout",
        );
        if rich_text {
            self.page
                .warn("PDF rich-text Widget RV styling was not applied");
        }
        result
    }

    fn draw_button_widget_fallback(
        &mut self,
        annotation: &Dictionary,
        radio: bool,
        state: Option<&[u8]>,
    ) -> Result<()> {
        if self.node_counter >= MAX_PDF_PAGE_NODES {
            return Ok(());
        }
        let Some(rect) = annotation_rect(annotation, self.document) else {
            return Ok(());
        };
        let left = rect[0].min(rect[2]);
        let right = rect[0].max(rect[2]);
        let bottom = rect[1].min(rect[3]);
        let top = rect[1].max(rect[3]);
        let width = right - left;
        let height = top - bottom;
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        let selected = state.is_some_and(|state| !state.eq_ignore_ascii_case(b"Off"));
        let border = if radio {
            let radius = width.min(height) * 0.5;
            let center_x = (left + right) * 0.5;
            let center_y = (bottom + top) * 0.5;
            format!(
                "M {:.3} {:.3} a{radius:.3} {radius:.3} 0 1 0 {:.3} 0 a{radius:.3} {radius:.3} 0 1 0 -{:.3} 0 Z",
                center_x - radius,
                center_y,
                radius * 2.0,
                radius * 2.0,
            )
        } else {
            rectangle_path(left, bottom, width, height)
        };
        self.node_counter += 1;
        self.page.nodes.push(Node::Path {
            id: format!(
                "pdf-widget-border-{}-{}",
                self.page.number, self.node_counter
            ),
            d: border,
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint: Paint::solid("#334155"),
                width: 1.0,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            transform: self.page_matrix,
            clip_id: None,
            meta: SourceMeta {
                kind: "annotation-widget-button".into(),
                source_id: format!("page:{}:annotation:widget-button", self.page.number),
                ..SourceMeta::default()
            },
        });
        if selected {
            if self.node_counter >= MAX_PDF_PAGE_NODES {
                self.page.warn(format!(
                    "PDF page output reached the {MAX_PDF_PAGE_NODES}-node annotation limit; widget state mark was omitted"
                ));
                return Ok(());
            }
            let mark = if radio {
                let radius = width.min(height) * 0.23;
                let center_x = (left + right) * 0.5;
                let center_y = (bottom + top) * 0.5;
                format!(
                    "M {:.3} {:.3} a{radius:.3} {radius:.3} 0 1 0 {:.3} 0 a{radius:.3} {radius:.3} 0 1 0 -{:.3} 0 Z",
                    center_x - radius,
                    center_y,
                    radius * 2.0,
                    radius * 2.0,
                )
            } else {
                format!(
                    "M {:.3} {:.3} L {:.3} {:.3} L {:.3} {:.3}",
                    left + width * 0.2,
                    bottom + height * 0.52,
                    left + width * 0.43,
                    bottom + height * 0.25,
                    left + width * 0.82,
                    bottom + height * 0.78,
                )
            };
            self.node_counter += 1;
            self.page.nodes.push(Node::Path {
                id: format!("pdf-widget-mark-{}-{}", self.page.number, self.node_counter),
                d: mark,
                fill_rule: "nonzero".into(),
                fill: if radio {
                    Paint::solid("#334155")
                } else {
                    Paint::None
                },
                stroke: if radio {
                    Stroke::default()
                } else {
                    Stroke {
                        paint: Paint::solid("#334155"),
                        width: width.min(height).mul_add(0.04, 0.8),
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Default::default()
                    }
                },
                transform: self.page_matrix,
                clip_id: None,
                meta: SourceMeta {
                    kind: "annotation-widget-button-mark".into(),
                    source_id: format!("page:{}:annotation:widget-button", self.page.number),
                    ..Default::default()
                },
            });
        }
        self.page.warn(
            "PDF button Widget without a normal appearance was rendered as a simple checkbox/radio marker",
        );
        Ok(())
    }

    fn draw_variable_text_fallback(
        &mut self,
        rect: &[f64],
        mut text: String,
        appearance: &[u8],
        (quadding, layout): (i64, FieldLayout),
        kind: &str,
        warning: &str,
    ) -> Result<()> {
        const MAX_FREETEXT_CHARS: usize = 100_000;
        const MAX_FREETEXT_LINES: usize = 2_048;
        let left = rect[0].min(rect[2]);
        let right = rect[0].max(rect[2]);
        let bottom = rect[1].min(rect[3]);
        let top = rect[1].max(rect[3]);
        let width = right - left;
        let height = top - bottom;
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        let char_count = text.chars().count();
        if char_count > MAX_FREETEXT_CHARS {
            text = text.chars().take(MAX_FREETEXT_CHARS).collect();
        }
        let default_size = (height * 0.6).clamp(6.0, 18.0);
        let (font_family, font_size, fill, anchor) =
            free_text_appearance_style(appearance, quadding, default_size);
        // Text on one line stands in the middle of the field's height.
        let middle = (bottom + top) * 0.5 - font_size * 0.35;
        match layout {
            FieldLayout::Lines => {}
            FieldLayout::Comb(cells) => {
                let cell = width / cells as f64;
                for (index, character) in text.chars().take(cells).enumerate() {
                    if self.node_counter >= MAX_PDF_PAGE_NODES {
                        break;
                    }
                    if character.is_control() || character.is_whitespace() {
                        continue;
                    }
                    self.push_field_text(
                        character.to_string(),
                        (&font_family, font_size, &fill, TextAnchor::Middle),
                        [left + cell * (index as f64 + 0.5), middle],
                        None,
                        kind,
                    );
                }
                self.page.warn(warning.to_owned());
                return Ok(());
            }
            FieldLayout::SingleLine => {
                let line = text
                    .chars()
                    .filter(|character| !matches!(character, '\r'))
                    .map(|character| {
                        if character.is_control() {
                            ' '
                        } else {
                            character
                        }
                    })
                    .collect::<String>();
                if line.trim().is_empty() || self.node_counter >= MAX_PDF_PAGE_NODES {
                    return Ok(());
                }
                let (inset, x) = match anchor {
                    TextAnchor::Start => (2.0, left + 2.0),
                    TextAnchor::Middle => (0.0, (left + right) * 0.5),
                    TextAnchor::End => (2.0, right - 2.0),
                };
                // Wide characters take a whole em, the others about half.
                let estimated = line
                    .chars()
                    .map(|character| if character < '\u{1100}' { 0.6 } else { 1.0 })
                    .sum::<f64>()
                    * font_size;
                let clip = (estimated + inset > width)
                    .then(|| self.clip_to_rectangle(left, bottom, width, height));
                self.push_field_text(
                    line,
                    (&font_family, font_size, &fill, anchor),
                    [x, middle],
                    clip,
                    kind,
                );
                self.page.warn(warning.to_owned());
                return Ok(());
            }
        }
        let inner_width = (width - 8.0).max(1.0);
        let max_chars = (inner_width / (font_size * 0.55).max(1.0))
            .floor()
            .clamp(1.0, 512.0) as usize;
        let geometry_lines = ((height - 4.0).max(font_size) / (font_size * 1.2).max(1.0))
            .floor()
            .clamp(1.0, MAX_FREETEXT_LINES as f64) as usize;
        let remaining_nodes = MAX_PDF_PAGE_NODES.saturating_sub(self.node_counter);
        let max_lines = geometry_lines.min(remaining_nodes);
        if max_lines == 0 {
            self.page.warn(format!(
                "PDF page output reached the {MAX_PDF_PAGE_NODES}-node annotation limit; annotation text was omitted"
            ));
            return Ok(());
        }
        let (lines, was_truncated) = wrap_free_text_annotation(&text, max_chars, max_lines);
        if lines.is_empty() {
            return Ok(());
        }
        let x = match anchor {
            TextAnchor::Start => left + 4.0,
            TextAnchor::Middle => (left + right) / 2.0,
            TextAnchor::End => right - 4.0,
        };
        for (index, line) in lines.iter().enumerate() {
            let baseline = top - 2.0 - font_size - index as f64 * font_size * 1.2;
            self.push_field_text(
                line.clone(),
                (&font_family, font_size, &fill, anchor),
                [x, baseline],
                None,
                kind,
            );
        }
        self.page.warn(warning.to_owned());
        if was_truncated || char_count > MAX_FREETEXT_CHARS {
            self.page
                .warn("PDF annotation text was truncated to fit safety limits or its rectangle");
        }
        Ok(())
    }

    /// Places one piece of field text with its baseline at `position`, in PDF
    /// user space.
    fn push_field_text(
        &mut self,
        text: String,
        (font_family, font_size, fill, anchor): (&str, f64, &Paint, TextAnchor),
        position: [f64; 2],
        clip_id: Option<String>,
        kind: &str,
    ) {
        self.node_counter += 1;
        self.page.nodes.push(Node::Text {
            id: format!("pdf-freetext-{}-{}", self.page.number, self.node_counter),
            x: 0.0,
            y: 0.0,
            runs: vec![TextRun {
                text,
                font_family: font_family.to_owned(),
                font_size,
                fill: fill.clone(),
                ..TextRun::default()
            }],
            anchor,
            // SVG text runs downwards, PDF user space upwards: place the
            // baseline in PDF space and flip the glyphs back upright, as
            // ordinary page text does.
            transform: compose(
                self.page_matrix,
                [1.0, 0.0, 0.0, -1.0, position[0], position[1]],
            ),
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id,
            meta: SourceMeta {
                kind: format!("annotation-{kind}"),
                source_id: format!("page:{}:annotation:{kind}", self.page.number),
                ..SourceMeta::default()
            },
        });
    }

    fn clip_to_rectangle(&mut self, x: f64, y: f64, width: f64, height: f64) -> String {
        self.clip_counter += 1;
        let id = format!("pdf-clip-{}-{}", self.page.number, self.clip_counter);
        self.page.clips.push(crate::ir::ClipPath {
            id: id.clone(),
            d: rectangle_path(x, y, width, height),
            transform: self.page_matrix,
            fill_rule: "nonzero".into(),
            parent_id: None,
            additional_paths: Vec::new(),
        });
        id
    }

    /// The background and border a field without an appearance asks for in
    /// its appearance characteristics (ISO 32000-1 12.5.6.19).
    fn draw_widget_box(&mut self, annotation: &Dictionary) -> Result<()> {
        if let Some((appearance, rect)) = widget_box_appearance(annotation, self.document) {
            self.draw_annotation_appearance(&appearance, &rect, false)?;
        }
        Ok(())
    }

    /// A list box shows every option that fits, the selected ones marked.
    fn draw_list_box_fallback(
        &mut self,
        annotation: &Dictionary,
        options: &[PdfChoiceOption],
        selected: &[usize],
        appearance: &[u8],
    ) -> Result<()> {
        let Some(rect) = annotation_rect(annotation, self.document) else {
            return Ok(());
        };
        let (left, right) = (rect[0].min(rect[2]), rect[0].max(rect[2]));
        let (bottom, top) = (rect[1].min(rect[3]), rect[1].max(rect[3]));
        if right - left <= 2.0 || top - bottom <= 2.0 {
            return Ok(());
        }
        let (font_family, font_size, fill, _) = free_text_appearance_style(appearance, 0, 12.0);
        let line_height = font_size * 1.2;
        let first = annotation
            .get_deref(b"TI", self.document)
            .ok()
            .and_then(|object| integer(Some(object)))
            .and_then(|index| usize::try_from(index).ok())
            .filter(|index| *index < options.len())
            .unwrap_or(0);
        let clip = self.clip_to_rectangle(
            left + 1.0,
            bottom + 1.0,
            right - left - 2.0,
            top - bottom - 2.0,
        );
        let mut line_top = top - 1.0;
        for (index, option) in options.iter().enumerate().skip(first) {
            if line_top <= bottom + 1.0 || self.node_counter + 2 > MAX_PDF_PAGE_NODES {
                break;
            }
            if selected.contains(&index) {
                self.node_counter += 1;
                self.page.nodes.push(Node::Path {
                    id: format!(
                        "pdf-widget-selection-{}-{}",
                        self.page.number, self.node_counter
                    ),
                    d: rectangle_path(
                        left + 1.0,
                        line_top - line_height,
                        right - left - 2.0,
                        line_height,
                    ),
                    fill_rule: "nonzero".into(),
                    fill: Paint::solid("#B3D1EA"),
                    stroke: Stroke::default(),
                    transform: self.page_matrix,
                    clip_id: Some(clip.clone()),
                    meta: SourceMeta {
                        kind: "annotation-widget-choice".into(),
                        source_id: format!("page:{}:annotation:widget-choice", self.page.number),
                        ..SourceMeta::default()
                    },
                });
            }
            let text = decode_pdf_annotation_text(&option.display_value);
            if !text.trim().is_empty() {
                self.push_field_text(
                    text,
                    (&font_family, font_size, &fill, TextAnchor::Start),
                    [left + 2.0, line_top - font_size * 0.95],
                    Some(clip.clone()),
                    "widget-choice",
                );
            }
            line_top -= line_height;
        }
        self.page.warn(
            "PDF choice Widget without a normal appearance was rendered from V/Opt/DA with approximate layout",
        );
        Ok(())
    }

    /// Draws an annotation whose NoRotate flag is set: on a rotated page it
    /// stays upright on screen, turned about the upper-left corner of its
    /// rectangle, which stays where it is (ISO 32000-1 12.5.3).
    fn draw_unrotated_annotation_appearance(
        &mut self,
        stream: &Stream,
        rect: &[f64],
    ) -> Result<()> {
        let [a, b, ..] = self.page_matrix;
        let degrees: f64 = if a.abs() >= b.abs() {
            if a > 0.0 { 0.0 } else { 180.0 }
        } else if b > 0.0 {
            90.0
        } else {
            270.0
        };
        if degrees == 0.0 {
            return self.draw_annotation_appearance(stream, rect, true);
        }
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (sin, cos) = (sin.round(), cos.round());
        let (x, y) = (rect[0].min(rect[2]), rect[1].max(rect[3]));
        // Turn about (x, y) by the page's own rotation, against the way the
        // page turns: translate(x, y) . rotate . translate(-x, -y).
        let turn = [
            cos,
            sin,
            -sin,
            cos,
            x - cos * x + sin * y,
            y - sin * x - cos * y,
        ];
        let previous_page_matrix = self.page_matrix;
        self.page_matrix = compose(self.page_matrix, turn);
        let result = self.draw_annotation_appearance(stream, rect, true);
        self.page_matrix = previous_page_matrix;
        result
    }

    /// Draws an appearance into `rect`. One from the file is `clipped` to its
    /// box; one made here may reach out of it, as an arrow head does.
    fn draw_annotation_appearance(
        &mut self,
        stream: &Stream,
        rect: &[f64],
        clipped: bool,
    ) -> Result<()> {
        let bbox = stream
            .dict
            .get(b"BBox")
            .and_then(Object::as_array)
            .ok()
            .map(|arr| numbers(arr, 4))
            .unwrap_or_default();
        let form_matrix = stream
            .dict
            .get(b"Matrix")
            .and_then(Object::as_array)
            .ok()
            .and_then(|matrix| matrix_operands(matrix))
            .unwrap_or(IDENTITY);
        // A form with an empty bounding box shows nothing (its content is
        // clipped to the box); poppler and pdf.js draw nothing for it.
        if bbox.len() == 4 && ((bbox[2] - bbox[0]).abs() < 1e-9 || (bbox[3] - bbox[1]).abs() < 1e-9)
        {
            return Ok(());
        }
        let map_matrix = if bbox.len() == 4 {
            // PDF32000 12.5.5: BBox is mapped to Rect only after first
            // applying the appearance's own Matrix to its four corners --
            // and since Matrix can rotate or skew, the transformed box is
            // whatever axis-aligned box encloses those four transformed
            // points, not just two of them. Mapping Rect from the raw,
            // un-transformed BBox values instead left any translation in
            // Matrix uncancelled, offsetting the whole appearance instead
            // of drawing it inside Rect.
            let corners = [
                (bbox[0], bbox[1]),
                (bbox[2], bbox[1]),
                (bbox[2], bbox[3]),
                (bbox[0], bbox[3]),
            ]
            .map(|(x, y)| transform_point(form_matrix, x, y));
            let txmin = corners
                .iter()
                .map(|point| point.0)
                .fold(f64::INFINITY, f64::min);
            let txmax = corners
                .iter()
                .map(|point| point.0)
                .fold(f64::NEG_INFINITY, f64::max);
            let tymin = corners
                .iter()
                .map(|point| point.1)
                .fold(f64::INFINITY, f64::min);
            let tymax = corners
                .iter()
                .map(|point| point.1)
                .fold(f64::NEG_INFINITY, f64::max);
            let bw = txmax - txmin;
            let bh = tymax - tymin;
            let rw = (rect[2] - rect[0]).abs();
            let rh = (rect[3] - rect[1]).abs();
            let sx = if bw > 1e-6 { rw / bw } else { 1.0 };
            let sy = if bh > 1e-6 { rh / bh } else { 1.0 };
            let tx = rect[0].min(rect[2]) - sx * txmin;
            let ty = rect[1].min(rect[3]) - sy * tymin;
            [sx, 0.0, 0.0, sy, tx, ty]
        } else {
            [1.0, 0.0, 0.0, 1.0, rect[0], rect[1]]
        };

        let previous_state = self.state.clone();
        let previous_content_base_ctm = self.content_base_ctm;
        self.state = GraphicsState::default();
        self.state.ctm = compose(map_matrix, form_matrix);
        self.content_base_ctm = self.state.ctm;
        if clipped {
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
        let content = match decoded_content(stream, self.content_limit) {
            Ok(content) => content,
            Err(error) => {
                self.page.warn(format!(
                    "PDF annotation appearance could not be decoded and was skipped: {error}"
                ));
                Vec::new()
            }
        };
        // The page may have left states saved, and the appearance may leave
        // some of its own.
        self.stack.clear();
        self.unsaved_states = 0;
        self.path.clear();
        self.pending_clip_rule = None;
        let interpret_result = self.interpret_content(&content, 0);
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
        self.state = previous_state;
        interpret_result?;
        Ok(())
    }
}
