//! The shading operator `sh`: axial and radial gradients painted over the
//! current clip, function-based shadings drawn as cells, radial shadings
//! whose circles do not contain each other, and mesh shadings drawn as
//! triangles.

use lopdf::{Dictionary, Object};

use crate::error::{Error, Result};
use crate::ir::{
    GradientStop, IDENTITY, LinearGradient, Matrix, Node, Paint, RadialGradient, SourceMeta,
    Stroke, compose, transform_point,
};
use crate::pdf::color::components_to_color;
use crate::pdf::function::FunctionCache;
use crate::pdf::shading::{
    NoncontainedRadialField, RadialBounds, adaptive_radial_cells, apply_gradient_extension,
    build_function_shading_cell_nodes, build_mesh_triangle_nodes, gradient_colors,
    mesh_budget_warning, parse_mesh_shading_triangles, transformed_axial_axis,
};
use crate::pdf::{Interpreter, inverse_matrix, matrix_operands, numbers, rectangle_path};

impl Interpreter<'_, '_> {
    pub(in crate::pdf) fn draw_shading(&mut self, name: &[u8]) -> Result<()> {
        if self.marked_content_hidden {
            return Ok(());
        }
        let Some(shading) = self.lookup_named_resource(b"Shading", name) else {
            self.page.warn(format!(
                "PDF shading {} was not found",
                String::from_utf8_lossy(name)
            ));
            return Ok(());
        };
        let dictionary = match &shading {
            Object::Dictionary(dictionary) => dictionary,
            Object::Stream(stream) => &stream.dict,
            _ => {
                self.page.warn(format!(
                    "PDF shading {} is not a dictionary or stream",
                    String::from_utf8_lossy(name)
                ));
                return Ok(());
            }
        };
        let shading_type = dictionary
            .get(b"ShadingType")
            .and_then(Object::as_i64)
            .unwrap_or(0);
        if shading_type == 1 {
            return self.draw_function_shading(dictionary, name);
        }
        if matches!(shading_type, 4..=7) {
            return self.draw_mesh_shading(&shading, dictionary, shading_type, name);
        }
        if !matches!(shading_type, 2 | 3) {
            if shading_type == 0 {
                self.page
                    .warn("PDF shading resource has no valid /ShadingType");
            } else {
                self.page.warn(format!(
                    "PDF shading type {shading_type} is detected; tessellation is pending"
                ));
            }
            return Ok(());
        }
        let coordinates = dictionary
            .get(b"Coords")
            .and_then(Object::as_array)
            .ok()
            .map(|values| numbers(values, 6))
            .unwrap_or_default();
        let required = if shading_type == 2 { 4 } else { 6 };
        if coordinates.len() != required {
            self.page.warn(format!(
                "PDF shading {} has invalid /Coords",
                String::from_utf8_lossy(name)
            ));
            return Ok(());
        }
        let Some(function) = dictionary.get(b"Function").ok() else {
            self.page.warn(format!(
                "PDF shading {} has no /Function",
                String::from_utf8_lossy(name)
            ));
            return Ok(());
        };
        let domain = dictionary
            .get(b"Domain")
            .and_then(Object::as_array)
            .ok()
            .map(|values| numbers(values, 2))
            .filter(|values| values.len() == 2)
            .unwrap_or_else(|| vec![0.0, 1.0]);
        let color_space = dictionary.get(b"ColorSpace").ok();
        let extend = dictionary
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
        let mut functions = FunctionCache::new(self.document);
        let colors = gradient_colors(|offset| {
            let input = domain[0] + (domain[1] - domain[0]) * offset;
            let components = functions.evaluate(function, &[input])?;
            Some(components_to_color(self.document, color_space, &components))
        });
        let Some(colors) = colors else {
            self.page.warn(format!(
                "PDF shading {} uses an unsupported function",
                String::from_utf8_lossy(name)
            ));
            return Ok(());
        };
        let mut stops = colors
            .into_iter()
            .map(|(offset, color)| GradientStop {
                offset,
                color,
                opacity: self.state.fill_alpha,
            })
            .collect::<Vec<_>>();
        if shading_type == 2
            && (coordinates[2] - coordinates[0]).hypot(coordinates[3] - coordinates[1]) <= 1e-9
        {
            // A zero-length axis has no direction to vary along. SVG would
            // paint the last stop's colour; poppler and pdf.js paint the
            // starting colour when the shading is extended and nothing
            // otherwise, so do the same.
            if !extend.contains(&true) {
                return Ok(());
            }
            let first = stops[0].clone();
            for stop in &mut stops {
                stop.color = first.color.clone();
                stop.opacity = first.opacity;
            }
        }
        apply_gradient_extension(&mut stops, extend);
        let transform = compose(self.page_matrix, self.state.ctm);
        let paint = if shading_type == 2 {
            let (x1, y1, x2, y2) = transformed_axial_axis(
                transform,
                coordinates[0],
                coordinates[1],
                coordinates[2],
                coordinates[3],
            )
            .unwrap_or_else(|| {
                let first = transform_point(transform, coordinates[0], coordinates[1]);
                let second = transform_point(transform, coordinates[2], coordinates[3]);
                (first.0, first.1, second.0, second.1)
            });
            Paint::LinearGradient(Box::new(LinearGradient {
                x1,
                y1,
                x2,
                y2,
                stops,
            }))
        } else {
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
                return self.draw_noncontained_radial(
                    &coordinates,
                    function,
                    &domain,
                    color_space,
                    extend,
                    transform,
                    name,
                );
            }
            let mut stops = stops;
            if first_radius > second_radius {
                std::mem::swap(&mut first_radius, &mut second_radius);
                std::mem::swap(&mut first_x, &mut second_x);
                std::mem::swap(&mut first_y, &mut second_y);
                for stop in &mut stops {
                    stop.offset = 1.0 - stop.offset;
                }
                stops.reverse();
            }
            Paint::RadialGradient(Box::new(RadialGradient {
                fx: first_x,
                fy: first_y,
                fr: first_radius,
                cx: second_x,
                cy: second_y,
                radius: second_radius.max(1e-9),
                transform,
                stops,
            }))
        };
        let mut clip_id = self.state.clip_id.clone();
        if let Ok(bbox) = dictionary.get(b"BBox").and_then(Object::as_array) {
            let bbox = numbers(bbox, 4);
            if bbox.len() == 4 {
                let parent_id = clip_id.clone();
                self.clip_counter += 1;
                let id = format!("pdf-clip-{}-{}", self.page.number, self.clip_counter);
                self.page.clips.push(crate::ir::ClipPath {
                    id: id.clone(),
                    d: rectangle_path(bbox[0], bbox[1], bbox[2] - bbox[0], bbox[3] - bbox[1]),
                    transform,
                    fill_rule: "nonzero".into(),
                    parent_id,
                    additional_paths: Vec::new(),
                });
                clip_id = Some(id);
            }
        }
        self.node_counter += 1;
        self.page.nodes.push(Node::Path {
            id: format!("pdf-shading-{}-{}", self.page.number, self.node_counter),
            d: rectangle_path(0.0, 0.0, self.page.width, self.page.height),
            fill_rule: "nonzero".into(),
            fill: paint,
            stroke: Stroke::default(),
            transform: IDENTITY,
            clip_id,
            meta: SourceMeta {
                kind: "gradient".into(),
                source_id: format!(
                    "page:{}:shading:{}",
                    self.page.number,
                    String::from_utf8_lossy(name)
                ),
                blend_mode: self.state.blend_mode.clone(),
                mask_id: self.state.mask_id.clone().unwrap_or_default(),
                alpha_is_shape: self.state.alpha_is_shape,
                ..SourceMeta::default()
            },
        });
        Ok(())
    }

    fn draw_function_shading(&mut self, dictionary: &Dictionary, name: &[u8]) -> Result<()> {
        let Some(function) = dictionary.get(b"Function").ok() else {
            self.page.warn(format!(
                "PDF function shading {} has no /Function",
                String::from_utf8_lossy(name)
            ));
            return Ok(());
        };
        let domain = dictionary
            .get(b"Domain")
            .and_then(Object::as_array)
            .ok()
            .map(|values| numbers(values, 4))
            .filter(|values| values.len() == 4)
            .unwrap_or_else(|| vec![0.0, 1.0, 0.0, 1.0]);
        let shading_matrix = dictionary
            .get(b"Matrix")
            .and_then(Object::as_array)
            .ok()
            .and_then(|values| matrix_operands(values))
            .unwrap_or(IDENTITY);
        let transform = compose(compose(self.page_matrix, self.state.ctm), shading_matrix);
        let color_space = dictionary.get(b"ColorSpace").ok();
        let mut clip_id = self.state.clip_id.clone();
        if let Ok(bbox) = dictionary.get(b"BBox").and_then(Object::as_array) {
            let bbox = numbers(bbox, 4);
            if bbox.len() == 4 {
                self.clip_counter += 1;
                let id = format!("pdf-clip-{}-{}", self.page.number, self.clip_counter);
                self.page.clips.push(crate::ir::ClipPath {
                    id: id.clone(),
                    d: rectangle_path(bbox[0], bbox[1], bbox[2] - bbox[0], bbox[3] - bbox[1]),
                    // A shading's /BBox is defined in the current user space
                    // at the time `sh` is invoked (PDF 32000-1:2008
                    // 8.7.4.3) -- page_matrix composed with the CTM, not
                    // additionally composed with this dictionary's own
                    // /Matrix. /Matrix is not a standard key on a shading
                    // dictionary at all (only on a shading *pattern*'s
                    // dictionary); a producer that puts one there anyway,
                    // as a real PDF does, is positioning the *function*
                    // relative to that already-established user space, not
                    // redefining what BBox means, and reusing the fuller
                    // transform here shifted a BBox authored in plain page
                    // coordinates far off the page.
                    transform: compose(self.page_matrix, self.state.ctm),
                    fill_rule: "nonzero".into(),
                    parent_id: clip_id,
                    additional_paths: Vec::new(),
                });
                clip_id = Some(id);
            }
        }
        let Some((nodes, truncated)) = build_function_shading_cell_nodes(
            self.document,
            function,
            &domain,
            transform,
            color_space,
            self.state.fill_alpha,
            &self.state.blend_mode,
            self.state.mask_id.as_deref().unwrap_or_default(),
            self.state.alpha_is_shape,
            clip_id,
            self.page.number,
            "pdf-function-cell",
            &String::from_utf8_lossy(name),
        ) else {
            self.page.warn(format!(
                "PDF function shading {} uses an unsupported function",
                String::from_utf8_lossy(name)
            ));
            return Ok(());
        };
        if truncated {
            self.page.warn(format!(
                "PDF function shading {} is too fine-grained to render exactly; showing a lower-resolution approximation",
                String::from_utf8_lossy(name)
            ));
        }
        self.node_counter += nodes.len();
        self.page.nodes.extend(nodes);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_noncontained_radial(
        &mut self,
        coordinates: &[f64],
        function: &Object,
        domain: &[f64],
        color_space: Option<&Object>,
        extend: [bool; 2],
        transform: Matrix,
        name: &[u8],
    ) -> Result<()> {
        let Some(inverse) = inverse_matrix(transform) else {
            self.page
                .warn("PDF noncontained radial shading has a singular transform");
            return Ok(());
        };
        let field = NoncontainedRadialField {
            document: self.document,
            function,
            coordinates: [
                coordinates[0],
                coordinates[1],
                coordinates[2],
                coordinates[3],
                coordinates[4],
                coordinates[5],
            ],
            domain: [domain[0], domain[1]],
            extend,
            inverse,
        };
        const MAX_CELLS: usize = 100_000;
        let mut cells = Vec::new();
        let columns = 10usize;
        let rows = 5usize;
        let cell_width = self.page.width / columns as f64;
        let cell_height = self.page.height / rows as f64;
        for row in 0..rows {
            for column in 0..columns {
                adaptive_radial_cells(
                    &field,
                    RadialBounds {
                        x: column as f64 * cell_width,
                        y: row as f64 * cell_height,
                        width: cell_width,
                        height: cell_height,
                    },
                    0,
                    &mut cells,
                    MAX_CELLS,
                );
            }
        }
        if cells.len() >= MAX_CELLS {
            return Err(Error::LimitExceeded(format!(
                "PDF noncontained radial shading exceeds {MAX_CELLS} vector cells"
            )));
        }
        for (index, cell) in cells.into_iter().enumerate() {
            self.node_counter += 1;
            self.page.nodes.push(Node::Path {
                id: format!("pdf-radial-cell-{}-{}", self.page.number, index + 1),
                d: rectangle_path(
                    cell.bounds.x,
                    cell.bounds.y,
                    cell.bounds.width,
                    cell.bounds.height,
                ),
                fill_rule: "nonzero".into(),
                fill: Paint::Solid {
                    color: components_to_color(self.document, color_space, &cell.components),
                    opacity: self.state.fill_alpha * cell.coverage,
                },
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: self.state.clip_id.clone(),
                meta: SourceMeta {
                    kind: "radial-field-cell".into(),
                    source_id: format!(
                        "page:{}:shading:{}",
                        self.page.number,
                        String::from_utf8_lossy(name)
                    ),
                    blend_mode: self.state.blend_mode.clone(),
                    mask_id: self.state.mask_id.clone().unwrap_or_default(),
                    alpha_is_shape: self.state.alpha_is_shape,
                    shape_rendering: "crispEdges".into(),
                    ..SourceMeta::default()
                },
            });
        }
        Ok(())
    }

    fn draw_mesh_shading(
        &mut self,
        shading: &Object,
        dictionary: &Dictionary,
        shading_type: i64,
        name: &[u8],
    ) -> Result<()> {
        let Some(mesh) = parse_mesh_shading_triangles(
            self.document,
            shading,
            dictionary,
            shading_type,
            self.content_limit,
            self.mesh_output_count.get(),
            name,
            self.page,
        )?
        else {
            return Ok(());
        };
        let transform = compose(self.page_matrix, self.state.ctm);
        // `sh` ignores /Background but clips to /BBox, in the user space
        // current when it is invoked (PDF 32000-1:2008 8.7.4.3).
        let mut clip_id = self.state.clip_id.clone();
        if let Some(bbox) = dictionary
            .get(b"BBox")
            .and_then(Object::as_array)
            .ok()
            .map(|values| numbers(values, 4))
            .filter(|values| values.len() == 4)
        {
            self.clip_counter += 1;
            let id = format!("pdf-clip-{}-{}", self.page.number, self.clip_counter);
            self.page.clips.push(crate::ir::ClipPath {
                id: id.clone(),
                d: rectangle_path(bbox[0], bbox[1], bbox[2] - bbox[0], bbox[3] - bbox[1]),
                transform,
                fill_rule: "nonzero".into(),
                parent_id: clip_id,
                additional_paths: Vec::new(),
            });
            clip_id = Some(id);
        }
        let (nodes, cut) = build_mesh_triangle_nodes(
            self.document,
            &mesh,
            transform,
            self.state.fill_alpha,
            &self.state.blend_mode,
            self.state.mask_id.as_deref().unwrap_or_default(),
            self.state.alpha_is_shape,
            clip_id,
            self.page.number,
            "pdf-mesh",
            &String::from_utf8_lossy(name),
            &self.mesh_output_count,
        );
        if cut {
            self.page.warn(mesh_budget_warning(name));
        }
        self.node_counter += nodes.len();
        self.page.nodes.extend(nodes);
        Ok(())
    }
}
