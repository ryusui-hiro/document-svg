//! Shadings drawn as SVG gradients or as filled cells: extending the stops
//! of axial and radial shadings past their ends, function-based shadings
//! (type 1) sampled into cells, radial shadings whose circles do not contain
//! each other, and the nodes built from mesh triangles.

use std::cell::Cell;

use base64::Engine;
use lopdf::{Dictionary, Document, Object};

use super::color::{
    components_to_color, components_to_rgb, default_rgb_components, pdf_color_component_count,
    rgb_to_bytes,
};
use super::function::{FunctionCache, evaluate_pdf_function};
use super::mesh::{
    MeshTriangle, complete_mesh_decode_ranges, parse_mesh_triangles, parse_patch_meshes,
    subdivide_mesh_triangle, tessellate_patch,
};
use super::{MAX_PAGE_MESH_TRIANGLES, numbers, quadrilateral_path};
use crate::error::Result;
use crate::ir::{
    GradientStop, IDENTITY, Matrix, Node, Page, Paint, SourceMeta, Stroke, compose, transform_point,
};
use crate::pdf::content::decoded_content;

/// The colours of a gradient at its offsets from 0 to 1: 33 of them evenly
/// apart, and more where the colour does not change evenly between two. A
/// hard edge gets two stops next to one another.
pub(super) fn gradient_colors(
    mut color: impl FnMut(f64) -> Option<String>,
) -> Option<Vec<(f64, String)>> {
    const STEPS: u32 = 32;
    const MAX_STOPS: usize = 512;
    let mut stops = vec![(0.0, color(0.0)?)];
    for index in 1..=STEPS {
        let end = f64::from(index) / f64::from(STEPS);
        // What is left to look at, nearest last.
        let mut ends = vec![(end, color(end)?)];
        while let Some((end, end_color)) = ends.last().cloned() {
            let (start, start_color) = stops.last()?;
            let middle = (start + end) / 2.0;
            if end - start > 1.0 / 32_768.0 && stops.len() + ends.len() < MAX_STOPS {
                let middle_color = color(middle)?;
                if !is_midway(start_color, &end_color, &middle_color) {
                    ends.push((middle, middle_color));
                    continue;
                }
            }
            ends.pop();
            stops.push((end, end_color));
        }
    }
    Some(stops)
}

fn is_midway(start: &str, end: &str, middle: &str) -> bool {
    let channel = |color: &str, index: usize| {
        color
            .get(1 + index * 2..3 + index * 2)
            .and_then(|digits| i32::from_str_radix(digits, 16).ok())
            .unwrap_or(0)
    };
    (0..3).all(|index| {
        let mean = (channel(start, index) + channel(end, index)) / 2;
        (channel(middle, index) - mean).abs() <= 4
    })
}

pub(super) fn apply_gradient_extension(stops: &mut Vec<GradientStop>, extend: [bool; 2]) {
    apply_gradient_extension_with_background(stops, extend, None, 0.0);
}

pub(super) fn apply_gradient_extension_with_background(
    stops: &mut Vec<GradientStop>,
    extend: [bool; 2],
    background: Option<&str>,
    background_opacity: f64,
) {
    const EDGE_EPSILON: f64 = 1e-6;
    if !extend[0]
        && let Some(first) = stops.first().cloned()
    {
        if let Some(background) = background {
            stops[0].color = background.into();
            stops[0].opacity = background_opacity;
        } else {
            stops[0].opacity = 0.0;
        }
        stops.insert(
            1,
            GradientStop {
                offset: EDGE_EPSILON,
                ..first
            },
        );
    }
    if !extend[1]
        && let Some(last) = stops.last().cloned()
    {
        if let Some(last_stop) = stops.last_mut() {
            if let Some(background) = background {
                last_stop.color = background.into();
                last_stop.opacity = background_opacity;
            } else {
                last_stop.opacity = 0.0;
            }
        }
        stops.insert(
            stops.len().saturating_sub(1),
            GradientStop {
                offset: 1.0 - EDGE_EPSILON,
                ..last
            },
        );
    }
}

