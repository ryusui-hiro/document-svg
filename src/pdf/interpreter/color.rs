//! Colour operators: resolving colour spaces for `cs` and `CS`, setting the
//! current colour with `sc`, `scn`, `SC` and `SCN`, and turning a pattern
//! into a paint (axial and radial gradients, function-based and mesh
//! shadings, tiling patterns) with the clip some of those paints need.

use crate::pdf::content::decoded_content;
use std::rc::Rc;

use lopdf::{Dictionary, Object};

use crate::ir::{
    GradientStop, IDENTITY, LinearGradient, Matrix, Node, Page, Paint, RadialGradient, SourceMeta,
    compose,
};
use crate::pdf::color::{
    components_to_color, components_to_rgb, default_rgb_components, pdf_color_space_is_pattern,
    rgb_to_bytes,
};
use crate::pdf::font::build_resource_font_decoders;
use crate::pdf::function::FunctionCache;
use crate::pdf::shading::{
    apply_gradient_extension_with_background, build_function_shading_cell_nodes,
    build_mesh_triangle_nodes, gradient_colors, mesh_budget_warning, parse_mesh_shading_triangles,
    transformed_axial_axis,
};
use crate::pdf::{
    GraphicsState, Interpreter, NESTED_CONTENT_COST, PathBuilder, PatternClip, TextState,
    inverse_matrix, matrix_maximum_scale, matrix_operands, number, numbers, origin_tile_pattern,
    pattern_tile_margin, rebase_pattern_paint, rectangle_path,
};

impl Interpreter<'_, '_> {
    pub(in crate::pdf) fn resolve_color_space_name(&self, name: &[u8]) -> Object {
        match name {
            b"DeviceGray" | b"G" | b"DeviceRGB" | b"RGB" | b"DeviceCMYK" | b"CMYK" | b"Pattern" => {
                Object::Name(name.to_vec())
            }
            _ => self
                .lookup_named_resource(b"ColorSpace", name)
                .unwrap_or_else(|| Object::Name(name.to_vec())),
        }
    }

    pub(in crate::pdf) fn resolve_color_space_object(&self, object: &Object) -> Object {
        let resolved = self
            .document
            .dereference(object)
            .ok()
            .map(|(_, value)| value)
            .unwrap_or(object);
        if let Object::Name(name) = resolved {
            self.resolve_color_space_name(name)
        } else {
            resolved.clone()
        }
    }

    pub(in crate::pdf) fn set_current_color(&mut self, stroke: bool, operands: &[Object]) {
        let color_space = if stroke {
            self.state.stroke_color_space.clone()
        } else {
            self.state.fill_color_space.clone()
        };
        if pdf_color_space_is_pattern(self.document, &color_space) {
            let Some(pattern_name) = operands.iter().rev().find_map(|value| value.as_name().ok())
            else {
                self.page
                    .warn("PDF Pattern color selection has no pattern name");
                return;
            };
            let opacity = if stroke {
                self.state.stroke_alpha
            } else {
                self.state.fill_alpha
            };
            let Some((paint, pattern_clip)) =
                self.pattern_paint(pattern_name, &color_space, operands, opacity)
            else {
                return;
            };
            if stroke {
                self.state.stroke = paint;
                self.state.stroke_pattern_clip = pattern_clip;
            } else {
                self.state.fill = paint;
                self.state.fill_pattern_clip = pattern_clip;
            }
            return;
        }
        let components = numbers(operands, usize::MAX);
        let opacity = if stroke {
            self.state.stroke_alpha
        } else {
            self.state.fill_alpha
        };
        let paint = Paint::Solid {
            color: components_to_color(self.document, Some(&color_space), &components),
            opacity,
        };
        if stroke {
            self.state.stroke = paint;
            self.state.stroke_pattern_clip = None;
        } else {
            self.state.fill = paint;
            self.state.fill_pattern_clip = None;
        }
    }

    pub(in crate::pdf) fn rebase_pattern_paint(
        &mut self,
        paint: &Paint,
        previous: Matrix,
        next: Matrix,
    ) -> Paint {
        rebase_pattern_paint(&mut self.page.patterns, paint, previous, next)
    }

