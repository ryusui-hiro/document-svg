//! CAE mesh and field renderer for ANSYS CDB, Abaqus, LS-DYNA, Nastran Bulk Data, UNV,
//! SU2, OpenFOAM, Tecplot, EnSight Gold, PLOT3D, Gmsh, and VTK formats.
//!
//! Visualizes finite element meshes (FEA) and scalar fields (stress, temperature, pressure)
//! with colormap gradient heatmaps and colorbars.

mod abaqus;
mod cdb;
mod ensight;
mod gmsh;
mod lsdyna;
mod medit;
mod nastran;
mod openfoam;
mod plot3d;
mod su2;
mod tecplot;
mod unv;
mod vtk;
pub mod writer;

use std::collections::{HashMap, HashSet};
use std::io::Read;

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};
use crate::ir::{
    IDENTITY, LineCap, LineJoin, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
};
#[cfg(test)]
use gmsh::GmshByteOrder;
use gmsh::{
    gmsh_binary_header, parse_gmsh, parse_gmsh_binary_v22, parse_gmsh_binary_v40,
    parse_gmsh_binary_v41,
};
#[cfg(test)]
use vtk::{VtkByteOrder, VtkHeaderType, decode_vtk_base64, decode_vtk_binary_payload};
use vtk::{
    is_vtk_legacy_binary, parse_vtk, parse_vtk_binary, parse_vtk_xml, parse_vtk_xml_with_appended,
    prepare_vtk_xml_raw_appended,
};

const TARGET_PAGE_LONG_EDGE: f64 = 1200.0;
const MIN_PAGE_DIMENSION: f64 = 400.0;
const MAX_SIMULATION_POINTS: usize = 1_000_000;
const MAX_SIMULATION_CELLS: usize = 1_000_000;
const MAX_VTK_TOTAL_VALUES: usize = 16_000_000;
const MAX_VTK_RENDERED_PRIMITIVES: usize = 2_000_000;

#[derive(Clone, Debug)]
struct MeshNode {
    x: f64,
    y: f64,
    scalar: Option<f64>,
}

#[derive(Clone, Debug)]
struct MeshCell {
    node_ids: Vec<usize>,
    scalar: Option<f64>,
}

type SimulationParseOutput = (HashMap<usize, MeshNode>, Vec<MeshCell>, String, Vec<String>);

const MAX_ABAQUS_LINE_BYTES: usize = 1024 * 1024;
const MAX_ABAQUS_LINES: usize = 5_000_000;
const MAX_ABAQUS_PARTS: usize = 100_000;
const MAX_ABAQUS_INSTANCES: usize = 100_000;

#[derive(Clone, Copy, Debug)]
struct AbaqusElementTopology {
    node_count: usize,
    vtk_cell_type: usize,
    corner_count: usize,
}

#[derive(Default)]
struct AbaqusMesh {
    nodes: HashMap<usize, MeshNode>,
    z_coordinates: HashMap<usize, f64>,
    cells: Vec<MeshCell>,
    element_ids: HashSet<usize>,
}

struct AbaqusInstance {
    name: String,
    part_name: String,
    mesh: AbaqusMesh,
    translation: [f64; 3],
    rotation: Option<([f64; 3], [f64; 3], f64)>,
    position_line_count: usize,
}

#[derive(Clone, Copy)]
enum AbaqusSection {
    Ignore,
    Heading,
    Nodes,
    Elements(AbaqusElementTopology),
    InstancePosition,
}

pub(crate) fn convert<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let mut warnings = Vec::new();
    let mut bytes = Vec::new();
    Read::take(input, options.max_input_bytes.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > options.max_input_bytes {
        return Err(Error::LimitExceeded(format!(
            "Simulation file exceeds maximum limit of {}",
            options.max_input_bytes
        )));
    }
    let (nodes, cells, title) = if let Some((version, _, _)) = gmsh_binary_header(&bytes) {
        let (nodes, cells, title, gmsh_warnings) = if version == 2.2 {
            parse_gmsh_binary_v22(&bytes)?
        } else if (4.0..4.1).contains(&version) {
            parse_gmsh_binary_v40(&bytes)?
        } else if (4.1..4.2).contains(&version) {
            parse_gmsh_binary_v41(&bytes)?
        } else {
            return Err(Error::Unsupported(format!(
                "binary Gmsh MSH version {version} is unsupported; use binary MSH 2.2, 4.0, or 4.1"
            )));
        };
        warnings.extend(gmsh_warnings);
        (nodes, cells, title)
    } else if is_vtk_legacy_binary(&bytes) {
        let (nodes, cells, title, vtk_warnings) = parse_vtk_binary(&bytes, options.max_xml_events)?;
        warnings.extend(vtk_warnings);
        (nodes, cells, title)
    } else if let Some((xml, appended_range)) =
        prepare_vtk_xml_raw_appended(&bytes, options.max_xml_events)?
    {
        let (nodes, cells, title, vtk_warnings) = parse_vtk_xml_with_appended(
            &xml,
            options.max_xml_events,
            Some(&bytes[appended_range]),
        )?;
        warnings.extend(vtk_warnings);
        (nodes, cells, title)
    } else {
        let text = String::from_utf8(bytes).map_err(|error| {
            Error::Unsupported(format!(
                "binary simulation data is not supported by this renderer: {error}"
            ))
        })?;

        if text.contains("$MeshFormat") || text.contains("$Nodes") {
            let (nodes, cells, title, gmsh_warnings) = parse_gmsh(&text)?;
            warnings.extend(gmsh_warnings);
            (nodes, cells, title)
        } else if text.contains("<VTKFile") {
            let (nodes, cells, title, vtk_warnings) = parse_vtk_xml(&text, options.max_xml_events)?;
            warnings.extend(vtk_warnings);
            (nodes, cells, title)
        } else if text.starts_with("ply") || text.contains("format ascii") {
            parse_ply(&text)?
        } else {
            let (nodes, cells, title, vtk_warnings) = parse_vtk(&text, options.max_xml_events)?;
            warnings.extend(vtk_warnings);
            (nodes, cells, title)
        }
    };

    render_simulation((nodes, cells, title, warnings), sink)
}

pub(crate) fn convert_abaqus<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    abaqus::convert(input, options, sink)
}

pub(crate) fn looks_like_cdb_prefix(prefix: &[u8]) -> bool {
    cdb::looks_like_prefix(prefix)
}

pub(crate) fn convert_cdb<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    cdb::convert(input, options, sink)
}

pub(crate) fn convert_nastran<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    nastran::convert(input, options, sink)
}

pub(crate) fn convert_lsdyna<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    lsdyna::convert(input, options, sink)
}

pub(crate) fn convert_medit<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    medit::convert(input, options, sink)
}

pub(crate) fn looks_like_unv_prefix(prefix: &[u8]) -> bool {
    unv::looks_like_unv_prefix(prefix)
}

pub(crate) fn convert_unv<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    unv::convert(input, options, sink)
}

pub(crate) fn looks_like_su2_prefix(prefix: &[u8]) -> bool {
    su2::looks_like_prefix(prefix)
}

pub(crate) fn convert_su2<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    su2::convert(input, options, sink)
}

pub(crate) fn convert_openfoam(
    input: &std::path::Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    openfoam::convert(input, options, sink)
}

pub(crate) fn convert_tecplot<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    tecplot::convert(input, options, sink)
}

pub(crate) fn looks_like_tecplot_prefix(prefix: &[u8]) -> bool {
    tecplot::looks_like_prefix(prefix)
}

pub(crate) fn convert_ensight_case(
    path: &std::path::Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    ensight::convert_case(path, options, sink)
}

pub(crate) fn convert_ensight_geometry<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    ensight::convert_geometry(input, options, sink)
}

pub(crate) fn looks_like_ensight_prefix(prefix: &[u8]) -> bool {
    ensight::looks_like_prefix(prefix)
}

pub(crate) fn convert_plot3d<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    plot3d::convert(input, options, sink)
}

pub(crate) fn looks_like_plot3d_prefix(prefix: &[u8]) -> bool {
    plot3d::looks_like_prefix(prefix)
}

pub(super) struct SimulationViewport {
    min_x: f64,
    max_y: f64,
    span_w: f64,
    span_h: f64,
    plot_origin_x: f64,
    plot_origin_y: f64,
    plot_w: f64,
    plot_h: f64,
    page_w: f64,
    page_h: f64,
}

impl SimulationViewport {
    pub(super) fn new(min_x: f64, min_y: f64, max_x: f64, max_y: f64, has_scalars: bool) -> Self {
        let span_w = max_x - min_x;
        let span_h = max_y - min_y;
        let margin = 24.0;
        let legend_reserve = if has_scalars { 80.0 } else { 0.0 };
        let plot_long_edge =
            (TARGET_PAGE_LONG_EDGE - 2.0 * margin - legend_reserve).max(MIN_PAGE_DIMENSION);
        let max_span = span_w.max(span_h);
        let (plot_w, plot_h) = if max_span > 0.0 {
            if span_w >= span_h {
                (plot_long_edge, (span_h / span_w) * plot_long_edge)
            } else {
                ((span_w / span_h) * plot_long_edge, plot_long_edge)
            }
        } else {
            (1.0, 1.0)
        };
        let page_w = (plot_w + 2.0 * margin + legend_reserve).max(MIN_PAGE_DIMENSION);
        let page_h = (plot_h + 2.0 * margin).max(MIN_PAGE_DIMENSION);
        let plot_origin_x =
            margin + ((page_w - 2.0 * margin - legend_reserve - plot_w) * 0.5).max(0.0);
        let plot_origin_y = margin + ((page_h - 2.0 * margin - plot_h) * 0.5).max(0.0);
        Self {
            min_x,
            max_y,
            span_w,
            span_h,
            plot_origin_x,
            plot_origin_y,
            plot_w,
            plot_h,
            page_w,
            page_h,
        }
    }