#[derive(Clone, Copy)]
struct FunctionShadingBounds {
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
}

struct FunctionShadingCell {
    points: [(f64, f64); 4],
    components: Vec<f64>,
}

struct FunctionShadingField<'a> {
    cache: std::cell::RefCell<FunctionCache<'a>>,
    function: &'a Object,
    transform: Matrix,
}

impl FunctionShadingField<'_> {
    fn sample(&self, x: f64, y: f64) -> Option<Vec<f64>> {
        self.cache.borrow_mut().evaluate(self.function, &[x, y])
    }

    fn point(&self, x: f64, y: f64) -> (f64, f64) {
        transform_point(self.transform, x, y)
    }
}

/// Tessellates a PDF ShadingType 1 (function-based) shading into flat-color
/// quadrilateral cells, positioned by `transform`.
///
/// Shared by the `sh` operator (`transform` bakes in the full device
/// transform, and cells land directly on the page) and a shading *pattern*
/// filling a path (`transform` covers only the shading's own space, so the
/// cells stay in pattern-content space for a [`crate::ir::TilingPatternDefinition`]
/// to position later).
///
/// `device` leads from where `transform` ends to points of the page. A
/// function that needs more cells than are worth writing is drawn as a
/// picture of about twice that resolution instead.
///
/// `None` means the function could not be evaluated (the caller warns with
/// call-site-specific wording).
#[allow(clippy::too_many_arguments)]
pub(super) fn build_function_shading_cell_nodes(
    document: &Document,
    function: &Object,
    domain: &[f64],
    transform: Matrix,
    device: Matrix,
    color_space: Option<&Object>,
    fill_alpha: f64,
    blend_mode: &str,
    mask_id: &str,
    alpha_is_shape: bool,
    clip_id: Option<String>,
    page_number: usize,
    id_prefix: &str,
    source_name: &str,
) -> Option<Vec<Node>> {
    let field = FunctionShadingField {
        cache: FunctionCache::new(document).into(),
        function,
        transform,
    };
    let root = FunctionShadingBounds {
        x0: domain[0],
        x1: domain[1],
        y0: domain[2],
        y1: domain[3],
    };
    // A genuinely discontinuous function (a checkerboard built from floor
    // and mod, say) can never bring a cell straddling the jump within
    // tolerance no matter how far it is subdivided.
    const MAX_CELLS: usize = 4_000;
    let mut cells = Vec::new();
    if !adaptive_function_shading_cells(&field, root, &mut cells, MAX_CELLS) {
        return None;
    }
    let meta = SourceMeta {
        kind: "function-shading-cell".into(),
        source_id: format!("page:{page_number}:shading:{source_name}"),
        blend_mode: blend_mode.into(),
        mask_id: mask_id.into(),
        alpha_is_shape,
        ..SourceMeta::default()
    };
    if cells.len() >= MAX_CELLS {
        let (href, placement) =
            function_shading_picture(document, &field, domain, device, color_space)?;
        return Some(vec![Node::Image {
            id: format!("{id_prefix}-{page_number}-picture"),
            href,
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            transform: placement,
            opacity: fill_alpha,
            clip_id,
            meta: SourceMeta {
                kind: "function-shading".into(),
                ..meta
            },
        }]);
    }
    Some(
        cells
            .into_iter()
            .enumerate()
            .map(|(index, cell)| Node::Path {
                id: format!("{id_prefix}-{page_number}-{}", index + 1),
                d: quadrilateral_path(cell.points),
                fill_rule: "nonzero".into(),
                fill: Paint::Solid {
                    color: components_to_color(document, color_space, &cell.components),
                    opacity: fill_alpha,
                },
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: clip_id.clone(),
                meta: SourceMeta {
                    shape_rendering: "crispEdges".into(),
                    ..meta.clone()
                },
            })
            .collect(),
    )
}