    fn pattern_paint(
        &mut self,
        pattern_name: &[u8],
        pattern_color_space: &Object,
        operands: &[Object],
        opacity: f64,
    ) -> Option<(Paint, Option<PatternClip>)> {
        let Some(pattern) = self.lookup_named_resource(b"Pattern", pattern_name) else {
            self.page.warn(format!(
                "PDF pattern {} was not found",
                String::from_utf8_lossy(pattern_name)
            ));
            return None;
        };
        let pattern_dictionary = match &pattern {
            Object::Dictionary(dictionary) => dictionary,
            Object::Stream(stream) => &stream.dict,
            _ => {
                self.page.warn("PDF Pattern resource is not a dictionary");
                return None;
            }
        };
        let pattern_type = pattern_dictionary
            .get(b"PatternType")
            .and_then(Object::as_i64)
            .unwrap_or(0);
        if pattern_type == 1 {
            return self.tiling_pattern_paint(pattern_name, pattern_color_space, operands, opacity);
        }
        if pattern_type != 2 {
            self.page.warn(format!(
                "PDF pattern {} has unsupported PatternType {pattern_type}",
                String::from_utf8_lossy(pattern_name)
            ));
            return None;
        }
        let shading_object = pattern_dictionary.get(b"Shading").ok()?;
        let (_, shading_object) = self.document.dereference(shading_object).ok()?;
        let shading_dictionary = match shading_object {
            Object::Dictionary(dictionary) => dictionary,
            Object::Stream(stream) => &stream.dict,
            _ => {
                self.page
                    .warn("PDF shading pattern has no shading dictionary");
                return None;
            }
        };
        let shading_type = shading_dictionary
            .get(b"ShadingType")
            .and_then(Object::as_i64)
            .unwrap_or(0);
        if shading_type == 1 {
            return self.function_shading_pattern_paint(
                pattern_name,
                pattern_dictionary,
                shading_dictionary,
                opacity,
            );
        }
        if matches!(shading_type, 4..=7) {
            return self.mesh_shading_pattern_paint(
                pattern_name,
                pattern_dictionary,
                shading_object,
                shading_dictionary,
                shading_type,
                opacity,
            );
        }
        if !matches!(shading_type, 2 | 3) {
            self.page.warn(format!(
                "PDF shading PatternType 2 uses unsupported shading type {shading_type}"
            ));
            return None;
        }
        let coordinates = shading_dictionary
            .get(b"Coords")
            .and_then(Object::as_array)
            .ok()
            .map(|values| numbers(values, 6))
            .unwrap_or_default();
        let required = if shading_type == 2 { 4 } else { 6 };
        if coordinates.len() != required {
            self.page
                .warn("PDF shading PatternType 2 has invalid /Coords");
            return None;
        }
        let function = shading_dictionary.get(b"Function").ok()?;
        let domain = shading_dictionary
            .get(b"Domain")
            .and_then(Object::as_array)
            .ok()
            .map(|values| numbers(values, 2))
            .filter(|values| values.len() == 2)
            .unwrap_or_else(|| vec![0.0, 1.0]);
        let color_space = shading_dictionary.get(b"ColorSpace").ok();
        let extend = shading_dictionary
            .get(b"Extend")
            .and_then(Object::as_array)
            .ok()
            .map(|values| {
                [
                    values
                        .first()
                        .and_then(|value| value.as_bool().ok())
                        .unwrap_or(false),
                    values
                        .get(1)
                        .and_then(|value| value.as_bool().ok())
                        .unwrap_or(false),
                ]
            })
            .unwrap_or([false, false]);
        let opacity = opacity.clamp(0.0, 1.0);
        let background_components = shading_dictionary
            .get(b"Background")
            .and_then(Object::as_array)
            .ok()
            .map(|values| numbers(values, usize::MAX));
        let background_rgb = background_components
            .as_ref()
            .and_then(|components| components_to_rgb(self.document, color_space, components, 0));
        let background = background_components
            .as_ref()
            .map(|values| components_to_color(self.document, color_space, values));
        let layered_opacity = if background_rgb.is_some() {
            opacity * (2.0 - opacity)
        } else {
            opacity
        };
        let mut functions = FunctionCache::new(self.document);
        let colors = gradient_colors(|offset| {
            let input = domain[0] + (domain[1] - domain[0]) * offset;
            let components = functions.evaluate(function, &[input])?;
            Some(if let Some(background_rgb) = background_rgb {
                let source = components_to_rgb(self.document, color_space, &components, 0)
                    .unwrap_or_else(|| default_rgb_components(&components));
                let denominator = (2.0 - opacity).max(1e-12);
                let layered = std::array::from_fn(|channel| {
                    (source[channel] + (1.0 - opacity) * background_rgb[channel]) / denominator
                });
                let [red, green, blue] = rgb_to_bytes(layered);
                format!("#{red:02X}{green:02X}{blue:02X}")
            } else {
                components_to_color(self.document, color_space, &components)
            })
        });
        let Some(colors) = colors else {
            self.page
                .warn("PDF shading pattern uses an unsupported function");
            return None;
        };
        let mut stops = colors
            .into_iter()
            .map(|(offset, color)| GradientStop {
                offset,
                color,
                opacity: layered_opacity,
            })
            .collect::<Vec<_>>();
        apply_gradient_extension_with_background(
            &mut stops,
            extend,
            background.as_deref(),
            opacity,
        );
        let pattern_matrix = pattern_dictionary
            .get(b"Matrix")
            .and_then(Object::as_array)
            .ok()
            .and_then(|values| matrix_operands(values))
            .unwrap_or(IDENTITY);
        let pattern_matrix = inverse_matrix(self.state.ctm)
            .map(|inverse| compose(inverse, compose(self.content_base_ctm, pattern_matrix)))
            .unwrap_or(pattern_matrix);
        let pattern_clip = shading_dictionary
            .get(b"BBox")
            .and_then(Object::as_array)
            .ok()
            .map(|values| numbers(values, 4))
            .filter(|values| values.len() == 4)
            .map(|bbox| PatternClip {
                bbox: [bbox[0], bbox[1], bbox[2], bbox[3]],
                matrix: pattern_matrix,
            });
        if shading_type == 2 {
            let (x1, y1, x2, y2) = transformed_axial_axis(
                pattern_matrix,
                coordinates[0],
                coordinates[1],
                coordinates[2],
                coordinates[3],
            )?;
            return Some((
                Paint::LinearGradient(Box::new(LinearGradient {
                    x1,
                    y1,
                    x2,
                    y2,
                    stops,
                })),
                pattern_clip,
            ));
        }
        let mut first_radius = coordinates[2].max(0.0);
        let mut second_radius = coordinates[5].max(0.0);
        let mut first_x = coordinates[0];
        let mut first_y = coordinates[1];
        let mut second_x = coordinates[3];
        let mut second_y = coordinates[4];
        let center_distance = (second_x - first_x).hypot(second_y - first_y);
        if center_distance + first_radius.min(second_radius)
            > first_radius.max(second_radius) + 1e-9
        {
            self.page
                .warn("PDF noncontained radial shading pattern requires field tessellation");
            return None;
        }
        if first_radius > second_radius {
            std::mem::swap(&mut first_radius, &mut second_radius);
            std::mem::swap(&mut first_x, &mut second_x);
            std::mem::swap(&mut first_y, &mut second_y);
            for stop in &mut stops {
                stop.offset = 1.0 - stop.offset;
            }
            stops.reverse();
        }
        Some((
            Paint::RadialGradient(Box::new(RadialGradient {
                fx: first_x,
                fy: first_y,
                fr: first_radius,
                cx: second_x,
                cy: second_y,
                radius: second_radius.max(1e-9),
                transform: pattern_matrix,
                stops,
            })),
            pattern_clip,
        ))
    }