    pub(super) fn map(&self, x: f64, y: f64) -> (f64, f64) {
        let sx = if self.span_w > 0.0 {
            self.plot_origin_x + ((x - self.min_x) / self.span_w) * self.plot_w
        } else {
            self.plot_origin_x + self.plot_w * 0.5
        };
        let sy = if self.span_h > 0.0 {
            self.plot_origin_y + ((self.max_y - y) / self.span_h) * self.plot_h
        } else {
            self.plot_origin_y + self.plot_h * 0.5
        };
        (sx, sy)
    }
}

fn render_simulation(
    (nodes, cells, title, mut warnings): SimulationParseOutput,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    if nodes.is_empty() {
        warnings.push("Simulation file contains no node coordinates".into());
    }
    let use_cell_scalars = cells.iter().any(|cell| cell.scalar.is_some());
    let has_node_scalars = nodes.values().any(|node| node.scalar.is_some());
    if use_cell_scalars && has_node_scalars {
        warnings.push(
            "both point and cell scalar arrays are present; the color map uses cell values".into(),
        );
    }

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut min_val = f64::INFINITY;
    let mut max_val = f64::NEG_INFINITY;

    for node in nodes.values() {
        if node.x < min_x {
            min_x = node.x;
        }
        if node.x > max_x {
            max_x = node.x;
        }
        if node.y < min_y {
            min_y = node.y;
        }
        if node.y > max_y {
            max_y = node.y;
        }
        if !use_cell_scalars && let Some(s) = node.scalar {
            if s < min_val {
                min_val = s;
            }
            if s > max_val {
                max_val = s;
            }
        }
    }

    for cell in &cells {
        if use_cell_scalars && let Some(s) = cell.scalar {
            if s < min_val {
                min_val = s;
            }
            if s > max_val {
                max_val = s;
            }
        }
    }

    let has_scalars = min_val < max_val && min_val.is_finite() && max_val.is_finite();
    let span_w = max_x - min_x;
    let span_h = max_y - min_y;
    if !span_w.is_finite() || !span_h.is_finite() || span_w < 0.0 || span_h < 0.0 {
        return Err(Error::InvalidInput(
            "simulation coordinate range exceeds the supported numeric range".into(),
        ));
    }
    let viewport = SimulationViewport::new(min_x, min_y, max_x, max_y, has_scalars);
    let page_w = viewport.page_w;
    let page_h = viewport.page_h;

    let mut page = Page::new(1, page_w, page_h, "simulation");
    page.title = title;

    let map_pt = |x: f64, y: f64| viewport.map(x, y);

    // Dark background for high-contrast engineering visualization
    page.nodes.push(Node::Path {
        id: "sim-background".into(),
        d: format!(
            "M 0 0 L {} 0 L {} {} L 0 {} Z",
            fmt_coord(page_w),
            fmt_coord(page_w),
            fmt_coord(page_h),
            fmt_coord(page_h)
        ),
        fill_rule: "nonzero".into(),
        fill: Paint::solid("#090d16"), // Deep navy/black
        stroke: Stroke::default(),
        transform: IDENTITY,
        clip_id: None,
        meta: SourceMeta {
            semantic_role: "simulation:background".into(),
            ..Default::default()
        },
    });

    let mesh_stroke = Stroke {
        paint: Paint::solid("#94a3b8"), // High-contrast slate wireframe
        width: 0.75,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        miter_limit: 4.0,
        dash_array: Vec::new(),
        dash_offset: 0.0,
    };

    let mut cell_nodes = Vec::new();

    for cell in cells {
        if cell.node_ids.len() < 2 {
            continue;
        }

        let mut pts = Vec::new();
        let mut node_scalar_mean = 0.0;
        let mut node_scalar_count = 0;

        for id in &cell.node_ids {
            if let Some(n) = nodes.get(id) {
                pts.push(map_pt(n.x, n.y));
                if let Some(s) = n.scalar {
                    node_scalar_count += 1;
                    let count = node_scalar_count as f64;
                    node_scalar_mean = node_scalar_mean * ((count - 1.0) / count) + s / count;
                }
            }
        }

        if pts.len() < 2 {
            continue;
        }

        let cell_val = if use_cell_scalars {
            cell.scalar
        } else if node_scalar_count > 0 {
            Some(node_scalar_mean)
        } else {
            None
        };

        let fill_paint = if let Some(val) = cell_val {
            let scalar_scale = min_val.abs().max(max_val.abs()).max(1.0);
            let normalized_min = min_val / scalar_scale;
            let normalized_range = (max_val / scalar_scale - normalized_min).max(1e-9);
            let t = ((val / scalar_scale - normalized_min) / normalized_range).clamp(0.0, 1.0);
            Paint::solid(jet_colormap(t))
        } else {
            Paint::solid("#1e293b") // Default solid slate
        };

        let mut d = String::new();
        for (i, p) in pts.iter().enumerate() {
            if i == 0 {
                d.push_str(&format!("M {} {}", fmt_coord(p.0), fmt_coord(p.1)));
            } else {
                d.push_str(&format!(" L {} {}", fmt_coord(p.0), fmt_coord(p.1)));
            }
        }
        if pts.len() > 2 {
            d.push_str(" Z");
        }

        cell_nodes.push(Node::Path {
            id: String::new(),
            d,
            fill_rule: "nonzero".into(),
            fill: if pts.len() > 2 {
                fill_paint.clone()
            } else {
                Paint::None
            },
            stroke: if pts.len() == 2 && cell_val.is_some() {
                Stroke {
                    paint: fill_paint.clone(),
                    width: 1.25,
                    ..mesh_stroke.clone()
                }
            } else {
                mesh_stroke.clone()
            },
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta::default(),
        });
    }

    if !cell_nodes.is_empty() {
        page.nodes.push(Node::Group {
            id: "mesh-cells".into(),
            nodes: cell_nodes,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta {
                semantic_role: "simulation:mesh".into(),
                ..Default::default()
            },
        });
    }

    // Render Colorbar Legend if scalar fields exist
    if has_scalars {
        let bar_x = page_w - 65.0;
        let bar_top = 80.0;
        let bar_bottom = page_h - 80.0;
        let bar_w = 16.0;
        let bar_h = bar_bottom - bar_top;
        let steps = 24;

        for s in 0..steps {
            let t0 = 1.0 - (s as f64 / steps as f64);
            let y_pos = bar_top + (s as f64 / steps as f64) * bar_h;
            let step_h = bar_h / steps as f64;
            let color = jet_colormap(t0);

            page.nodes.push(Node::Path {
                id: String::new(),
                d: format!(
                    "M {} {} H {} V {} H {} Z",
                    fmt_coord(bar_x),
                    fmt_coord(y_pos),
                    fmt_coord(bar_x + bar_w),
                    fmt_coord(y_pos + step_h + 0.5),
                    fmt_coord(bar_x)
                ),
                fill_rule: "nonzero".into(),
                fill: Paint::solid(color),
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta::default(),
            });
        }

        // Colorbar labels (Max and Min)
        page.nodes.push(Node::Text {
            id: "colorbar-max".into(),
            x: bar_x + bar_w + 6.0,
            y: bar_top + 10.0,
            runs: vec![TextRun {
                text: format!("{max_val:.2e}"),
                font_family: "monospace, monospace".into(),
                font_size: 11.0,
                bold: false,
                italic: false,
                fill: Paint::solid("#f8fafc"),
                baseline_shift: 0.0,
                glyph_x_offsets: Vec::new(),
                target_advance: None,
                underline: false,
                line_through: false,
            }],
            anchor: TextAnchor::Start,
            transform: IDENTITY,
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: None,
            meta: SourceMeta::default(),
        });

        page.nodes.push(Node::Text {
            id: "colorbar-min".into(),
            x: bar_x + bar_w + 6.0,
            y: bar_bottom,
            runs: vec![TextRun {
                text: format!("{min_val:.2e}"),
                font_family: "monospace, monospace".into(),
                font_size: 11.0,
                bold: false,
                italic: false,
                fill: Paint::solid("#f8fafc"),
                baseline_shift: 0.0,
                glyph_x_offsets: Vec::new(),
                target_advance: None,
                underline: false,
                line_through: false,
            }],
            anchor: TextAnchor::Start,
            transform: IDENTITY,
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: None,
            meta: SourceMeta::default(),
        });
    }

    sink.consume(page)?;
    Ok(warnings)
}

/// Computes RGB hex string using standard Jet/Rainbow colormap for t in [0.0, 1.0].
fn jet_colormap(t: f64) -> &'static str {
    // 16-step smooth jet colormap table
    const JET_TABLE: [&str; 16] = [
        "#000080", "#0000d0", "#0020ff", "#0070ff", "#00b0ff", "#00e0e0", "#00ff90", "#40ff40",
        "#90ff00", "#e0e000", "#ffb000", "#ff7000", "#ff2000", "#d00000", "#900000", "#600000",
    ];
    let idx = ((t * (JET_TABLE.len() - 1) as f64).round() as usize).min(JET_TABLE.len() - 1);
    JET_TABLE[idx]
}