/// A picture of a function-based shading over its domain, as a data URI, and
/// the matrix that puts the unit square it fills in place.
fn function_shading_picture(
    document: &Document,
    field: &FunctionShadingField<'_>,
    domain: &[f64],
    device: Matrix,
    color_space: Option<&Object>,
) -> Option<(String, Matrix)> {
    const PIXELS_PER_POINT: f64 = 2.0;
    const SMALLEST: f64 = 32.0;
    const LARGEST: f64 = 640.0;
    let (left, bottom) = (domain[0], domain[2]);
    let (across, up) = (domain[1] - domain[0], domain[3] - domain[2]);
    let placement = compose(field.transform, [across, 0.0, 0.0, up, left, bottom]);
    let [a, b, c, d, _, _] = compose(device, placement);
    let pixels = |length: f64| (length * PIXELS_PER_POINT).clamp(SMALLEST, LARGEST).ceil() as u32;
    let (width, height) = (pixels(a.hypot(b)), pixels(c.hypot(d)));
    let mut samples = Vec::with_capacity(width as usize * height as usize * 3);
    for row in 0..height {
        let y = bottom + up * (f64::from(row) + 0.5) / f64::from(height);
        for column in 0..width {
            let x = left + across * (f64::from(column) + 0.5) / f64::from(width);
            let components = field.sample(x, y)?;
            let rgb = components_to_rgb(document, color_space, &components, 0)
                .unwrap_or_else(|| default_rgb_components(&components));
            samples.extend_from_slice(&rgb_to_bytes(rgb));
        }
    }
    let mut encoded = Vec::new();
    let mut encoder = png::Encoder::new(&mut encoded, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&samples))
        .ok()?;
    let data = base64::engine::general_purpose::STANDARD.encode(&encoded);
    Some((format!("data:image/png;base64,{data}"), placement))
}