    /// Paints a PDF shading pattern (`PatternType 2`) whose `ShadingType` is
    /// 1 (function-based) -- a case with no SVG gradient equivalent, unlike
    /// the axial/radial types above. The tessellated cells (same
    /// tessellation as the `sh` operator uses) are captured into a
    /// [`TilingPatternDefinition`] sized to the shading's own `/Domain`,
    /// which becomes an SVG `<pattern>` any path can reference as a fill.
    fn function_shading_pattern_paint(
        &mut self,
        pattern_name: &[u8],
        pattern_dictionary: &Dictionary,
        shading_dictionary: &Dictionary,
        opacity: f64,
    ) -> Option<(Paint, Option<PatternClip>)> {
        let function = shading_dictionary.get(b"Function").ok()?;
        let domain = shading_dictionary
            .get(b"Domain")
            .and_then(Object::as_array)
            .ok()
            .map(|values| numbers(values, 4))
            .filter(|values| values.len() == 4)
            .unwrap_or_else(|| vec![0.0, 1.0, 0.0, 1.0]);
        let color_space = shading_dictionary.get(b"ColorSpace").ok();
        let pattern_matrix = pattern_dictionary
            .get(b"Matrix")
            .and_then(Object::as_array)
            .ok()
            .and_then(|values| matrix_operands(values))
            .unwrap_or(IDENTITY);
        let pattern_matrix = inverse_matrix(self.state.ctm)
            .map(|inverse| compose(inverse, compose(self.content_base_ctm, pattern_matrix)))
            .unwrap_or(pattern_matrix);
        let transform_key = pattern_matrix
            .iter()
            .map(|value| format!("{:x}", value.to_bits()))
            .collect::<Vec<_>>()
            .join("-");
        let id = format!(
            "pdf-shading-pattern-{}-{transform_key}",
            pattern_name
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let opacity = opacity.clamp(0.0, 1.0);
        // A tessellated pattern's tile only ever covers the shading's own
        // domain; unlike a real PDF shading pattern, an SVG <pattern> tiles
        // to cover whatever it fills, so without this clip a fill path
        // larger than the domain would show repeated copies of it.
        let pattern_clip = Some(PatternClip {
            bbox: [domain[0], domain[2], domain[1], domain[3]],
            matrix: pattern_matrix,
        });
        if self.page.patterns.iter().any(|pattern| pattern.id == id) {
            return Some((Paint::PatternRef { id, opacity }, pattern_clip));
        }
        let Some((nodes, truncated)) = build_function_shading_cell_nodes(
            self.document,
            function,
            &domain,
            IDENTITY,
            color_space,
            self.state.fill_alpha,
            &self.state.blend_mode,
            self.state.mask_id.as_deref().unwrap_or_default(),
            self.state.alpha_is_shape,
            None,
            self.page.number,
            "pdf-function-pattern-cell",
            &String::from_utf8_lossy(pattern_name),
        ) else {
            self.page.warn(format!(
                "PDF shading pattern {} uses an unsupported function",
                String::from_utf8_lossy(pattern_name)
            ));
            return None;
        };
        if truncated {
            self.page.warn(format!(
                "PDF shading pattern {} is too fine-grained to render exactly; showing a lower-resolution approximation",
                String::from_utf8_lossy(pattern_name)
            ));
        }
        let width = (domain[1] - domain[0]).abs().max(1e-6);
        let height = (domain[3] - domain[2]).abs().max(1e-6);
        self.page.patterns.push(origin_tile_pattern(
            id.clone(),
            [domain[0], domain[2]],
            width + pattern_tile_margin(width),
            height + pattern_tile_margin(height),
            pattern_matrix,
            nodes,
        ));
        Some((Paint::PatternRef { id, opacity }, pattern_clip))
    }

    /// Paints a PDF shading pattern (`PatternType 2`) whose `ShadingType` is
    /// 4-7 (a free-form, lattice-form, Coons-patch or tensor-patch mesh) --
    /// another case with no SVG gradient equivalent. The mesh's own
    /// triangles (the same tessellation the `sh` operator uses) are
    /// captured into a [`TilingPatternDefinition`] sized to their actual
    /// vertex bounds, becoming an SVG `<pattern>` any path can reference.
    fn mesh_shading_pattern_paint(
        &mut self,
        pattern_name: &[u8],
        pattern_dictionary: &Dictionary,
        shading_object: &Object,
        shading_dictionary: &Dictionary,
        shading_type: i64,
        opacity: f64,
    ) -> Option<(Paint, Option<PatternClip>)> {
        let pattern_matrix = pattern_dictionary
            .get(b"Matrix")
            .and_then(Object::as_array)
            .ok()
            .and_then(|values| matrix_operands(values))
            .unwrap_or(IDENTITY);
        let pattern_matrix = inverse_matrix(self.state.ctm)
            .map(|inverse| compose(inverse, compose(self.content_base_ctm, pattern_matrix)))
            .unwrap_or(pattern_matrix);
        let transform_key = pattern_matrix
            .iter()
            .map(|value| format!("{:x}", value.to_bits()))
            .collect::<Vec<_>>()
            .join("-");
        let id = format!(
            "pdf-shading-pattern-{}-{transform_key}",
            pattern_name
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let opacity = opacity.clamp(0.0, 1.0);
        // Unlike the other pattern kinds, a mesh pattern is not cached by
        // id and re-skipped on a repeat fill: its bounding box (needed for
        // the clip below) only falls out of parsing the mesh data, so a
        // second reference just re-tessellates rather than tracking bounds
        // on the side for what is, in practice, a rare pattern to reuse.
        let parsed = parse_mesh_shading_triangles(
            self.document,
            shading_object,
            shading_dictionary,
            shading_type,
            self.content_limit,
            self.mesh_output_count.get(),
            pattern_name,
            self.page,
        );
        let mesh = match parsed {
            Ok(Some(parsed)) => parsed,
            Ok(None) => return None,
            Err(error) => {
                self.page.warn(format!(
                    "PDF shading pattern {} was skipped: {error}",
                    String::from_utf8_lossy(pattern_name)
                ));
                return None;
            }
        };
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for triangle in &mesh.triangles {
            for vertex in &triangle.0 {
                min_x = min_x.min(vertex.x);
                max_x = max_x.max(vertex.x);
                min_y = min_y.min(vertex.y);
                max_y = max_y.max(vertex.y);
            }
        }
        if !min_x.is_finite() || !max_x.is_finite() || !min_y.is_finite() || !max_y.is_finite() {
            return None;
        }
        let (nodes, cut) = build_mesh_triangle_nodes(
            self.document,
            &mesh,
            IDENTITY,
            self.state.fill_alpha,
            &self.state.blend_mode,
            self.state.mask_id.as_deref().unwrap_or_default(),
            self.state.alpha_is_shape,
            None,
            self.page.number,
            "pdf-mesh-pattern-cell",
            &String::from_utf8_lossy(pattern_name),
            &self.mesh_output_count,
        );
        if cut {
            self.page.warn(mesh_budget_warning(pattern_name));
        }
        if nodes.is_empty() {
            return None;
        }
        // A tessellated pattern's tile only ever covers the mesh's own
        // vertex bounds; unlike a real PDF shading pattern, an SVG
        // <pattern> tiles to cover whatever it fills, so without this clip
        // a fill path larger than those bounds would show repeated copies.
        let pattern_clip = Some(PatternClip {
            bbox: [min_x, min_y, max_x, max_y],
            matrix: pattern_matrix,
        });
        if !self.page.patterns.iter().any(|pattern| pattern.id == id) {
            let width = (max_x - min_x).max(1e-6);
            let height = (max_y - min_y).max(1e-6);
            self.page.patterns.push(origin_tile_pattern(
                id.clone(),
                [min_x, min_y],
                width + pattern_tile_margin(width),
                height + pattern_tile_margin(height),
                pattern_matrix,
                nodes,
            ));
        }
        Some((Paint::PatternRef { id, opacity }, pattern_clip))
    }

    fn tiling_pattern_paint(
        &mut self,
        pattern_name: &[u8],
        pattern_color_space: &Object,
        operands: &[Object],
        opacity: f64,
    ) -> Option<(Paint, Option<PatternClip>)> {
        let Some((object_id, pattern)) =
            self.lookup_named_resource_with_id(b"Pattern", pattern_name)
        else {
            self.page.warn(format!(
                "PDF tiling pattern {} was not found",
                String::from_utf8_lossy(pattern_name)
            ));
            return None;
        };
        let Object::Stream(stream) = pattern else {
            self.page
                .warn("PDF tiling PatternType 1 has no content stream");
            return None;
        };
        let bbox = stream
            .dict
            .get(b"BBox")
            .and_then(Object::as_array)
            .ok()
            .map(|values| numbers(values, 4))
            .filter(|values| values.len() == 4)?;
        let x_step = stream
            .dict
            .get(b"XStep")
            .ok()
            .and_then(|value| number(Some(value)))?;
        let y_step = stream
            .dict
            .get(b"YStep")
            .ok()
            .and_then(|value| number(Some(value)))?;
        if x_step.abs() <= 1e-12 || y_step.abs() <= 1e-12 {
            self.page.warn("PDF tiling pattern has a zero XStep/YStep");
            return None;
        }
        let pattern_matrix = stream
            .dict
            .get(b"Matrix")
            .and_then(Object::as_array)
            .ok()
            .and_then(|values| matrix_operands(values))
            .unwrap_or(IDENTITY);
        let pattern_matrix = inverse_matrix(self.state.ctm)
            .map(|inverse| compose(inverse, compose(self.content_base_ctm, pattern_matrix)))
            .unwrap_or(pattern_matrix);
        let resources = stream
            .dict
            .get_deref(b"Resources", self.document)
            .and_then(Object::as_dict)
            .ok()
            .cloned();
        let paint_type = stream
            .dict
            .get(b"PaintType")
            .and_then(Object::as_i64)
            .unwrap_or(1);
        let base_color_space = (paint_type == 2)
            .then(|| match pattern_color_space {
                Object::Array(values)
                    if values.first().and_then(|value| value.as_name().ok())
                        == Some(b"Pattern") =>
                {
                    values.get(1)
                }
                _ => None,
            })
            .flatten();
        let components = numbers(operands, usize::MAX);
        let base_color = (paint_type == 2)
            .then(|| components_to_color(self.document, base_color_space, &components));
        let resource_key = object_id.map_or_else(
            || {
                pattern_name
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect()
            },
            |object_id| format!("{}-{}", object_id.0, object_id.1),
        );
        let transform_key = pattern_matrix
            .iter()
            .map(|value| format!("{:x}", value.to_bits()))
            .collect::<Vec<_>>()
            .join("-");
        let resource_key = format!("{resource_key}-{transform_key}");
        let id = base_color.as_ref().map_or_else(
            || format!("pdf-pattern-{resource_key}"),
            |color| {
                format!(
                    "pdf-pattern-{resource_key}-{}",
                    color.trim_start_matches('#')
                )
            },
        );
        if self.page.patterns.iter().any(|pattern| pattern.id == id) {
            return Some((
                Paint::PatternRef {
                    id,
                    opacity: opacity.clamp(0.0, 1.0),
                },
                None,
            ));
        }
        if let Some(object_id) = object_id
            && !self.visited_patterns.insert(object_id)
        {
            self.page.warn("cyclic PDF tiling pattern was skipped");
            return None;
        }
        let mut pattern_page = Page::new(
            self.page.number,
            x_step.abs().max(1.0),
            y_step.abs().max(1.0),
            "pdf-pattern",
        );
        let mut pattern_fonts = self.fonts.clone();
        pattern_fonts.extend(build_resource_font_decoders(
            self.document,
            resources.as_ref(),
            self.content_limit,
            &mut pattern_page,
        ));
        let mut pattern_state = GraphicsState::default();
        if let Some(base_color) = base_color {
            let paint = Paint::Solid {
                color: base_color,
                opacity: 1.0,
            };
            pattern_state.fill = paint.clone();
            pattern_state.stroke = paint;
            pattern_state.fill_color_space = base_color_space
                .cloned()
                .unwrap_or_else(|| Object::Name(b"DeviceGray".to_vec()));
            pattern_state.stroke_color_space = pattern_state.fill_color_space.clone();
        }
        if !self.charge_operations(NESTED_CONTENT_COST) {
            if let Some(object_id) = object_id {
                self.visited_patterns.remove(&object_id);
            }
            return None;
        }
        let content = match decoded_content(&stream, self.content_limit) {
            Ok(content) => content,
            Err(error) => {
                if let Some(object_id) = object_id {
                    self.visited_patterns.remove(&object_id);
                }
                self.page
                    .warn(format!("PDF tiling pattern could not be decoded: {error}"));
                return None;
            }
        };
        let mut pattern_interpreter = Interpreter {
            document: self.document,
            page: &mut pattern_page,
            page_matrix: IDENTITY,
            page_id: self.page_id,
            fonts: pattern_fonts,
            resources: resources.into_iter().collect(),
            state: pattern_state,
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
            outer_scale: self.outer_scale
                * matrix_maximum_scale(compose(self.state.ctm, pattern_matrix)),
            current_depth: 0,
            budget: Rc::clone(&self.budget),
            unsaved_states: 0,
            uncoloured_glyph: false,
        };
        let interpretation = pattern_interpreter.interpret_content(&content, 0);
        self.node_counter = pattern_interpreter.node_counter;
        self.clip_counter = pattern_interpreter.clip_counter;
        self.mask_counter = pattern_interpreter.mask_counter;
        drop(pattern_interpreter);
        if let Some(object_id) = object_id {
            self.visited_patterns.remove(&object_id);
        }
        if let Err(error) = interpretation {
            self.page.warn(format!(
                "PDF tiling pattern could not be interpreted: {error}"
            ));
            return None;
        }
        self.clip_counter += 1;
        let content_clip_id = format!(
            "pdf-pattern-content-clip-{}-{}",
            self.page.number, self.clip_counter
        );
        pattern_page.clips.push(crate::ir::ClipPath {
            id: content_clip_id.clone(),
            d: rectangle_path(bbox[0], bbox[1], bbox[2] - bbox[0], bbox[3] - bbox[1]),
            transform: IDENTITY,
            fill_rule: "nonzero".into(),
            parent_id: None,
            additional_paths: Vec::new(),
        });
        let mut nodes = pattern_page.nodes;
        if !nodes.is_empty() {
            nodes = vec![Node::Group {
                id: format!("{content_clip_id}-group"),
                nodes,
                transform: IDENTITY,
                opacity: 1.0,
                clip_id: Some(content_clip_id),
                meta: SourceMeta {
                    kind: "tiling-pattern-cell".into(),
                    ..SourceMeta::default()
                },
            }];
        }
        self.page.clips.extend(pattern_page.clips);
        self.page.masks.extend(pattern_page.masks);
        self.page.patterns.extend(pattern_page.patterns);
        for warning in pattern_page.warnings {
            self.page.warn(format!("tiling pattern: {warning}"));
        }
        // The pattern's own content stream draws in absolute BBox-space
        // coordinates (PDF32000 8.7.3.1), which need not start at the origin:
        // a producer is free to declare e.g. `/BBox [35.4 396.6 287.4 588]`.
        // The tile has to start at that BBox corner, or the content falls
        // outside its own tile.
        self.page.patterns.push(origin_tile_pattern(
            id.clone(),
            [bbox[0], bbox[1]],
            x_step.abs(),
            y_step.abs(),
            pattern_matrix,
            nodes,
        ));
        Some((
            Paint::PatternRef {
                id,
                opacity: opacity.clamp(0.0, 1.0),
            },
            None,
        ))
    }

    pub(in crate::pdf) fn selected_pattern_clip(
        &mut self,
        fill: bool,
        stroke: bool,
    ) -> Option<PatternClip> {
        let fill_clip = fill.then(|| self.state.fill_pattern_clip.clone()).flatten();
        let stroke_clip = stroke
            .then(|| self.state.stroke_pattern_clip.clone())
            .flatten();
        if fill_clip.is_some() && stroke_clip.is_some() && fill_clip != stroke_clip {
            self.page.warn(
                "PDF fill and stroke use different shading-pattern BBoxes; one shared clip is used",
            );
        }
        fill_clip.or(stroke_clip)
    }

    pub(in crate::pdf) fn install_pattern_bbox_clip(
        &mut self,
        pattern_clip: Option<PatternClip>,
    ) -> Option<String> {
        let Some(pattern_clip) = pattern_clip else {
            return self.state.clip_id.clone();
        };
        self.clip_counter += 1;
        let id = format!(
            "pdf-pattern-clip-{}-{}",
            self.page.number, self.clip_counter
        );
        self.page.clips.push(crate::ir::ClipPath {
            id: id.clone(),
            d: rectangle_path(
                pattern_clip.bbox[0],
                pattern_clip.bbox[1],
                pattern_clip.bbox[2] - pattern_clip.bbox[0],
                pattern_clip.bbox[3] - pattern_clip.bbox[1],
            ),
            transform: compose(
                self.page_matrix,
                compose(self.state.ctm, pattern_clip.matrix),
            ),
            fill_rule: "nonzero".into(),
            parent_id: self.state.clip_id.clone(),
            additional_paths: Vec::new(),
        });
        Some(id)
    }
}