fn vtk_cell_primitives(
    cell_type: usize,
    ids: &[usize],
    scalar: Option<f64>,
) -> Result<Vec<MeshCell>> {
    if cell_type == 1 || ids.len() < 2 {
        return Ok(Vec::new());
    }
    if matches!(cell_type, 3 | 21) {
        return Ok(vec![MeshCell {
            node_ids: vec![ids[0], ids[1]],
            scalar,
        }]);
    }
    if matches!(cell_type, 5 | 22) && ids.len() >= 3 {
        return Ok(vec![MeshCell {
            node_ids: ids[..3].to_vec(),
            scalar,
        }]);
    }
    if matches!(cell_type, 9 | 23) && ids.len() >= 4 {
        return Ok(vec![MeshCell {
            node_ids: ids[..4].to_vec(),
            scalar,
        }]);
    }
    if cell_type == 8 && ids.len() >= 4 {
        return Ok(vec![MeshCell {
            node_ids: vec![ids[0], ids[1], ids[3], ids[2]],
            scalar,
        }]);
    }
    let (edge_patterns, corner_count): (&[&[usize]], usize) = match cell_type {
        10 | 24 if ids.len() >= 4 => (&[&[0, 1], &[1, 2], &[2, 0], &[0, 3], &[1, 3], &[2, 3]], 4),
        12 | 25 if ids.len() >= 8 => (
            &[
                &[0, 1],
                &[1, 2],
                &[2, 3],
                &[3, 0],
                &[4, 5],
                &[5, 6],
                &[6, 7],
                &[7, 4],
                &[0, 4],
                &[1, 5],
                &[2, 6],
                &[3, 7],
            ],
            8,
        ),
        13 | 26 if ids.len() >= 6 => (
            &[
                &[0, 1],
                &[1, 2],
                &[2, 0],
                &[3, 4],
                &[4, 5],
                &[5, 3],
                &[0, 3],
                &[1, 4],
                &[2, 5],
            ],
            6,
        ),
        14 | 27 if ids.len() >= 5 => (
            &[
                &[0, 1],
                &[1, 2],
                &[2, 3],
                &[3, 0],
                &[0, 4],
                &[1, 4],
                &[2, 4],
                &[3, 4],
            ],
            5,
        ),
        _ => {
            return Ok(vec![MeshCell {
                node_ids: ids.to_vec(),
                scalar,
            }]);
        }
    };
    Ok(edge_patterns
        .iter()
        .map(|edge| MeshCell {
            node_ids: edge
                .iter()
                .map(|&index| ids[..corner_count][index])
                .collect(),
            scalar,
        })
        .collect())
}

fn parse_ply(text: &str) -> Result<(HashMap<usize, MeshNode>, Vec<MeshCell>, String)> {
    let mut nodes = HashMap::new();
    let mut cells = Vec::new();
    let mut title = "Stanford PLY Dataset".to_string();

    let mut num_verts = 0;
    let mut num_faces = 0;
    let in_header = true;
    let mut vert_props: Vec<String> = Vec::new();

    let mut lines = text.lines();

    for line in lines.by_ref() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        if in_header {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.is_empty() {
                continue;
            }
            if parts[0] == "comment" && parts.len() > 1 {
                title = parts[1..].join(" ");
            } else if parts[0] == "element" && parts.len() >= 3 {
                if parts[1] == "vertex" {
                    num_verts = parts[2].parse().unwrap_or(0);
                } else if parts[1] == "face" {
                    num_faces = parts[2].parse().unwrap_or(0);
                }
            } else if parts[0] == "property" && parts.len() >= 3 && num_faces == 0 {
                vert_props.push(parts[2].to_string());
            } else if line == "end_header" {
                break;
            }
        }
    }

    let x_idx = vert_props.iter().position(|p| p == "x").unwrap_or(0);
    let y_idx = vert_props.iter().position(|p| p == "y").unwrap_or(1);
    let z_idx = vert_props.iter().position(|p| p == "z").unwrap_or(2);

    for idx in 0..num_verts {
        if let Some(line) = lines.next() {
            let nums: Vec<f64> = line
                .split_whitespace()
                .filter_map(|s| s.parse().ok())
                .collect();
            if nums.len() > y_idx {
                let x = nums.get(x_idx).copied().unwrap_or(0.0);
                let y = nums.get(y_idx).copied().unwrap_or(0.0);
                let z = nums.get(z_idx).copied().unwrap_or(0.0);
                let proj_x = (x - y) * 0.8660254;
                let proj_y = (x + y) * 0.5 - z;
                nodes.insert(
                    idx,
                    MeshNode {
                        x: proj_x,
                        y: proj_y,
                        scalar: None,
                    },
                );
            }
        }
    }

    for _ in 0..num_faces {
        if let Some(line) = lines.next() {
            let parts: Vec<usize> = line
                .split_whitespace()
                .filter_map(|s| s.parse().ok())
                .collect();
            if parts.len() >= 2 {
                let count = parts[0];
                let node_ids = parts[1..=count.min(parts.len() - 1)].to_vec();
                cells.push(MeshCell {
                    node_ids,
                    scalar: None,
                });
            }
        }
    }

    Ok((nodes, cells, title))
}