/// Parses a PDF mesh shading (ShadingType 4-7) stream into triangles ready
/// for [`build_mesh_triangle_nodes`], applying the same page-wide triangle
/// budget the `sh` operator already enforces via `mesh_output_count`.
///
/// `Ok(None)` means nothing should be drawn and a warning (if any) has
/// already been recorded on `page`; the reason varies (malformed data, an
/// exhausted page budget, or a genuinely empty mesh) so the caller cannot
/// usefully add its own message on top.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn parse_mesh_shading_triangles(
    document: &Document,
    shading: &Object,
    dictionary: &Dictionary,
    shading_type: i64,
    content_limit: usize,
    mesh_output_so_far: usize,
    name: &[u8],
    page: &mut Page,
) -> Result<Option<MeshShading>> {
    let Object::Stream(stream) = shading else {
        page.warn(format!(
            "PDF mesh shading {} has no stream data",
            String::from_utf8_lossy(name)
        ));
        return Ok(None);
    };
    let data = decoded_content(stream, content_limit)?;
    let bits_per_coordinate = dictionary
        .get(b"BitsPerCoordinate")
        .and_then(Object::as_i64)
        .unwrap_or(0);
    let bits_per_component = dictionary
        .get(b"BitsPerComponent")
        .and_then(Object::as_i64)
        .unwrap_or(0);
    let bits_per_flag = dictionary
        .get(b"BitsPerFlag")
        .and_then(Object::as_i64)
        .unwrap_or(0);
    if bits_per_coordinate <= 0
        || bits_per_component <= 0
        || bits_per_coordinate > 32
        || bits_per_component > 16
    {
        page.warn("PDF mesh shading has invalid bit widths");
        return Ok(None);
    }
    let color_space = dictionary.get(b"ColorSpace").ok().cloned();
    // With a /Function each vertex carries one parametric value t instead
    // of colour components, and the function maps t to the colour
    // (PDF 32000-1:2008 8.7.4.5.5); reading colour-space components there
    // ran past the data and drew nothing.
    let function = dictionary
        .get(b"Function")
        .ok()
        .filter(|function| !matches!(function, Object::Null))
        .cloned();
    let component_count = if function.is_some() {
        1
    } else {
        pdf_color_component_count(document, color_space.as_ref())
    };
    let decode = dictionary
        .get(b"Decode")
        .and_then(Object::as_array)
        .ok()
        .map(|values| numbers(values, usize::MAX))
        .unwrap_or_default();
    let Some(decode) = complete_mesh_decode_ranges(&decode, component_count) else {
        page.warn("PDF mesh shading /Decode array is incomplete");
        return Ok(None);
    };
    let vertices_per_row = dictionary
        .get(b"VerticesPerRow")
        .and_then(Object::as_i64)
        .unwrap_or(0)
        .max(0) as usize;
    let remaining_page_budget = MAX_PAGE_MESH_TRIANGLES.saturating_sub(mesh_output_so_far);
    if remaining_page_budget == 0 {
        page.warn(mesh_budget_warning(name));
        return Ok(None);
    }
    let max_output_triangles = remaining_page_budget.min(3_000);
    let (triangles, subdivisions) = if matches!(shading_type, 6 | 7) {
        let (patches, has_reused_patch) = parse_patch_meshes(
            &data,
            shading_type,
            bits_per_coordinate as usize,
            bits_per_component as usize,
            bits_per_flag.max(0) as usize,
            component_count,
            &decode,
        );
        if has_reused_patch {
            page.warn(
                "PDF patch mesh has an invalid edge flag (above 3, or a shared edge on its first patch); the patches from there on were skipped",
            );
        }
        let divisions = ((max_output_triangles / (patches.len().max(1) * 2)) as f64)
            .sqrt()
            .floor()
            .clamp(1.0, 64.0) as usize;
        (
            patches
                .iter()
                .flat_map(|patch| tessellate_patch(patch, divisions))
                .collect(),
            1,
        )
    } else {
        let triangles = parse_mesh_triangles(
            &data,
            shading_type,
            bits_per_coordinate as usize,
            bits_per_component as usize,
            bits_per_flag.max(0) as usize,
            component_count,
            &decode,
            vertices_per_row,
        );
        let divisions = ((max_output_triangles / triangles.len().max(1)) as f64)
            .sqrt()
            .floor()
            .clamp(1.0, 64.0) as usize;
        (triangles, divisions)
    };
    if triangles.is_empty() {
        page.warn(format!(
            "PDF mesh shading {} produced no triangles",
            String::from_utf8_lossy(name)
        ));
        return Ok(None);
    }
    Ok(Some(MeshShading {
        triangles,
        subdivisions,
        color_space,
        function,
    }))
}

pub(super) fn mesh_budget_warning(name: &[u8]) -> String {
    format!(
        "PDF mesh shading {} is cut short: the page has more than {MAX_PAGE_MESH_TRIANGLES} triangles",
        String::from_utf8_lossy(name)
    )
}

/// A mesh shading tessellated by [`parse_mesh_shading_triangles`].
pub(super) struct MeshShading {
    pub(super) triangles: Vec<MeshTriangle>,
    subdivisions: usize,
    color_space: Option<Object>,
    /// Maps each vertex's single parametric value to a colour, when the
    /// shading has a /Function.
    function: Option<Object>,
}

/// Builds flat-color mesh-triangle nodes, positioned by `transform`, from
/// triangles [`parse_mesh_shading_triangles`] already tessellated.
///
/// Shared by the `sh` operator (`transform` bakes in the full device
/// transform, and nodes land directly on the page) and a mesh shading
/// *pattern* filling a path (`transform` is identity, so nodes stay in
/// their raw mesh-space coordinates for a
/// [`crate::ir::TilingPatternDefinition`] to position later).
///
/// The second value tells whether the page's budget left triangles out.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_mesh_triangle_nodes(
    document: &Document,
    mesh: &MeshShading,
    transform: Matrix,
    fill_alpha: f64,
    blend_mode: &str,
    mask_id: &str,
    alpha_is_shape: bool,
    clip_id: Option<String>,
    page_number: usize,
    id_prefix: &str,
    source_name: &str,
    mesh_output_count: &Cell<usize>,
) -> (Vec<Node>, bool) {
    let mut nodes = Vec::new();
    let mut output_count = 0usize;
    let mut cut = false;
    let color_space = mesh.color_space.as_ref();
    let mut functions = FunctionCache::new(document);
    'triangles: for (triangle_index, triangle) in mesh.triangles.iter().enumerate() {
        for micro in subdivide_mesh_triangle(triangle, mesh.subdivisions) {
            if mesh_output_count.get() >= MAX_PAGE_MESH_TRIANGLES {
                cut = true;
                break 'triangles;
            }
            output_count += 1;
            mesh_output_count.set(mesh_output_count.get().saturating_add(1));
            let mut components = micro.average_components();
            if let Some(function) = &mesh.function {
                let t = components.first().copied().unwrap_or(0.0);
                components = functions.evaluate(function, &[t]).unwrap_or_default();
            }
            let color = components_to_color(document, color_space, &components);
            nodes.push(Node::Path {
                id: format!("{id_prefix}-{page_number}-{triangle_index}-{output_count}"),
                d: micro.path_data(),
                fill_rule: "nonzero".into(),
                fill: Paint::Solid {
                    color,
                    opacity: fill_alpha,
                },
                stroke: Stroke::default(),
                transform,
                clip_id: clip_id.clone(),
                meta: SourceMeta {
                    kind: "mesh-triangle".into(),
                    source_id: format!("page:{page_number}:shading:{source_name}"),
                    blend_mode: blend_mode.into(),
                    mask_id: mask_id.into(),
                    alpha_is_shape,
                    shape_rendering: "crispEdges".into(),
                    ..SourceMeta::default()
                },
            });
        }
    }
    (nodes, cut)
}

/// Tessellates a function shading by splitting cells breadth-first rather
/// than depth-first.
///
/// A genuinely discontinuous or cusped function (a checkerboard from floor
/// and mod, or a radial distance function's center point) never brings a
/// cell straddling it within tolerance, so that cell keeps splitting no
/// matter how far down the tree it goes. Depth-first recursion visits one
/// such cell's entire, effectively unbounded subtree before its sibling
/// gets a turn -- so hitting the cell budget there starves every other,
/// well-behaved region of the domain down to nothing, rather than costing
/// only the one cusp its full resolution. Breadth-first order finishes
/// every region that converges quickly before spending budget on regions
/// that do not, so a budget cutoff costs only the hard regions their full
/// resolution instead of erasing the whole shading.
fn adaptive_function_shading_cells(
    field: &FunctionShadingField<'_>,
    root: FunctionShadingBounds,
    output: &mut Vec<FunctionShadingCell>,
    maximum: usize,
) -> bool {
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((root, 0usize, None));
    while let Some((bounds, depth, streak)) = queue.pop_front() {
        if output.len() >= maximum {
            return true;
        }
        if !adaptive_function_shading_cell(field, bounds, depth, streak, output, &mut queue) {
            return false;
        }
    }
    true
}