fn fmt_coord(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    let rounded = (v * 1000.0).round() / 1000.0;
    if rounded.fract().abs() < 1e-6 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded}")
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use flate2::write::ZlibEncoder;

    use super::*;
    use std::io::{Cursor, Write};

    fn vtu_binary_fixture(compress: bool, appended: bool) -> String {
        let mut arrays: Vec<(&str, &str, Vec<u8>)> = Vec::new();
        let mut points = Vec::new();
        for value in [
            0.0f32, 0.0, 0.0, 100.0, 0.0, 0.0, 100.0, 100.0, 0.0, 0.0, 100.0, 0.0,
        ] {
            points.extend_from_slice(&value.to_le_bytes());
        }
        arrays.push(("Float32", "Points", points));
        let mut point_scalars = Vec::new();
        for value in [10.0f32, 20.0, 30.0, 40.0] {
            point_scalars.extend_from_slice(&value.to_le_bytes());
        }
        arrays.push(("Float32", "temperature", point_scalars));
        let mut cell_scalars = Vec::new();
        for value in [2.0f32, 8.0] {
            cell_scalars.extend_from_slice(&value.to_le_bytes());
        }
        arrays.push(("Float32", "stress", cell_scalars));
        let mut connectivity = Vec::new();
        for value in [0i32, 1, 2, 0, 2, 3] {
            connectivity.extend_from_slice(&value.to_le_bytes());
        }
        arrays.push(("Int32", "connectivity", connectivity));
        let mut offsets = Vec::new();
        for value in [3i32, 6] {
            offsets.extend_from_slice(&value.to_le_bytes());
        }
        arrays.push(("Int32", "offsets", offsets));
        arrays.push(("UInt8", "types", vec![5, 5]));

        let encode = |bytes: &[u8]| {
            if !compress {
                let mut result = Vec::new();
                result.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                result.extend_from_slice(bytes);
                return result;
            }
            let mut encoder = ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(bytes).unwrap();
            let compressed = encoder.finish().unwrap();
            let mut result = Vec::new();
            result.extend_from_slice(&1u32.to_le_bytes());
            result.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            result.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            result.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            result.extend_from_slice(&compressed);
            result
        };

        let mut appended_bytes = Vec::new();
        let mut arrays_xml = String::new();
        let mut cell_arrays_xml = String::new();
        for (type_name, name, raw) in arrays {
            let values = encode(&raw);
            let (format, encoded_value) = if appended {
                let offset = appended_bytes.len();
                appended_bytes.extend_from_slice(&values);
                (format!("appended\" offset=\"{offset}"), String::new())
            } else {
                ("binary".to_owned(), BASE64_STANDARD.encode(&values))
            };
            match name {
                "Points" => arrays_xml.push_str(&format!(
                    "<Points><DataArray type=\"{type_name}\" NumberOfComponents=\"3\" format=\"{format}\">{encoded_value}</DataArray></Points>"
                )),
                "connectivity" | "offsets" | "types" => cell_arrays_xml.push_str(&format!(
                    "<DataArray type=\"{type_name}\" Name=\"{name}\" format=\"{format}\">{encoded_value}</DataArray>"
                )),
                "temperature" => arrays_xml.push_str(&format!(
                    "<PointData Scalars=\"temperature\"><DataArray type=\"{type_name}\" Name=\"{name}\" format=\"{format}\">{encoded_value}</DataArray></PointData>"
                )),
                "stress" => arrays_xml.push_str(&format!(
                    "<CellData Scalars=\"stress\"><DataArray type=\"{type_name}\" Name=\"{name}\" format=\"{format}\">{encoded_value}</DataArray></CellData>"
                )),
                _ => unreachable!(),
            }
        }
        arrays_xml.push_str(&format!("<Cells>{cell_arrays_xml}</Cells>"));
        let compressor = if compress {
            " compressor=\"vtkZLibDataCompressor\""
        } else {
            ""
        };
        if appended {
            format!(
                "<VTKFile type=\"UnstructuredGrid\" byte_order=\"LittleEndian\" header_type=\"UInt32\"{compressor}><UnstructuredGrid><Piece NumberOfPoints=\"4\" NumberOfCells=\"2\">{arrays_xml}</Piece></UnstructuredGrid><AppendedData encoding=\"base64\">_{}</AppendedData></VTKFile>",
                BASE64_STANDARD.encode(appended_bytes)
            )
        } else {
            format!(
                "<VTKFile type=\"UnstructuredGrid\" byte_order=\"LittleEndian\" header_type=\"UInt32\"{compressor}><UnstructuredGrid><Piece NumberOfPoints=\"4\" NumberOfCells=\"2\">{arrays_xml}<Cells/></Piece></UnstructuredGrid></VTKFile>"
            )
        }
    }

    fn vtu_raw_appended_fixture(compress: bool) -> Vec<u8> {
        let xml = vtu_binary_fixture(compress, true);
        let payload_marker = "<AppendedData encoding=\"base64\">_";
        let underscore_index = xml.find(payload_marker).unwrap() + payload_marker.len() - 1;
        let payload_end =
            xml[underscore_index..].find("</AppendedData>").unwrap() + underscore_index;
        let mut payload =
            decode_vtk_base64(&xml[underscore_index..payload_end], "AppendedData").unwrap();
        // Raw payloads are arbitrary bytes and can contain strings that look like XML tags.
        payload.extend_from_slice(&[0, 0xff]);
        payload.extend_from_slice(b"</AppendedData>payload bytes");
        payload.push(0);
        let mut bytes = xml.as_bytes()[..underscore_index + 1].to_vec();
        bytes.extend_from_slice(&payload);
        bytes.extend_from_slice(xml.as_bytes()[payload_end..].as_ref());
        let encoded_marker = b"encoding=\"base64\"";
        let encoding_start = bytes
            .windows(encoded_marker.len())
            .position(|window| window == encoded_marker)
            .unwrap();
        bytes.splice(
            encoding_start..encoding_start + encoded_marker.len(),
            b"encoding=\"raw\"".iter().copied(),
        );
        bytes
    }

    fn vtk_legacy_binary_unstructured_fixture() -> Vec<u8> {
        let mut bytes = b"# vtk DataFile Version 3.0\nBinary legacy mesh\nBINARY\nDATASET UNSTRUCTURED_GRID\nPOINTS 4 float\n".to_vec();
        for value in [
            0.0f32, 0.0, 0.0, 100.0, 0.0, 0.0, 100.0, 100.0, 0.0, 0.0, 100.0, 0.0,
        ] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(b"\nCELLS 2 8\n");
        for value in [3i32, 0, 1, 2, 3, 0, 2, 3] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(b"\nCELL_TYPES 2\n");
        for value in [5i32, 5] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(b"\nPOINT_DATA 4\nVECTORS velocity float\n");
        for value in [
            1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0,
        ] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(b"\nSCALARS temperature float\nLOOKUP_TABLE default\n");
        for value in [10.0f32, 20.0, 30.0, 40.0] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(b"\nCELL_DATA 2\nSCALARS stress float\nLOOKUP_TABLE default\n");
        for value in [2.0f32, 8.0] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes
    }

    fn vtk_legacy_binary_polydata_fixture() -> Vec<u8> {
        let mut bytes = b"# vtk DataFile Version 3.0\nBinary PolyData\nBINARY\nDATASET POLYDATA\nPOINTS 4 float\n".to_vec();
        for value in [
            0.0f32, 0.0, 0.0, 100.0, 0.0, 0.0, 100.0, 100.0, 0.0, 0.0, 100.0, 0.0,
        ] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(b"\nLINES 1 3\n");
        for value in [2i32, 0, 1] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(b"\nPOLYGONS 1 4\n");
        for value in [3i32, 0, 2, 3] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(b"\nCELL_DATA 2\nSCALARS value float\nLOOKUP_TABLE default\n");
        for value in [3.0f32, 9.0] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes
    }

    struct DummySink(pub Vec<Page>);
    impl PageConsumer for DummySink {
        fn consume(&mut self, page: Page) -> Result<()> {
            self.0.push(page);
            Ok(())
        }
    }

    fn gmsh_v22_binary_fixture(order: GmshByteOrder) -> Vec<u8> {
        let mut bytes = b"$MeshFormat\n2.2 1 8\n".to_vec();
        let append_i32 = |output: &mut Vec<u8>, value: i32| match order {
            GmshByteOrder::Little => output.extend_from_slice(&value.to_le_bytes()),
            GmshByteOrder::Big => output.extend_from_slice(&value.to_be_bytes()),
        };
        let append_f64 = |output: &mut Vec<u8>, value: f64| match order {
            GmshByteOrder::Little => output.extend_from_slice(&value.to_le_bytes()),
            GmshByteOrder::Big => output.extend_from_slice(&value.to_be_bytes()),
        };

        append_i32(&mut bytes, 1);
        bytes.extend_from_slice(b"\n$EndMeshFormat\n$Nodes\n4\n");
        for (tag, x, y) in [
            (1, 0.0, 0.0),
            (2, 50.0, 0.0),
            (3, 50.0, 50.0),
            (4, 0.0, 50.0),
        ] {
            append_i32(&mut bytes, tag);
            append_f64(&mut bytes, x);
            append_f64(&mut bytes, y);
            append_f64(&mut bytes, 0.0);
        }
        bytes.extend_from_slice(b"\n$EndNodes\n$Elements\n2\n");
        for nodes in [[1, 2, 3], [1, 3, 4]] {
            append_i32(&mut bytes, 2); // triangle block
            append_i32(&mut bytes, 1); // one element
            append_i32(&mut bytes, 2); // physical and elementary tags
            append_i32(
                &mut bytes,
                if nodes[0] == 1 && nodes[1] == 2 { 1 } else { 2 },
            );
            append_i32(&mut bytes, 7);
            append_i32(&mut bytes, 1);
            for node in nodes {
                append_i32(&mut bytes, node);
            }
        }
        bytes.extend_from_slice(
            b"\n$EndElements\n$NodeData\n1\n\"Temperature\"\n1\n0.0\n3\n0\n1\n4\n",
        );
        for (tag, value) in [(1, 10.0), (2, 20.0), (3, 30.0), (4, 40.0)] {
            append_i32(&mut bytes, tag);
            append_f64(&mut bytes, value);
        }
        bytes.extend_from_slice(
            b"\n$EndNodeData\n$ElementData\n1\n\"Stress\"\n1\n0.0\n3\n0\n1\n2\n",
        );
        for (tag, value) in [(1, 2.0), (2, 8.0)] {
            append_i32(&mut bytes, tag);
            append_f64(&mut bytes, value);
        }
        bytes.extend_from_slice(b"\n$EndElementData\n");
        bytes
    }

    fn write_gmsh_test_i32(bytes: &mut Vec<u8>, order: GmshByteOrder, value: i32) {
        match order {
            GmshByteOrder::Little => bytes.extend_from_slice(&value.to_le_bytes()),
            GmshByteOrder::Big => bytes.extend_from_slice(&value.to_be_bytes()),
        }
    }

    fn write_gmsh_test_size(bytes: &mut Vec<u8>, order: GmshByteOrder, width: usize, value: u64) {
        match width {
            4 => {
                let value = u32::try_from(value).unwrap();
                match order {
                    GmshByteOrder::Little => bytes.extend_from_slice(&value.to_le_bytes()),
                    GmshByteOrder::Big => bytes.extend_from_slice(&value.to_be_bytes()),
                }
            }
            8 => match order {
                GmshByteOrder::Little => bytes.extend_from_slice(&value.to_le_bytes()),
                GmshByteOrder::Big => bytes.extend_from_slice(&value.to_be_bytes()),
            },
            _ => unreachable!(),
        }
    }

    fn write_gmsh_test_f64(bytes: &mut Vec<u8>, order: GmshByteOrder, value: f64) {
        match order {
            GmshByteOrder::Little => bytes.extend_from_slice(&value.to_le_bytes()),
            GmshByteOrder::Big => bytes.extend_from_slice(&value.to_be_bytes()),
        }
    }

    fn gmsh_v41_binary_fixture(
        order: GmshByteOrder,
        size_t_width: usize,
        include_entities: bool,
        include_data: bool,
    ) -> Vec<u8> {
        let mut bytes = format!("$MeshFormat\n4.1 1 {size_t_width}\n").into_bytes();
        write_gmsh_test_i32(&mut bytes, order, 1);
        bytes.extend_from_slice(b"\n$EndMeshFormat\n");

        if include_entities {
            bytes.extend_from_slice(b"$Entities\n");
            for count in [1, 0, 1, 0] {
                write_gmsh_test_size(&mut bytes, order, size_t_width, count);
            }
            write_gmsh_test_i32(&mut bytes, order, 1);
            for value in [0.0, 0.0, 0.0] {
                write_gmsh_test_f64(&mut bytes, order, value);
            }
            write_gmsh_test_size(&mut bytes, order, size_t_width, 0);
            write_gmsh_test_i32(&mut bytes, order, 1);
            for value in [0.0, 0.0, 0.0, 1.0, 1.0, 0.0] {
                write_gmsh_test_f64(&mut bytes, order, value);
            }
            write_gmsh_test_size(&mut bytes, order, size_t_width, 0);
            write_gmsh_test_size(&mut bytes, order, size_t_width, 0);
            bytes.extend_from_slice(b"\n$EndEntities\n");
        }

        bytes.extend_from_slice(b"$Nodes\n");
        for value in [1, 4, 1, 4] {
            write_gmsh_test_size(&mut bytes, order, size_t_width, value);
        }
        write_gmsh_test_i32(&mut bytes, order, 2);
        write_gmsh_test_i32(&mut bytes, order, 1);
        write_gmsh_test_i32(&mut bytes, order, 0);
        write_gmsh_test_size(&mut bytes, order, size_t_width, 4);
        for tag in 1..=4 {
            write_gmsh_test_size(&mut bytes, order, size_t_width, tag);
        }
        for [x, y, z] in [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ] {
            for value in [x, y, z] {
                write_gmsh_test_f64(&mut bytes, order, value);
            }
        }
        bytes.extend_from_slice(b"\n$EndNodes\n$Elements\n");
        for value in [1, 2, 1, 2] {
            write_gmsh_test_size(&mut bytes, order, size_t_width, value);
        }
        write_gmsh_test_i32(&mut bytes, order, 2);
        write_gmsh_test_i32(&mut bytes, order, 1);
        write_gmsh_test_i32(&mut bytes, order, 2);
        write_gmsh_test_size(&mut bytes, order, size_t_width, 2);
        for (tag, node_tags) in [(1u64, [1u64, 2, 3]), (2, [1, 3, 4])] {
            write_gmsh_test_size(&mut bytes, order, size_t_width, tag);
            for node_tag in node_tags {
                write_gmsh_test_size(&mut bytes, order, size_t_width, node_tag);
            }
        }
        bytes.extend_from_slice(b"\n$EndElements\n");

        if include_data {
            bytes.extend_from_slice(b"$NodeData\n1\n\"Temperature\"\n1\n0.0\n3\n0\n1\n4\n");
            for (tag, value) in [(1, 10.0), (2, 20.0), (3, 30.0), (4, 40.0)] {
                write_gmsh_test_i32(&mut bytes, order, tag);
                write_gmsh_test_f64(&mut bytes, order, value);
            }
            bytes.extend_from_slice(
                b"\n$EndNodeData\n$ElementData\n1\n\"Stress\"\n1\n0.0\n3\n0\n1\n2\n",
            );
            for (tag, value) in [(1, 2.0), (2, 8.0)] {
                write_gmsh_test_i32(&mut bytes, order, tag);
                write_gmsh_test_f64(&mut bytes, order, value);
            }
            bytes.extend_from_slice(b"\n$EndElementData\n");
        }
        bytes
    }

    fn gmsh_v40_binary_fixture(order: GmshByteOrder, unsigned_long_width: usize) -> Vec<u8> {
        let mut bytes = b"$MeshFormat\n4.0 1 8\n".to_vec();
        write_gmsh_test_i32(&mut bytes, order, 1);
        bytes.extend_from_slice(b"\n$EndMeshFormat\n$Entities\n");
        for count in [1, 0, 1, 0] {
            write_gmsh_test_size(&mut bytes, order, unsigned_long_width, count);
        }
        // MSH 4.0 writes a six-value bounding box for point entities too.
        write_gmsh_test_i32(&mut bytes, order, 1);
        for value in [0.0, 0.0, 0.0, 0.0, 0.0, 0.0] {
            write_gmsh_test_f64(&mut bytes, order, value);
        }
        write_gmsh_test_size(&mut bytes, order, unsigned_long_width, 0);
        write_gmsh_test_i32(&mut bytes, order, 1);
        for value in [0.0, 0.0, 0.0, 1.0, 1.0, 0.0] {
            write_gmsh_test_f64(&mut bytes, order, value);
        }
        write_gmsh_test_size(&mut bytes, order, unsigned_long_width, 0);
        write_gmsh_test_size(&mut bytes, order, unsigned_long_width, 0);
        bytes.extend_from_slice(b"\n$EndEntities\n$Nodes\n");
        write_gmsh_test_size(&mut bytes, order, unsigned_long_width, 1);
        write_gmsh_test_size(&mut bytes, order, unsigned_long_width, 4);
        for value in [1, 2, 0] {
            write_gmsh_test_i32(&mut bytes, order, value);
        }
        write_gmsh_test_size(&mut bytes, order, unsigned_long_width, 4);
        for (tag, [x, y, z]) in [
            (1, [0.0, 0.0, 0.0]),
            (2, [100.0, 0.0, 0.0]),
            (3, [100.0, 100.0, 0.0]),
            (4, [0.0, 100.0, 0.0]),
        ] {
            write_gmsh_test_i32(&mut bytes, order, tag);
            for coordinate in [x, y, z] {
                write_gmsh_test_f64(&mut bytes, order, coordinate);
            }
        }
        bytes.extend_from_slice(b"\n$EndNodes\n$Elements\n");
        write_gmsh_test_size(&mut bytes, order, unsigned_long_width, 1);
        write_gmsh_test_size(&mut bytes, order, unsigned_long_width, 2);
        for value in [1, 2, 2] {
            write_gmsh_test_i32(&mut bytes, order, value);
        }
        write_gmsh_test_size(&mut bytes, order, unsigned_long_width, 2);
        for (tag, node_tags) in [(1, [1, 2, 3]), (2, [1, 3, 4])] {
            write_gmsh_test_i32(&mut bytes, order, tag);
            for node_tag in node_tags {
                write_gmsh_test_i32(&mut bytes, order, node_tag);
            }
        }
        bytes.extend_from_slice(
            b"\n$EndElements\n$NodeData\n1\n\"Temperature\"\n1\n0.0\n3\n0\n1\n4\n",
        );
        for (tag, value) in [(1, 10.0), (2, 20.0), (3, 30.0), (4, 40.0)] {
            write_gmsh_test_i32(&mut bytes, order, tag);
            write_gmsh_test_f64(&mut bytes, order, value);
        }
        bytes.extend_from_slice(
            b"\n$EndNodeData\n$ElementData\n1\n\"Stress\"\n1\n0.0\n3\n0\n1\n2\n",
        );
        for (tag, value) in [(1, 2.0), (2, 8.0)] {
            write_gmsh_test_i32(&mut bytes, order, tag);
            write_gmsh_test_f64(&mut bytes, order, value);
        }
        bytes.extend_from_slice(b"\n$EndElementData\n");
        bytes
    }

    #[test]
    fn parses_gmsh_mesh() {
        let msh = r#"$MeshFormat
2.2 0 8
$EndMeshFormat
$Nodes
4
1 0.0 0.0 0.0
2 50.0 0.0 0.0
3 50.0 50.0 0.0
4 0.0 50.0 0.0
$EndNodes
$Elements
2
1 2 2 0 1 1 2 3
2 2 2 0 1 1 3 4
$EndElements
"#;
        let mut sink = DummySink(Vec::new());
        let options = ConvertOptions::default();
        let warnings = convert(Cursor::new(msh), &options, &mut sink).expect("convert gmsh");
        assert!(warnings.is_empty());
        assert_eq!(sink.0.len(), 1);
        let page = &sink.0[0];
        assert_eq!(page.source_format, "simulation");
        assert!(page.nodes.len() >= 2);
    }

    #[test]
    fn parses_gmsh_v41_ascii_block_mesh() {
        let msh = r#"$MeshFormat
4.1 0 8
$EndMeshFormat
$Nodes
1 6 1 6
2 1 0 6
1
2
3
4
5
6
0 0 0
1 0 0
1 1 0
0 1 0
2 0 0
2 1 0
$EndNodes
$Elements
1 2 1 2
2 1 3 2
1 1 2 3 4
2 2 5 6 3
$EndElements
$NodeData
1
"Temperature"
1
0.0
3
0
1
6
1 10.0
2 20.0
3 30.0
4 40.0
5 50.0
6 60.0
$EndNodeData
$ElementData
1
"Strain"
1
0.0
3
0
1
2
1 2.0
2 8.0
$EndElementData
"#;
        let (nodes, cells, title, warnings) = parse_gmsh(msh).unwrap();
        assert_eq!(title, "Gmsh MSH 4.1 FEA Mesh: Temperature / Strain");
        assert_eq!(nodes.len(), 6);
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[0].node_ids, vec![1, 2, 3, 4]);
        assert_eq!(nodes.get(&4).unwrap().scalar, Some(40.0));
        assert_eq!(cells[1].scalar, Some(8.0));
        assert!(warnings.is_empty());
    }

    #[test]
    fn parses_gmsh_v40_interleaved_nodes_and_swapped_entity_fields() {
        let msh = r#"$MeshFormat
4.0 0 8
$EndMeshFormat
$Nodes
1 4
1 2 0 4
10 0 0 0
20 50 0 0
30 50 50 0
40 0 50 0
$EndNodes
$Elements
1 2
1 2 2 2
100 10 20 30
200 10 30 40
$EndElements
$NodeData
1
"Temperature"
1
0.0
3
0
1
4
10 1.0
20 2.0
30 3.0
40 4.0
$EndNodeData
$ElementData
1
"Stress"
1
0.0
3
0
1
2
100 5.0
200 9.0
$EndElementData
"#;
        let (nodes, cells, title, warnings) = parse_gmsh(msh).unwrap();
        assert_eq!(title, "Gmsh MSH 4.0 FEA Mesh: Temperature / Stress");
        assert_eq!(nodes.len(), 4);
        assert_eq!(nodes.get(&40).unwrap().scalar, Some(4.0));
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[0].node_ids, vec![10, 20, 30]);
        assert_eq!(cells[1].scalar, Some(9.0));
        assert!(warnings.is_empty());
    }

    #[test]
    fn parses_gmsh_v41_volume_cell_as_wireframe_edges() {
        let msh = r#"$MeshFormat
4.1 0 8
$EndMeshFormat
$Nodes
1 4 1 4
3 1 0 4
1 2 3 4
0 0 0
1 0 0
0 1 0
0 0 1
$EndNodes
$Elements
1 1 1 1
3 1 4 1
1 1 2 3 4
$EndElements
"#;
        let (nodes, cells, _, warnings) = parse_gmsh(msh).unwrap();
        assert_eq!(nodes.len(), 4);
        assert_eq!(cells.len(), 6);
        assert!(cells.iter().all(|cell| cell.node_ids.len() == 2));
        assert!(warnings.is_empty());
    }

    #[test]
    fn refuses_binary_gmsh_without_attempting_text_recovery() {
        let msh = "$MeshFormat\n4.1 1 8\n$EndMeshFormat\n";
        assert!(matches!(parse_gmsh(msh), Err(Error::Unsupported(_))));
    }

    #[test]
    fn parses_binary_gmsh_v22_little_and_big_endian_meshes_and_fields() {
        for order in [GmshByteOrder::Little, GmshByteOrder::Big] {
            let bytes = gmsh_v22_binary_fixture(order);
            assert!(gmsh_binary_header(&bytes).is_some());
            let (nodes, cells, title, warnings) = parse_gmsh_binary_v22(&bytes).unwrap();
            assert_eq!(nodes.len(), 4);
            assert_eq!(nodes.get(&4).unwrap().scalar, Some(40.0));
            assert_eq!(cells.len(), 2);
            assert_eq!(cells[0].scalar, Some(2.0));
            assert_eq!(cells[1].scalar, Some(8.0));
            assert!(title.contains("Temperature / Stress"));
            assert!(warnings.is_empty());

            let mut no_trailing_newline = bytes.clone();
            no_trailing_newline.pop();
            assert!(parse_gmsh_binary_v22(&no_trailing_newline).is_ok());

            let mut sink = DummySink(Vec::new());
            let warnings =
                convert(Cursor::new(bytes), &ConvertOptions::default(), &mut sink).unwrap();
            assert!(
                warnings
                    .iter()
                    .any(|warning| warning.contains("color map uses cell values"))
            );
            assert_eq!(sink.0.len(), 1);
        }
    }

    #[test]
    fn parses_binary_gmsh_v41_blocks_entities_fields_and_size_t_widths() {
        for (order, size_t_width) in [
            (GmshByteOrder::Little, 8),
            (GmshByteOrder::Big, 8),
            (GmshByteOrder::Little, 4),
        ] {
            let bytes = gmsh_v41_binary_fixture(order, size_t_width, true, true);
            assert_eq!(gmsh_binary_header(&bytes).unwrap().0, 4.1);
            let (nodes, cells, title, warnings) = parse_gmsh_binary_v41(&bytes).unwrap();
            assert_eq!(nodes.len(), 4);
            assert_eq!(nodes.get(&4).unwrap().scalar, Some(40.0));
            assert_eq!(cells.len(), 2);
            assert_eq!(cells[0].node_ids, vec![1, 2, 3]);
            assert_eq!(cells[1].scalar, Some(8.0));
            assert_eq!(title, "Gmsh MSH 4.1 Binary FEA Mesh: Temperature / Stress");
            assert!(warnings.is_empty());

            let mut sink = DummySink(Vec::new());
            let warnings = convert(
                Cursor::new(bytes.clone()),
                &ConvertOptions::default(),
                &mut sink,
            )
            .unwrap();
            assert!(
                warnings
                    .iter()
                    .any(|warning| warning.contains("both point and cell"))
            );
            assert_eq!(sink.0.len(), 1);

            let mut truncated = bytes;
            truncated.truncate(truncated.len() - 3);
            assert!(matches!(
                parse_gmsh_binary_v41(&truncated),
                Err(Error::InvalidInput(_))
            ));
        }
    }

    #[test]
    fn parses_binary_gmsh_v40_mixed_records_with_both_endiannesses_and_word_widths() {
        for order in [GmshByteOrder::Little, GmshByteOrder::Big] {
            for width in [4, 8] {
                let bytes = gmsh_v40_binary_fixture(order, width);
                assert_eq!(gmsh_binary_header(&bytes).unwrap().0, 4.0);
                let (nodes, cells, title, warnings) = parse_gmsh_binary_v40(&bytes).unwrap();
                assert_eq!(nodes.len(), 4);
                assert_eq!(nodes[&1].scalar, Some(10.0));
                assert_eq!(cells.len(), 2);
                assert_eq!(cells[1].scalar, Some(8.0));
                assert!(title.contains("Temperature"));
                assert!(warnings.is_empty());

                let mut sink = DummySink(Vec::new());
                convert(Cursor::new(bytes), &ConvertOptions::default(), &mut sink).unwrap();
                assert_eq!(sink.0.len(), 1);
            }
        }
    }

    #[test]
    fn enforces_binary_gmsh_limits_and_rejects_truncated_or_newer_binary_meshes() {
        let fixture = gmsh_v22_binary_fixture(GmshByteOrder::Little);
        assert!(matches!(
            parse_gmsh_binary_v22(&fixture[..fixture.len() - 5]),
            Err(Error::InvalidInput(_))
        ));

        let mut oversized = b"$MeshFormat\n2.2 1 8\n".to_vec();
        oversized.extend_from_slice(&1i32.to_le_bytes());
        oversized.extend_from_slice(b"\n$EndMeshFormat\n$Nodes\n1000001\n");
        assert!(matches!(
            parse_gmsh_binary_v22(&oversized),
            Err(Error::LimitExceeded(_))
        ));

        let mut binary_v41 = b"$MeshFormat\n4.1 1 8\n".to_vec();
        binary_v41.extend_from_slice(&1i32.to_le_bytes());
        binary_v41.extend_from_slice(b"\n$EndMeshFormat\n");
        assert!(matches!(
            parse_gmsh_binary_v22(&binary_v41),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn maps_multicomponent_gmsh_node_data_to_magnitude_with_a_warning() {
        let msh = r#"$MeshFormat
2.2 0 8
$EndMeshFormat
$Nodes
3
1 0 0 0
2 1 0 0
3 0 1 0
$EndNodes
$Elements
1
1 2 0 1 2 3
$EndElements
$NodeData
1
"Displacement"
1
0.0
3
0
3
3
1 1 2 2
2 3 4 0
3 0 0 5
$EndNodeData
"#;
        let (nodes, _, title, warnings) = parse_gmsh(msh).unwrap();
        assert_eq!(title, "Gmsh FEA Mesh: Displacement");
        assert_eq!(nodes.get(&1).unwrap().scalar, Some(3.0));
        assert_eq!(nodes.get(&2).unwrap().scalar, Some(5.0));
        assert_eq!(nodes.get(&3).unwrap().scalar, Some(5.0));
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("Euclidean magnitude"))
        );
    }

    #[test]
    fn colors_point_scalars_on_line_mesh_edges() {
        let msh = r#"$MeshFormat
2.2 0 8
$EndMeshFormat
$Nodes
3
1 0 0 0
2 100 0 0
3 100 100 0
$EndNodes
$Elements
2
1 1 0 1 2
2 1 0 2 3
$EndElements
$NodeData
1
"Temperature"
1
0.0
3
0
1
3
1 0.0
2 5.0
3 10.0
$EndNodeData
"#;
        let mut sink = DummySink(Vec::new());
        let warnings = convert(Cursor::new(msh), &ConvertOptions::default(), &mut sink).unwrap();
        assert!(warnings.is_empty());
        let colors = mesh_stroke_colors(&sink.0[0]);
        assert_eq!(colors.len(), 2);
        assert!(!colors.contains("#334155"));
    }

    #[test]
    fn colors_cell_scalars_on_volume_wireframe_edges() {
        let msh = r#"$MeshFormat
2.2 0 8
$EndMeshFormat
$Nodes
5
1 0 0 0
2 100 0 0
3 0 100 0
4 0 0 100
5 100 100 100
$EndNodes
$Elements
2
1 4 0 1 2 3 4
2 4 0 2 3 4 5
$EndElements
$ElementData
1
"Stress"
1
0.0
3
0
1
2
1 0.0
2 10.0
$EndElementData
"#;
        let mut sink = DummySink(Vec::new());
        let warnings = convert(Cursor::new(msh), &ConvertOptions::default(), &mut sink).unwrap();
        assert!(warnings.is_empty());
        let colors = mesh_stroke_colors(&sink.0[0]);
        assert_eq!(colors.len(), 2);
        assert!(!colors.contains("#334155"));
    }

    fn mesh_stroke_colors(page: &Page) -> HashSet<String> {
        page.nodes
            .iter()
            .find_map(|node| match node {
                Node::Group { id, nodes, .. } if id == "mesh-cells" => Some(nodes),
                _ => None,
            })
            .unwrap()
            .iter()
            .filter_map(|node| match node {
                Node::Path {
                    stroke:
                        Stroke {
                            paint: Paint::Solid { color, .. },
                            ..
                        },
                    ..
                } => Some(color.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn parses_vtk_with_scalars_and_colorbar() {
        let vtk = r#"# vtk DataFile Version 3.0
Stress Field Simulation
ASCII
DATASET UNSTRUCTURED_GRID
POINTS 4 float
0.0 0.0 0.0
100.0 0.0 0.0
100.0 100.0 0.0
0.0 100.0 0.0
CELLS 2 8
3 0 1 2
3 0 2 3
CELL_TYPES 2
5
5
POINT_DATA 4
SCALARS von_mises float 1
LOOKUP_TABLE default
10.0 50.0 120.0 200.0
"#;
        let mut sink = DummySink(Vec::new());
        let options = ConvertOptions::default();
        let warnings = convert(Cursor::new(vtk), &options, &mut sink).expect("convert vtk");
        assert!(warnings.is_empty());
        assert_eq!(sink.0.len(), 1);
        let page = &sink.0[0];
        assert_eq!(page.source_format, "simulation");
        // Colorbar nodes must be present
        assert!(page.nodes.iter().any(|n| match n {
            Node::Text { id, .. } => id == "colorbar-max",
            _ => false,
        }));
    }

    #[test]
    fn parses_legacy_vtk_polydata_cells_and_point_and_cell_scalars() {
        let vtk = r#"# vtk DataFile Version 3.0
PolyData scalar test
ASCII
DATASET POLYDATA
POINTS 5 float
0 0 0
100 0 0
100 100 0
0 100 0
50 50 0
VERTICES 1 2
1 4
LINES 1 3
2 0 1
POLYGONS 1 4
3 0 1 4
TRIANGLE_STRIPS 1 5
4 0 1 4 2
POINT_DATA 5
SCALARS temperature float
LOOKUP_TABLE default
10 20 30 40 50
CELL_DATA 4
SCALARS stress float 1
LOOKUP_TABLE default
1 2 3 4
"#;
        let (nodes, cells, title, warnings) = parse_vtk(vtk, 10_000).unwrap();
        assert_eq!(title, "PolyData scalar test");
        assert_eq!(nodes.len(), 5);
        assert_eq!(nodes.get(&4).unwrap().scalar, Some(50.0));
        assert_eq!(cells.len(), 4);
        assert_eq!(cells[0].node_ids, vec![0, 1]);
        assert_eq!(cells[0].scalar, Some(2.0));
        assert_eq!(cells[1].scalar, Some(3.0));
        assert_eq!(cells[2].scalar, Some(4.0));
        assert_eq!(cells[3].scalar, Some(4.0));
        assert!(warnings.is_empty());
    }

    #[test]
    fn parses_big_endian_binary_legacy_vtk_unstructured_and_polydata() {
        let unstructured = vtk_legacy_binary_unstructured_fixture();
        let (nodes, cells, title, warnings) = parse_vtk_binary(&unstructured, 10_000).unwrap();
        assert_eq!(title, "Binary legacy mesh");
        assert_eq!(nodes.len(), 4);
        assert_eq!(nodes[&0].scalar, Some(10.0));
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[1].scalar, Some(8.0));
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("non-scalar"))
        );

        let mut sink = DummySink(Vec::new());
        let conversion_warnings = convert(
            Cursor::new(unstructured.clone()),
            &ConvertOptions::default(),
            &mut sink,
        )
        .unwrap();
        assert!(
            conversion_warnings
                .iter()
                .any(|warning| warning.contains("color map uses cell values"))
        );
        assert!(sink.0[0].nodes.iter().any(|node| matches!(
            node,
            Node::Text { id, .. } if id == "colorbar-max"
        )));

        let polydata = vtk_legacy_binary_polydata_fixture();
        let (nodes, cells, title, warnings) = parse_vtk_binary(&polydata, 10_000).unwrap();
        assert_eq!(title, "Binary PolyData");
        assert_eq!(nodes.len(), 4);
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[0].node_ids, vec![0, 1]);
        assert_eq!(cells[0].scalar, Some(3.0));
        assert_eq!(cells[1].scalar, Some(9.0));
        assert!(warnings.is_empty());

        let truncated = &polydata[..polydata.len() - 3];
        assert!(matches!(
            parse_vtk_binary(truncated, 10_000),
            Err(Error::InvalidInput(_))
        ));

        let oversized =
            b"# vtk DataFile Version 3.0\nmesh\nBINARY\nDATASET POLYDATA\nPOINTS 1000001 float\n";
        assert!(matches!(
            parse_vtk_binary(oversized, 10_000),
            Err(Error::LimitExceeded(_))
        ));

        let platform_width =
            b"# vtk DataFile Version 3.0\nmesh\nBINARY\nDATASET POLYDATA\nPOINTS 1 long\n";
        assert!(matches!(
            parse_vtk_binary(platform_width, 10_000),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn parses_ascii_vtk_xml_unstructured_grid_and_active_scalars() {
        let vtu = r#"<?xml version="1.0"?>
<VTKFile type="UnstructuredGrid" version="1.0" byte_order="LittleEndian">
  <UnstructuredGrid><Piece NumberOfPoints="4" NumberOfCells="2">
    <PointData Scalars="temperature"><DataArray type="Float32" Name="temperature" format="ascii">10 20 30 40</DataArray></PointData>
    <CellData Scalars="stress"><DataArray type="Float32" Name="stress" format="ascii">2 8</DataArray></CellData>
    <Points><DataArray type="Float32" NumberOfComponents="3" format="ascii">0 0 0  100 0 0  100 100 0  0 100 0</DataArray></Points>
    <Cells>
      <DataArray type="Int32" Name="connectivity" format="ascii">0 1 2  0 2 3</DataArray>
      <DataArray type="Int32" Name="offsets" format="ascii">3 6</DataArray>
      <DataArray type="UInt8" Name="types" format="ascii">5 5</DataArray>
    </Cells>
  </Piece></UnstructuredGrid>
</VTKFile>"#;
        let (nodes, cells, title, warnings) = parse_vtk_xml(vtu, 10_000).unwrap();
        assert_eq!(title, "VTK XML UnstructuredGrid");
        assert_eq!(nodes.len(), 4);
        assert_eq!(nodes.get(&0).unwrap().scalar, Some(10.0));
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[1].scalar, Some(8.0));
        assert!(warnings.is_empty());
    }

    #[test]
    fn parses_ascii_vtk_xml_polydata_lines_and_polygons() {
        let vtp = r#"<VTKFile type="PolyData" version="1.0" byte_order="LittleEndian">
  <PolyData><Piece NumberOfPoints="4" NumberOfVerts="0" NumberOfLines="1" NumberOfStrips="0" NumberOfPolys="1">
    <PointData Scalars="temperature"><DataArray type="Float64" Name="temperature" format="ascii">0 1 2 3</DataArray></PointData>
    <CellData Scalars="value"><DataArray type="Float64" Name="value" format="ascii">4 9</DataArray></CellData>
    <Points><DataArray type="Float32" NumberOfComponents="3" format="ascii">0 0 0  1 0 0  1 1 0  0 1 0</DataArray></Points>
    <Lines><DataArray type="Int32" Name="connectivity" format="ascii">0 1 2</DataArray><DataArray type="Int32" Name="offsets" format="ascii">3</DataArray></Lines>
    <Polys><DataArray type="Int32" Name="connectivity" format="ascii">0 1 2 3</DataArray><DataArray type="Int32" Name="offsets" format="ascii">4</DataArray></Polys>
  </Piece></PolyData>
</VTKFile>"#;
        let (nodes, cells, title, warnings) = parse_vtk_xml(vtp, 10_000).unwrap();
        assert_eq!(title, "VTK XML PolyData");
        assert_eq!(nodes.len(), 4);
        assert_eq!(cells.len(), 3);
        assert_eq!(cells[0].node_ids.len(), 2);
        assert_eq!(cells[0].scalar, Some(4.0));
        assert_eq!(cells[1].node_ids.len(), 2);
        assert_eq!(cells[1].scalar, Some(4.0));
        assert_eq!(cells[2].node_ids.len(), 4);
        assert_eq!(cells[2].scalar, Some(9.0));
        assert!(warnings.is_empty());
    }

    #[test]
    fn parses_vtk_xml_image_data_extent_geometry_and_multicomponent_scalars() {
        let vti = r#"<VTKFile type="ImageData" version="1.0" byte_order="LittleEndian">
  <ImageData WholeExtent="1 3 4 5 0 0" Origin="10 20 0" Spacing="2 3 1" Direction="0 -1 0 1 0 0 0 0 1">
    <Piece Extent="1 3 4 5 0 0">
      <PointData Scalars="velocity"><DataArray type="Float32" Name="velocity" NumberOfComponents="3" format="ascii">3 4 0 5 12 0 8 15 0 3 4 0 5 12 0 8 15 0</DataArray></PointData>
      <CellData Scalars="pressure"><DataArray type="Float32" Name="pressure" format="ascii">7 9</DataArray></CellData>
    </Piece>
  </ImageData>
</VTKFile>"#;
        let (nodes, cells, title, warnings) = parse_vtk_xml(vti, 10_000).unwrap();
        assert_eq!(title, "VTK XML ImageData");
        assert_eq!(nodes.len(), 6);
        assert_eq!((nodes[&0].x, nodes[&0].y), (-2.0, 22.0));
        assert_eq!((nodes[&5].x, nodes[&5].y), (-5.0, 26.0));
        assert_eq!(nodes[&0].scalar, Some(5.0));
        assert_eq!(nodes[&1].scalar, Some(13.0));
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[0].node_ids, vec![0, 1, 4, 3]);
        assert_eq!(cells[0].scalar, Some(7.0));
        assert_eq!(cells[1].scalar, Some(9.0));
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("Euclidean magnitude"))
        );
    }

    #[test]
    fn rejects_invalid_vtk_xml_image_data_extents_and_array_counts() {
        let inverted_extent = r#"<VTKFile type="ImageData"><ImageData WholeExtent="0 1 0 1 0 0" Origin="0 0 0" Spacing="1 1 1"><Piece Extent="0 2 0 1 0 0"/></ImageData></VTKFile>"#;
        assert!(matches!(
            parse_vtk_xml(inverted_extent, 10_000),
            Err(Error::InvalidInput(_))
        ));

        let wrong_count = r#"<VTKFile type="ImageData"><ImageData WholeExtent="0 2 0 1 0 0"><Piece Extent="0 2 0 1 0 0"><PointData Scalars="value"><DataArray type="Float32" Name="value" format="ascii">1 2</DataArray></PointData></Piece></ImageData></VTKFile>"#;
        assert!(matches!(
            parse_vtk_xml(wrong_count, 10_000),
            Err(Error::InvalidInput(_))
        ));
    }

    #[test]
    fn parses_vtk_xml_rectilinear_grid_coordinates_and_cell_scalars() {
        let vtr = r#"<VTKFile type="RectilinearGrid" version="1.0" byte_order="LittleEndian">
  <RectilinearGrid WholeExtent="0 2 0 1 0 0">
    <Piece Extent="0 2 0 1 0 0">
      <CellData Scalars="pressure"><DataArray type="Float32" Name="pressure" format="ascii">2 8</DataArray></CellData>
      <Coordinates>
        <DataArray type="Float64" format="ascii">0 2 5</DataArray>
        <DataArray type="Float64" format="ascii">10 12</DataArray>
        <DataArray type="Float64" format="ascii">3</DataArray>
      </Coordinates>
    </Piece>
  </RectilinearGrid>
</VTKFile>"#;
        let (nodes, cells, title, warnings) = parse_vtk_xml(vtr, 10_000).unwrap();
        assert_eq!(title, "VTK XML RectilinearGrid");
        assert_eq!(nodes.len(), 6);
        assert_eq!((nodes[&1].x, nodes[&1].y), (2.0, 10.0));
        assert_eq!((nodes[&5].x, nodes[&5].y), (5.0, 12.0));
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[0].scalar, Some(2.0));
        assert_eq!(cells[1].scalar, Some(8.0));
        assert!(warnings.is_empty());
    }

    #[test]
    fn parses_vtk_xml_structured_grid_explicit_points_and_volume_wireframe() {
        let vts = r#"<VTKFile type="StructuredGrid" version="1.0" byte_order="LittleEndian">
  <StructuredGrid WholeExtent="0 1 0 1 0 1">
    <Piece Extent="0 1 0 1 0 1">
      <CellData Scalars="stress"><DataArray type="Float32" Name="stress" format="ascii">42</DataArray></CellData>
      <Points><DataArray type="Float32" NumberOfComponents="3" format="ascii">0 0 0 2 0 0 0 3 0 2 3 0 0 0 4 2 0 4 0 3 4 2 3 4</DataArray></Points>
    </Piece>
  </StructuredGrid>
</VTKFile>"#;
        let (nodes, cells, title, warnings) = parse_vtk_xml(vts, 10_000).unwrap();
        assert_eq!(title, "VTK XML StructuredGrid");
        assert_eq!(nodes.len(), 8);
        assert_eq!((nodes[&7].x, nodes[&7].y), (2.0, 3.0));
        assert_eq!(cells.len(), 12);
        assert!(cells.iter().all(|cell| cell.scalar == Some(42.0)));
        assert!(warnings.is_empty());
    }

    #[test]
    fn rejects_vtk_xml_binary_arrays_and_excessive_event_counts() {
        let binary = r#"<VTKFile type="UnstructuredGrid" compressor="vtkLZMADataCompressor"><UnstructuredGrid><Piece><Points><DataArray type="Float32" NumberOfComponents="3" format="appended" offset="0"/></Points></Piece></UnstructuredGrid><AppendedData encoding="base64">_</AppendedData></VTKFile>"#;
        assert!(matches!(
            parse_vtk_xml(binary, 10_000),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            parse_vtk_xml("<VTKFile type=\"UnstructuredGrid\"/>", 1),
            Err(Error::LimitExceeded(_))
        ));
    }

    #[test]
    fn parses_vtk_xml_base64_appended_binary_with_and_without_zlib() {
        for compressed in [false, true] {
            let xml = vtu_binary_fixture(compressed, true);
            let (nodes, cells, _, _) = parse_vtk_xml(&xml, 10_000).unwrap();
            assert_eq!(nodes.len(), 4);
            assert_eq!(nodes.get(&0).unwrap().scalar, Some(10.0));
            assert_eq!(cells.len(), 2);
            assert_eq!(cells[1].scalar, Some(8.0));
        }
    }

    #[test]
    fn parses_raw_vtk_xml_appended_binary_with_non_utf8_payload() {
        for compressed in [false, true] {
            let bytes = vtu_raw_appended_fixture(compressed);
            let (xml, appended_range) = prepare_vtk_xml_raw_appended(&bytes, 10_000)
                .unwrap()
                .expect("raw appended section should be detected");
            let appended = &bytes[appended_range];
            assert!(appended.contains(&0xff));
            let (nodes, cells, _, _) =
                parse_vtk_xml_with_appended(&xml, 10_000, Some(appended)).unwrap();
            assert_eq!(nodes.len(), 4);
            assert_eq!(nodes.get(&0).unwrap().scalar, Some(10.0));
            assert_eq!(cells.len(), 2);
            assert_eq!(cells[1].scalar, Some(8.0));

            let mut sink = DummySink(Vec::new());
            convert(Cursor::new(bytes), &ConvertOptions::default(), &mut sink).unwrap();
            assert_eq!(sink.0.len(), 1);
        }
    }

    #[test]
    fn renders_vtk_xml_zlib_appended_arrays_through_the_page_consumer() {
        let mut sink = DummySink(Vec::new());
        let warnings = convert(
            Cursor::new(vtu_binary_fixture(true, true)),
            &ConvertOptions::default(),
            &mut sink,
        )
        .unwrap();
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("color map uses cell values"))
        );
        assert_eq!(sink.0.len(), 1);
        assert!(sink.0[0].nodes.iter().any(|node| matches!(
            node,
            Node::Text { id, .. } if id == "colorbar-max"
        )));
    }

    #[test]
    fn decodes_vtk_uint64_big_endian_length_headers() {
        let mut encoded = 4u64.to_be_bytes().to_vec();
        encoded.extend_from_slice(&[1, 2, 3, 4]);
        let (decoded, consumed) =
            decode_vtk_binary_payload(&encoded, VtkHeaderType::UInt64, VtkByteOrder::Big, None)
                .unwrap();
        assert_eq!(decoded, [1, 2, 3, 4]);
        assert_eq!(consumed, encoded.len());
    }

    #[test]
    fn parses_vtk_xml_inline_base64_binary() {
        let xml = vtu_binary_fixture(false, false);
        let (nodes, cells, _, _) = parse_vtk_xml(&xml, 10_000).unwrap();
        assert_eq!(nodes.len(), 4);
        assert_eq!(cells.len(), 2);
    }

    #[test]
    fn legacy_vtk_empty_cell_does_not_panic() {
        let vtk = "# vtk DataFile Version 3.0\nempty cell\nASCII\nDATASET UNSTRUCTURED_GRID\nPOINTS 1 float\n0 0 0\nCELLS 1 1\n0\n";
        let (nodes, cells, _, _) = parse_vtk(vtk, 10_000).unwrap();
        assert_eq!(nodes.len(), 1);
        assert!(cells.is_empty());
    }

    #[test]
    fn bounds_and_validates_legacy_vtk_points_before_rendering() {
        let oversized =
            "# vtk DataFile Version 3.0\nmesh\nASCII\nDATASET POLYDATA\nPOINTS 1000001 float\n";
        assert!(matches!(
            parse_vtk(oversized, 10_000),
            Err(Error::LimitExceeded(_))
        ));
        let non_finite =
            "# vtk DataFile Version 3.0\nmesh\nASCII\nDATASET POLYDATA\nPOINTS 1 float\nNaN 0 0\n";
        assert!(matches!(
            parse_vtk(non_finite, 10_000),
            Err(Error::InvalidInput(_))
        ));
        let cell_mismatch = "# vtk DataFile Version 3.0\nmesh\nASCII\nDATASET POLYDATA\nPOINTS 3 float\n0 0 0\n1 0 0\n0 1 0\nPOLYGONS 1 3\n3 0 1\n";
        assert!(matches!(
            parse_vtk(cell_mismatch, 10_000),
            Err(Error::InvalidInput(_))
        ));
    }
}