#[allow(clippy::type_complexity)]
fn adaptive_function_shading_cell(
    field: &FunctionShadingField<'_>,
    bounds: FunctionShadingBounds,
    depth: usize,
    streak: Option<(bool, u32)>,
    output: &mut Vec<FunctionShadingCell>,
    queue: &mut std::collections::VecDeque<(FunctionShadingBounds, usize, Option<(bool, u32)>)>,
) -> bool {
    let middle_x = (bounds.x0 + bounds.x1) * 0.5;
    let middle_y = (bounds.y0 + bounds.y1) * 0.5;
    let coordinates = [
        (bounds.x0, bounds.y0),
        (middle_x, bounds.y0),
        (bounds.x1, bounds.y0),
        (bounds.x0, middle_y),
        (middle_x, middle_y),
        (bounds.x1, middle_y),
        (bounds.x0, bounds.y1),
        (middle_x, bounds.y1),
        (bounds.x1, bounds.y1),
    ];
    let Some(samples) = coordinates
        .iter()
        .map(|(x, y)| field.sample(*x, *y))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let component_count = samples.iter().map(Vec::len).min().unwrap_or(0);
    if component_count == 0 {
        return false;
    }
    let maximum_range = (0..component_count)
        .map(|component| {
            let minimum = samples
                .iter()
                .map(|sample| sample[component])
                .fold(f64::INFINITY, f64::min);
            let maximum = samples
                .iter()
                .map(|sample| sample[component])
                .fold(f64::NEG_INFINITY, f64::max);
            maximum - minimum
        })
        .fold(0.0_f64, f64::max);
    let interpolation_error = (0..component_count)
        .map(|component| {
            let bilinear = (samples[0][component]
                + samples[2][component]
                + samples[6][component]
                + samples[8][component])
                * 0.25;
            (samples[4][component] - bilinear).abs()
        })
        .fold(0.0_f64, f64::max);
    let u_change = (0..component_count)
        .flat_map(|component| {
            [
                (samples[0][component] - samples[2][component]).abs(),
                (samples[3][component] - samples[5][component]).abs(),
                (samples[6][component] - samples[8][component]).abs(),
            ]
        })
        .fold(0.0_f64, f64::max);
    let v_change = (0..component_count)
        .flat_map(|component| {
            [
                (samples[0][component] - samples[6][component]).abs(),
                (samples[1][component] - samples[7][component]).abs(),
                (samples[2][component] - samples[8][component]).abs(),
            ]
        })
        .fold(0.0_f64, f64::max);
    let points = [
        field.point(bounds.x0, bounds.y0),
        field.point(bounds.x1, bounds.y0),
        field.point(bounds.x1, bounds.y1),
        field.point(bounds.x0, bounds.y1),
    ];
    let u_length = (points[1].0 - points[0].0)
        .hypot(points[1].1 - points[0].1)
        .max((points[2].0 - points[3].0).hypot(points[2].1 - points[3].1));
    let v_length = (points[3].0 - points[0].0)
        .hypot(points[3].1 - points[0].1)
        .max((points[2].0 - points[1].0).hypot(points[2].1 - points[1].1));
    const RANGE_TOLERANCE: f64 = 2.0 / 255.0;
    const INTERPOLATION_TOLERANCE: f64 = 0.75 / 255.0;
    let at_pixel_limit = u_length <= 0.75 && v_length <= 0.75;
    // The nine points of a wave can all be zeros of it; one that is not in
    // line with them tells it from a plain colour.
    let as_expected_off_the_grid = || {
        let (u, v) = (0.293, 0.619);
        let x = bounds.x0 + (bounds.x1 - bounds.x0) * u;
        let y = bounds.y0 + (bounds.y1 - bounds.y0) * v;
        field.sample(x, y).is_some_and(|sample| {
            (0..component_count.min(sample.len())).all(|component| {
                let corner = |index: usize| samples[index][component];
                let expected = (corner(0) * (1.0 - u) + corner(2) * u) * (1.0 - v)
                    + (corner(6) * (1.0 - u) + corner(8) * u) * v;
                (sample[component] - expected).abs() <= RANGE_TOLERANCE
            })
        })
    };
    if depth >= 18
        || at_pixel_limit
        || (maximum_range <= RANGE_TOLERANCE
            && interpolation_error <= INTERPOLATION_TOLERANCE
            && as_expected_off_the_grid())
    {
        output.push(FunctionShadingCell {
            points,
            components: samples[4][..component_count].to_vec(),
        });
        return true;
    }
    let heuristic_split_u = if u_change != v_change {
        u_change > v_change
    } else {
        u_length >= v_length
    };
    // Once an axis stops being split, resampling it always lands back on
    // that same cell's own frozen endpoints -- and for a function that is
    // symmetric about their midpoint (a distance-from-center function
    // sampled at y=0 and y=1, both equidistant from the center at y=0.5,
    // say), *every* value pair along that axis comes out identical by
    // construction, not by floating-point coincidence, no matter how far
    // the other axis is subdivided. The change heuristic above then always
    // favors the other axis too, forever: it is not measuring "this axis
    // doesn't vary", only "this axis doesn't vary *between these two
    // specific, never-revisited points*". Cap how many consecutive splits
    // may follow the heuristic before one is forced onto the neglected
    // axis, so a symmetric function's other axis is still guaranteed to
    // eventually get re-sampled at new points instead of being starved of
    // the cell budget entirely.
    const MAX_AXIS_STREAK: u32 = 4;
    let forced_switch = matches!(streak, Some((last_was_u, count))
        if last_was_u == heuristic_split_u && count >= MAX_AXIS_STREAK);
    let split_u = heuristic_split_u ^ forced_switch;
    let next_streak = match streak {
        Some((last_was_u, count)) if last_was_u == split_u => Some((split_u, count + 1)),
        _ => Some((split_u, 1)),
    };
    if split_u {
        queue.push_back((
            FunctionShadingBounds {
                x1: middle_x,
                ..bounds
            },
            depth + 1,
            next_streak,
        ));
        queue.push_back((
            FunctionShadingBounds {
                x0: middle_x,
                ..bounds
            },
            depth + 1,
            next_streak,
        ));
    } else {
        queue.push_back((
            FunctionShadingBounds {
                y1: middle_y,
                ..bounds
            },
            depth + 1,
            next_streak,
        ));
        queue.push_back((
            FunctionShadingBounds {
                y0: middle_y,
                ..bounds
            },
            depth + 1,
            next_streak,
        ));
    }
    true
}

#[derive(Clone, Copy)]
pub(super) struct RadialBounds {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
}

pub(super) struct RadialCell {
    pub(super) bounds: RadialBounds,
    pub(super) components: Vec<f64>,
    pub(super) coverage: f64,
}

pub(super) struct NoncontainedRadialField<'a> {
    pub(super) document: &'a Document,
    pub(super) function: &'a Object,
    pub(super) coordinates: [f64; 6],
    pub(super) domain: [f64; 2],
    pub(super) extend: [bool; 2],
    pub(super) inverse: Matrix,
}

impl NoncontainedRadialField<'_> {
    fn sample(&self, output_x: f64, output_y: f64) -> Option<Vec<f64>> {
        let (x, y) = transform_point(self.inverse, output_x, output_y);
        let [x0, y0, radius0, x1, y1, radius1] = self.coordinates;
        let delta_x = x1 - x0;
        let delta_y = y1 - y0;
        let delta_radius = radius1 - radius0;
        let point_x = x - x0;
        let point_y = y - y0;
        let a = delta_x * delta_x + delta_y * delta_y - delta_radius * delta_radius;
        let b = -2.0 * (point_x * delta_x + point_y * delta_y + radius0 * delta_radius);
        let c = point_x * point_x + point_y * point_y - radius0 * radius0;
        let mut roots = Vec::with_capacity(2);
        if a.abs() <= 1e-15 {
            if b.abs() > 1e-15 {
                roots.push(-c / b);
            }
        } else {
            let discriminant = b * b - 4.0 * a * c;
            if discriminant >= -1e-12 {
                let root = discriminant.max(0.0).sqrt();
                roots.push((-b - root) / (2.0 * a));
                roots.push((-b + root) / (2.0 * a));
            }
        }
        let parameter = roots
            .iter()
            .copied()
            .filter(|value| {
                (*value >= -1e-9 && *value <= 1.0 + 1e-9)
                    || (*value < 0.0 && self.extend[0])
                    || (*value > 1.0 && self.extend[1])
            })
            .max_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal))?;
        let parameter = parameter.clamp(0.0, 1.0);
        let function_input = self.domain[0] + parameter * (self.domain[1] - self.domain[0]);
        evaluate_pdf_function(self.document, self.function, function_input, 0)
    }
}

pub(super) fn adaptive_radial_cells(
    field: &NoncontainedRadialField<'_>,
    bounds: RadialBounds,
    depth: usize,
    output: &mut Vec<RadialCell>,
    maximum: usize,
) {
    if output.len() >= maximum {
        return;
    }
    let sample_points = [
        (0.0, 0.0),
        (0.5, 0.0),
        (1.0, 0.0),
        (0.0, 0.5),
        (0.5, 0.5),
        (1.0, 0.5),
        (0.0, 1.0),
        (0.5, 1.0),
        (1.0, 1.0),
    ];
    let samples = sample_points
        .iter()
        .map(|(x, y)| field.sample(bounds.x + x * bounds.width, bounds.y + y * bounds.height))
        .collect::<Vec<_>>();
    let opaque = samples
        .iter()
        .filter_map(Option::as_ref)
        .collect::<Vec<_>>();
    if opaque.is_empty() {
        return;
    }
    let component_count = opaque[0].len();
    let mut maximum_error = 0.0_f64;
    for component in 0..component_count {
        let minimum = opaque
            .iter()
            .map(|sample| sample.get(component).copied().unwrap_or(0.0))
            .fold(f64::INFINITY, f64::min);
        let maximum = opaque
            .iter()
            .map(|sample| sample.get(component).copied().unwrap_or(0.0))
            .fold(f64::NEG_INFINITY, f64::max);
        maximum_error = maximum_error.max(maximum - minimum);
    }
    let mixed_coverage = opaque.len() != samples.len();
    if depth < 5 && (mixed_coverage || maximum_error > 2.0 / 255.0) {
        let half_width = bounds.width / 2.0;
        let half_height = bounds.height / 2.0;
        for (x_offset, y_offset) in [
            (0.0, 0.0),
            (half_width, 0.0),
            (0.0, half_height),
            (half_width, half_height),
        ] {
            adaptive_radial_cells(
                field,
                RadialBounds {
                    x: bounds.x + x_offset,
                    y: bounds.y + y_offset,
                    width: half_width,
                    height: half_height,
                },
                depth + 1,
                output,
                maximum,
            );
        }
        return;
    }
    let components = (0..component_count)
        .map(|component| {
            opaque
                .iter()
                .map(|sample| sample.get(component).copied().unwrap_or(0.0))
                .sum::<f64>()
                / opaque.len() as f64
        })
        .collect();
    output.push(RadialCell {
        bounds,
        components,
        coverage: opaque.len() as f64 / samples.len() as f64,
    });
}

pub(super) fn transformed_axial_axis(
    matrix: Matrix,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
) -> Option<(f64, f64, f64, f64)> {
    let vector_x = x1 - x0;
    let vector_y = y1 - y0;
    let source_length_squared = vector_x * vector_x + vector_y * vector_y;
    if source_length_squared <= 1e-18 {
        return None;
    }
    let [a, b, c, d, _, _] = matrix;
    let determinant = a * d - b * c;
    if determinant.abs() <= 1e-15 {
        return None;
    }
    let gradient_x = (d * vector_x - b * vector_y) / (determinant * source_length_squared);
    let gradient_y = (-c * vector_x + a * vector_y) / (determinant * source_length_squared);
    let gradient_length_squared = gradient_x * gradient_x + gradient_y * gradient_y;
    if gradient_length_squared <= 1e-24 {
        return None;
    }
    let transformed_vector_x = gradient_x / gradient_length_squared;
    let transformed_vector_y = gradient_y / gradient_length_squared;
    let start = transform_point(matrix, x0, y0);
    Some((
        start.0,
        start.1,
        start.0 + transformed_vector_x,
        start.1 + transformed_vector_y,
    ))
}
