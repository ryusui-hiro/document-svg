//! G-code toolpath parser and SVG vector renderer.
//!
//! Visualizes CNC milling, laser cutting, and 3D printing G-code programs
//! with distinguished rapid motions (dashed blue) and cutting feeds (solid orange).
//!
//! A program that extrudes filament (moves with a growing `E` word) is read
//! as a 3D printer program: only moves that push filament are drawn solid,
//! every other move (travel, retraction) dashed, and a label gives the
//! number of layers, the filament length, the printed size and the
//! temperatures set. When the slicer marks what each move prints
//! (`;TYPE:` comments from Cura, PrusaSlicer, OrcaSlicer, Bambu Studio and
//! others), the extrusion is coloured by feature, as a slicer preview does,
//! with a legend; the slicer's time estimate and filament type join the label.

pub mod writer;

use std::io::{BufRead, BufReader, Read};

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};
use crate::ir::{
    IDENTITY, LineCap, LineJoin, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
};

const TARGET_PAGE_LONG_EDGE: f64 = 1200.0;
const MIN_PAGE_DIMENSION: f64 = 400.0;
const MAX_GCODE_MOVES: usize = 1_000_000;

/// What an extruding move prints, as the slicer's `;TYPE:` comment names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Feature {
    OuterWall,
    InnerWall,
    TopBottom,
    Infill,
    Support,
    SkirtBrim,
    Other,
}

impl Feature {
    const ALL: [Self; 7] = [
        Self::OuterWall,
        Self::InnerWall,
        Self::TopBottom,
        Self::Infill,
        Self::Support,
        Self::SkirtBrim,
        Self::Other,
    ];

    /// The feature a slicer's type name stands for: Cura (`WALL-OUTER`,
    /// `SKIN`, `FILL`), PrusaSlicer and OrcaSlicer (`External perimeter`,
    /// `Solid infill`, `Support material`) and the like.
    fn from_slicer(name: &str) -> Self {
        let name = name.trim().to_ascii_lowercase();
        let has = |word: &str| name.contains(word);
        if has("support") {
            Self::Support
        } else if has("skirt") || has("brim") {
            Self::SkirtBrim
        } else if has("outer") || has("external") {
            Self::OuterWall
        } else if has("skin")
            || has("solid")
            || has("top")
            || has("bottom")
            || has("ironing")
            || has("bridge")
        {
            Self::TopBottom
        } else if has("fill") {
            Self::Infill
        } else if has("wall") || has("perimeter") {
            Self::InnerWall
        } else {
            Self::Other
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::OuterWall => "outer-wall",
            Self::InnerWall => "inner-wall",
            Self::TopBottom => "top-bottom",
            Self::Infill => "infill",
            Self::Support => "support",
            Self::SkirtBrim => "skirt-brim",
            Self::Other => "other",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::OuterWall => "Outer wall",
            Self::InnerWall => "Inner wall",
            Self::TopBottom => "Top and bottom",
            Self::Infill => "Infill",
            Self::Support => "Support",
            Self::SkirtBrim => "Skirt and brim",
            Self::Other => "Other",
        }
    }

    fn colour(self) -> &'static str {
        match self {
            Self::OuterWall => "#f97316",
            Self::InnerWall => "#facc15",
            Self::TopBottom => "#ef4444",
            Self::Infill => "#a855f7",
            Self::Support => "#22c55e",
            Self::SkirtBrim => "#14b8a6",
            Self::Other => "#e5e7eb",
        }
    }
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
enum ToolpathMove {
    Rapid {
        from: (f64, f64),
        to: (f64, f64),
    },
    CutLine {
        from: (f64, f64),
        to: (f64, f64),
        z: f64,
        feed: f64,
        /// Whether the move pushes filament: `None` when it has no `E` word.
        extrudes: Option<bool>,
        /// What the slicer said it prints, if it said.
        feature: Option<Feature>,
    },
    CutArc {
        from: (f64, f64),
        to: (f64, f64),
        cx: f64,
        cy: f64,
        clockwise: bool,
        z: f64,
        extrudes: Option<bool>,
        feature: Option<Feature>,
    },
}

/// What a 3D printer program does, gathered while reading it.
#[derive(Debug, Default)]
struct PrintSummary {
    /// Filament pushed, in millimetres of filament.
    filament: f64,
    /// Heights at which filament was laid, in micrometres.
    layers: std::collections::BTreeSet<i64>,
    min: [f64; 3],
    max: [f64; 3],
    nozzle_celsius: Option<f64>,
    bed_celsius: Option<f64>,
    /// The print time the slicer estimated, as it wrote it.
    slicer_time: Option<String>,
    /// The filament type the slicer was set up for (PLA, PETG, ...).
    filament_type: Option<String>,
}

impl PrintSummary {
    fn extruded(&self) -> bool {
        self.filament > 0.0
    }

    fn lay(&mut self, from: (f64, f64), to: (f64, f64), z: f64, length: f64) {
        if !self.extruded() {
            self.min = [f64::INFINITY; 3];
            self.max = [f64::NEG_INFINITY; 3];
        }
        self.filament += length;
        self.layers.insert(layer_key(z));
        for (x, y) in [from, to] {
            for (k, v) in [x, y, z].into_iter().enumerate() {
                self.min[k] = self.min[k].min(v);
                self.max[k] = self.max[k].max(v);
            }
        }
    }

    /// The summary as one line or two: what was printed, then the settings
    /// it was printed with, so a narrow page keeps both in view.
    fn label(&self) -> Vec<String> {
        let filament = if self.filament >= 1000.0 {
            format!("{:.2} m", self.filament / 1000.0)
        } else {
            format!("{:.1} mm", self.filament)
        };
        let text = format!(
            "3D printer G-code | Layers: {} | Filament: {filament} | Size: {:.2} x {:.2} x {:.2} mm",
            self.layers.len(),
            self.max[0] - self.min[0],
            self.max[1] - self.min[1],
            self.max[2],
        );
        let mut settings = Vec::new();
        if let Some(t) = self.nozzle_celsius {
            settings.push(format!("Nozzle: {t:.0} °C"));
        }
        if let Some(t) = self.bed_celsius {
            settings.push(format!("Bed: {t:.0} °C"));
        }
        if let Some(material) = &self.filament_type {
            settings.push(format!("Material: {material}"));
        }
        if let Some(time) = &self.slicer_time {
            settings.push(format!("Slicer estimate: {time}"));
        }
        if settings.is_empty() {
            vec![text]
        } else {
            vec![text, settings.join(" | ")]
        }
    }

    /// Reads what a slicer writes in its comments: the time it estimated
    /// and the filament type. Returns the feature a `;TYPE:` line starts.
    fn read_comment(&mut self, comment: &str) -> Option<Feature> {
        let comment = comment.trim();
        if let Some(name) = comment.strip_prefix("TYPE:") {
            return Some(Feature::from_slicer(name));
        }
        if self.slicer_time.is_none() {
            if let Some(seconds) = comment
                .strip_prefix("TIME:")
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value > 0.0)
            {
                self.slicer_time = Some(format_duration(seconds));
            } else if let Some(value) = comment
                .strip_prefix("estimated printing time (normal mode) =")
                .or_else(|| {
                    comment
                        .find("total estimated time:")
                        .map(|at| &comment[at + "total estimated time:".len()..])
                })
            {
                let value = value.split(';').next().unwrap_or_default().trim();
                if !value.is_empty()
                    && value.len() <= 40
                    && value.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ')
                {
                    self.slicer_time = Some(value.to_string());
                }
            }
        }
        if self.filament_type.is_none()
            && let Some(value) = comment.strip_prefix("filament_type =")
        {
            let value = value.trim();
            if !value.is_empty()
                && value.len() <= 40
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || " ;+-_./".contains(c))
            {
                self.filament_type = Some(value.to_string());
            }
        }
        None
    }
}

/// Seconds as `2h 5m 38s`, the way slicers write their estimates.
fn format_duration(seconds: f64) -> String {
    let total = seconds.round() as u64;
    let (h, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    if h > 0 {
        format!("{h}h {m}m {s}s")
    } else if m > 0 {
        format!("{m}m {s}s")
    } else {
        format!("{s}s")
    }
}

/// The text after a G-code line's `;`, if it has one.
fn line_comment(line: &str) -> Option<&str> {
    let mut in_paren = false;
    for (at, c) in line.char_indices() {
        match c {
            '(' => in_paren = true,
            ')' => in_paren = false,
            ';' if !in_paren => return Some(&line[at + 1..]),
            _ => {}
        }
    }
    None
}

pub(crate) fn convert<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let mut warnings = Vec::new();
    let mut reader = BufReader::new(input);

    let mut is_relative = false;
    let mut unit_scale = 1.0; // G21: 1.0 (mm), G20: 25.4 (inches)
    let mut active_mode = 0; // 0: G00 rapid, 1: G01 cut, 2: G02 CW arc, 3: G03 CCW arc
    let mut cur_x = 0.0;
    let mut cur_y = 0.0;
    let mut cur_z = 0.0;
    let mut cur_feed = 1000.0;
    // Extruder position and whether `E` words are relative (M83) or
    // absolute (M82). G90/G91 set it too, as printer firmware does.
    let mut cur_e = 0.0;
    let mut e_relative = false;
    let mut print = PrintSummary::default();
    let mut feature: Option<Feature> = None;

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    let mut moves: Vec<ToolpathMove> = Vec::new();
    let mut byte_count: u64 = 0;

    let update_bbox =
        |x: f64, y: f64, min_x: &mut f64, min_y: &mut f64, max_x: &mut f64, max_y: &mut f64| {
            if x < *min_x {
                *min_x = x;
            }
            if x > *max_x {
                *max_x = x;
            }
            if y < *min_y {
                *min_y = y;
            }
            if y > *max_y {
                *max_y = y;
            }
        };

    update_bbox(0.0, 0.0, &mut min_x, &mut min_y, &mut max_x, &mut max_y);

    let mut raw_line = Vec::new();

    loop {
        raw_line.clear();
        let bytes_read = reader.read_until(b'\n', &mut raw_line)?;
        if bytes_read == 0 {
            break;
        }
        byte_count += bytes_read as u64;
        if byte_count > options.max_input_bytes {
            return Err(Error::LimitExceeded(format!(
                "G-code input exceeds maximum bytes limit of {}",
                options.max_input_bytes
            )));
        }

        let line = match std::str::from_utf8(&raw_line) {
            Ok(s) => s.to_string(),
            Err(_) => raw_line.iter().map(|&b| b as char).collect(),
        };

        if let Some(comment) = line_comment(&line)
            && let Some(named) = print.read_comment(comment)
        {
            feature = Some(named);
        }

        let cleaned = strip_comments(&line);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            continue;
        }

        let tokens = tokenize_gcode(trimmed);
        let mut target_x = None;
        let mut target_y = None;
        let mut target_z = None;
        let mut arc_i = None;
        let mut arc_j = None;
        let mut arc_r = None;
        let mut is_g92 = false;
        let mut target_e = None;
        let mut m_code = None;
        let mut s_word = None;

        for (letter, val) in tokens {
            match letter {
                'G' => {
                    let code = val.round() as i32;
                    match code {
                        0 => active_mode = 0,
                        1 => active_mode = 1,
                        2 => active_mode = 2,
                        3 => active_mode = 3,
                        20 => unit_scale = 25.4,
                        21 => unit_scale = 1.0,
                        90 => {
                            is_relative = false;
                            e_relative = false;
                        }
                        91 => {
                            is_relative = true;
                            e_relative = true;
                        }
                        92 => is_g92 = true,
                        _ => {}
                    }
                }
                'X' => target_x = Some(val * unit_scale),
                'Y' => target_y = Some(val * unit_scale),
                'Z' => target_z = Some(val * unit_scale),
                'I' => arc_i = Some(val * unit_scale),
                'J' => arc_j = Some(val * unit_scale),
                'R' => arc_r = Some(val * unit_scale),
                'F' => cur_feed = val * unit_scale,
                'E' => target_e = Some(val * unit_scale),
                'M' => m_code = Some(val.round() as i32),
                'S' => s_word = Some(val),
                _ => {}
            }
        }

        match (m_code, s_word) {
            (Some(82), _) => e_relative = false,
            (Some(83), _) => e_relative = true,
            (Some(104 | 109), Some(t)) if t > 0.0 && print.nozzle_celsius.is_none() => {
                print.nozzle_celsius = Some(t);
            }
            (Some(140 | 190), Some(t)) if t > 0.0 && print.bed_celsius.is_none() => {
                print.bed_celsius = Some(t);
            }
            _ => {}
        }
        if m_code.is_some() {
            continue;
        }

        if is_g92 {
            if let Some(e) = target_e {
                cur_e = e;
            }
            if let Some(x) = target_x {
                cur_x = x;
            }
            if let Some(y) = target_y {
                cur_y = y;
            }
            if let Some(z) = target_z {
                cur_z = z;
            }
            continue;
        }

        let next_x = if let Some(x) = target_x {
            if is_relative { cur_x + x } else { x }
        } else {
            cur_x
        };

        let next_y = if let Some(y) = target_y {
            if is_relative { cur_y + y } else { y }
        } else {
            cur_y
        };

        let next_z = if let Some(z) = target_z {
            if is_relative { cur_z + z } else { z }
        } else {
            cur_z
        };

        let mut pushed = 0.0;
        let extrudes = target_e.map(|e| {
            pushed = if e_relative { e } else { e - cur_e };
            cur_e = if e_relative { cur_e + e } else { e };
            pushed > 1e-9
        });

        let is_arc = (active_mode == 2 || active_mode == 3)
            && (arc_i.is_some() || arc_j.is_some() || arc_r.is_some());
        let xy_moved = (next_x - cur_x).abs() > 1e-7 || (next_y - cur_y).abs() > 1e-7;

        if is_arc {
            let clockwise = active_mode == 2;
            let (cx, cy) = if let Some(r) = arc_r {
                let dx = next_x - cur_x;
                let dy = next_y - cur_y;
                let d_sq = dx * dx + dy * dy;
                let r_abs = r.abs();
                let h_sq = (r_abs * r_abs - d_sq / 4.0).max(0.0);
                let h = h_sq.sqrt();
                let mx = (cur_x + next_x) / 2.0;
                let my = (cur_y + next_y) / 2.0;
                let sign = if (clockwise && r > 0.0) || (!clockwise && r < 0.0) {
                    -1.0
                } else {
                    1.0
                };
                let d = d_sq.sqrt().max(1e-9);
                (mx + sign * h * (-dy / d), my + sign * h * (dx / d))
            } else {
                let i = arc_i.unwrap_or(0.0);
                let j = arc_j.unwrap_or(0.0);
                (cur_x + i, cur_y + j)
            };

            let r = ((cur_x - cx).powi(2) + (cur_y - cy).powi(2)).sqrt();
            update_bbox(
                cx - r,
                cy - r,
                &mut min_x,
                &mut min_y,
                &mut max_x,
                &mut max_y,
            );
            update_bbox(
                cx + r,
                cy + r,
                &mut min_x,
                &mut min_y,
                &mut max_x,
                &mut max_y,
            );

            if extrudes == Some(true) {
                print.lay((cx - r, cy - r), (cx + r, cy + r), next_z, pushed);
            }
            moves.push(ToolpathMove::CutArc {
                from: (cur_x, cur_y),
                to: (next_x, next_y),
                cx,
                cy,
                clockwise,
                z: next_z,
                extrudes,
                feature,
            });
        } else if xy_moved {
            update_bbox(
                next_x, next_y, &mut min_x, &mut min_y, &mut max_x, &mut max_y,
            );
            match active_mode {
                0 => {
                    moves.push(ToolpathMove::Rapid {
                        from: (cur_x, cur_y),
                        to: (next_x, next_y),
                    });
                }
                1 => {
                    if extrudes == Some(true) {
                        print.lay((cur_x, cur_y), (next_x, next_y), next_z, pushed);
                    }
                    moves.push(ToolpathMove::CutLine {
                        from: (cur_x, cur_y),
                        to: (next_x, next_y),
                        z: next_z,
                        feed: cur_feed,
                        extrudes,
                        feature,
                    });
                }
                _ => {}
            }
        }

        cur_x = next_x;
        cur_y = next_y;
        cur_z = next_z;

        if moves.len() >= MAX_GCODE_MOVES {
            warnings.push("G-code moves limit reached; subsequent moves truncated".into());
            break;
        }
    }

    if min_x >= max_x || min_y >= max_y {
        min_x = 0.0;
        min_y = 0.0;
        max_x = 100.0;
        max_y = 100.0;
        warnings.push(
            "G-code contains no planar XY tool movements; using default canvas bounds".into(),
        );
    }

    let raw_w = (max_x - min_x).max(1.0);
    let raw_h = (max_y - min_y).max(1.0);
    let margin = (raw_w.max(raw_h) * 0.05).max(10.0);
    let content_w = raw_w + 2.0 * margin;
    let content_h = raw_h + 2.0 * margin;

    let scale = (TARGET_PAGE_LONG_EDGE / content_w.max(content_h)).clamp(0.001, 100.0);
    let page_w = (content_w * scale).max(MIN_PAGE_DIMENSION);
    let page_h = (content_h * scale).max(MIN_PAGE_DIMENSION);

    let printing = print.extruded();
    let mut page = Page::new(1, page_w, page_h, "gcode");
    page.title = if printing {
        "3D Print Toolpath".into()
    } else {
        "CNC Toolpath".into()
    };

    let map_pt = |x: f64, y: f64| -> (f64, f64) {
        let sx = (x - min_x + margin) * scale;
        let sy = (max_y - y + margin) * scale; // Y inverted for SVG
        (sx, sy)
    };

    // Dark CAM simulator substrate background
    page.nodes.push(Node::Path {
        id: "cam-workspace".into(),
        d: format!(
            "M 0 0 L {} 0 L {} {} L 0 {} Z",
            fmt_coord(page_w),
            fmt_coord(page_w),
            fmt_coord(page_h),
            fmt_coord(page_h)
        ),
        fill_rule: "nonzero".into(),
        fill: Paint::solid("#18181b"),
        stroke: Stroke::default(),
        transform: IDENTITY,
        clip_id: None,
        meta: SourceMeta {
            semantic_role: "cam:workspace".into(),
            ..Default::default()
        },
    });

    let mut rapid_nodes = Vec::new();
    let mut cut_nodes: Vec<(Option<Feature>, Node)> = Vec::new();

    let rapid_stroke = Stroke {
        paint: Paint::solid("#38bdf8"), // Sky blue
        width: 1.0,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        miter_limit: 4.0,
        dash_array: vec![4.0, 4.0],
        dash_offset: 0.0,
    };

    let cut_stroke = Stroke {
        paint: Paint::solid("#f97316"), // Bright orange
        width: 1.75,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        miter_limit: 4.0,
        dash_array: Vec::new(),
        dash_offset: 0.0,
    };

    for m in &moves {
        let d = move_path(m, &map_pt, scale);
        match m {
            ToolpathMove::Rapid { .. } => rapid_nodes.push(path_node(d, &rapid_stroke)),
            ToolpathMove::CutLine {
                extrudes, feature, ..
            }
            | ToolpathMove::CutArc {
                extrudes, feature, ..
            } => {
                // In a print, a G1 that pushes no filament is a travel.
                if printing && *extrudes != Some(true) {
                    rapid_nodes.push(path_node(d, &rapid_stroke));
                } else {
                    cut_nodes.push((*feature, path_node(d, &cut_stroke)));
                }
            }
        }
    }

    let (travel_id, travel_role, work_id, work_role) = if printing {
        (
            "travel-moves",
            "gcode:travel",
            "extrusion-toolpath",
            "gcode:extrude",
        )
    } else {
        (
            "rapid-traverse",
            "gcode:rapid",
            "cutting-toolpath",
            "gcode:cut",
        )
    };
    if !rapid_nodes.is_empty() {
        page.nodes.push(Node::Group {
            id: travel_id.into(),
            nodes: rapid_nodes,
            transform: IDENTITY,
            opacity: 0.75,
            clip_id: None,
            meta: SourceMeta {
                semantic_role: travel_role.into(),
                ..Default::default()
            },
        });
    }

    // Colour a print by what each move prints when the slicer says so; a
    // program without `;TYPE:` comments keeps one colour.
    let by_feature = printing && cut_nodes.iter().any(|(feature, _)| feature.is_some());
    let mut legend: Vec<Feature> = Vec::new();
    let work_nodes: Vec<Node> = if by_feature {
        let mut groups: std::collections::BTreeMap<Feature, Vec<Node>> =
            std::collections::BTreeMap::new();
        for (feature, mut node) in cut_nodes {
            let feature = feature.unwrap_or(Feature::Other);
            if let Node::Path { stroke, .. } = &mut node {
                stroke.paint = Paint::solid(feature.colour());
            }
            groups.entry(feature).or_default().push(node);
        }
        legend = groups.keys().copied().collect();
        groups
            .into_iter()
            .map(|(feature, nodes)| Node::Group {
                id: format!("extrusion-{}", feature.slug()),
                nodes,
                transform: IDENTITY,
                opacity: 1.0,
                clip_id: None,
                meta: SourceMeta {
                    semantic_role: format!("gcode:extrude:{}", feature.slug()),
                    ..Default::default()
                },
            })
            .collect()
    } else {
        cut_nodes.into_iter().map(|(_, node)| node).collect()
    };

    if !work_nodes.is_empty() {
        page.nodes.push(Node::Group {
            id: work_id.into(),
            nodes: work_nodes,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta {
                semantic_role: work_role.into(),
                ..Default::default()
            },
        });
    }

    if !legend.is_empty() {
        let entries = Feature::ALL
            .iter()
            .filter(|feature| legend.contains(feature))
            .enumerate()
            .map(|(row, feature)| Node::Text {
                id: format!("legend-{}", feature.slug()),
                x: 20.0,
                y: 28.0 + 20.0 * row as f64,
                runs: vec![TextRun {
                    text: format!("■ {}", feature.name()),
                    font_family: "monospace, monospace".into(),
                    font_size: 14.0,
                    bold: true,
                    italic: false,
                    fill: Paint::solid(feature.colour()),
                    baseline_shift: 0.0,
                    glyph_x_offsets: Vec::new(),
                    target_advance: None,
                    underline: false,
                    line_through: false,
                    ..TextRun::default()
                }],
                anchor: TextAnchor::Start,
                transform: IDENTITY,
                opacity: 1.0,
                stroke: Stroke::default(),
                clip_id: None,
                meta: SourceMeta::default(),
            })
            .collect();
        page.nodes.push(Node::Group {
            id: "feature-legend".into(),
            nodes: entries,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta {
                semantic_role: "gcode:legend".into(),
                ..Default::default()
            },
        });
    }

    if printing {
        let lines = print.label();
        let count = lines.len();
        for (row, line) in lines.into_iter().enumerate() {
            page.nodes.push(Node::Text {
                id: if row == 0 {
                    "print-summary".into()
                } else {
                    "print-settings".into()
                },
                x: 20.0,
                y: page_h - 20.0 - 20.0 * (count - 1 - row) as f64,
                runs: vec![TextRun {
                    text: line,
                    font_family: "monospace, monospace".into(),
                    font_size: 14.0,
                    bold: true,
                    italic: false,
                    fill: Paint::solid("#94a3b8"),
                    baseline_shift: 0.0,
                    glyph_x_offsets: Vec::new(),
                    target_advance: None,
                    underline: false,
                    line_through: false,
                    ..TextRun::default()
                }],
                anchor: TextAnchor::Start,
                transform: IDENTITY,
                opacity: 1.0,
                stroke: Stroke::default(),
                clip_id: None,
                meta: SourceMeta {
                    semantic_role: "gcode:print-summary".into(),
                    ..Default::default()
                },
            });
        }
    }

    sink.consume(page)?;

    // A print of more than one layer: a page for each layer, or for an even
    // spread of them, drawn on the same canvas as the whole print.
    if printing && print.layers.len() > 1 {
        let layers: Vec<i64> = print.layers.iter().copied().collect();
        let room = MAX_LAYER_PAGES.min(options.max_pages.saturating_sub(1));
        let picks = pick_layers(layers.len(), room);
        let frame = LayerFrame {
            page_w,
            page_h,
            scale,
            map: &map_pt,
            by_feature: print_has_features(&moves),
        };
        for (index, &pick) in picks.iter().enumerate() {
            let previous = pick.checked_sub(1).map(|k| layers[k]);
            sink.consume(layer_page(
                index + 2,
                &moves,
                (pick + 1, layers.len()),
                layers[pick],
                previous,
                &frame,
            ))?;
        }
        if picks.len() < layers.len() {
            warnings.push(format!(
                "the print has {} layers; layer pages show {} of them, the first, the last and an even spread between",
                layers.len(),
                picks.len()
            ));
        }
    }
    Ok(warnings)
}

/// The most pages a print's layers get after its overview.
const MAX_LAYER_PAGES: usize = 12;

/// Which of `count` layers get a page when there is room for `room`: all of
/// them, or the first, the last and an even spread between.
fn pick_layers(count: usize, room: usize) -> Vec<usize> {
    if room == 0 {
        return Vec::new();
    }
    if count <= room {
        return (0..count).collect();
    }
    if room == 1 {
        return vec![0];
    }
    let mut picks: Vec<usize> = (0..room)
        .map(|i| (i * (count - 1) + (room - 1) / 2) / (room - 1))
        .collect();
    picks.dedup();
    picks
}

fn layer_key(z: f64) -> i64 {
    (z * 1000.0).round() as i64
}

fn print_has_features(moves: &[ToolpathMove]) -> bool {
    moves.iter().any(|m| {
        matches!(
            m,
            ToolpathMove::CutLine {
                extrudes: Some(true),
                feature: Some(_),
                ..
            } | ToolpathMove::CutArc {
                extrudes: Some(true),
                feature: Some(_),
                ..
            }
        )
    })
}

/// What every layer page shares with the overview.
struct LayerFrame<'a> {
    page_w: f64,
    page_h: f64,
    scale: f64,
    map: &'a dyn Fn(f64, f64) -> (f64, f64),
    by_feature: bool,
}

/// One layer of a print: the filament laid at `z`, coloured as in the
/// overview, over the layer below in grey.
fn layer_page(
    number: usize,
    moves: &[ToolpathMove],
    (ordinal, total): (usize, usize),
    z: i64,
    below: Option<i64>,
    frame: &LayerFrame<'_>,
) -> Page {
    let mut page = Page::new(number, frame.page_w, frame.page_h, "gcode");
    page.title = format!("3D Print Layer {ordinal} of {total}");
    page.nodes.push(Node::Path {
        id: "cam-workspace".into(),
        d: format!(
            "M 0 0 L {} 0 L {} {} L 0 {} Z",
            fmt_coord(frame.page_w),
            fmt_coord(frame.page_w),
            fmt_coord(frame.page_h),
            fmt_coord(frame.page_h)
        ),
        fill_rule: "nonzero".into(),
        fill: Paint::solid("#18181b"),
        stroke: Stroke::default(),
        transform: IDENTITY,
        clip_id: None,
        meta: SourceMeta {
            semantic_role: "cam:workspace".into(),
            ..Default::default()
        },
    });
    let stroke = |colour: &str| Stroke {
        paint: Paint::solid(colour),
        width: 1.75,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        miter_limit: 4.0,
        dash_array: Vec::new(),
        dash_offset: 0.0,
    };
    let mut below_nodes = Vec::new();
    let mut layer_nodes = Vec::new();
    let mut filament = 0usize;
    for m in moves {
        let (at, feature) = match m {
            ToolpathMove::CutLine {
                z,
                extrudes: Some(true),
                feature,
                ..
            }
            | ToolpathMove::CutArc {
                z,
                extrudes: Some(true),
                feature,
                ..
            } => (layer_key(*z), *feature),
            _ => continue,
        };
        if at == z {
            let colour = if frame.by_feature {
                feature.unwrap_or(Feature::Other).colour()
            } else {
                "#f97316"
            };
            filament += 1;
            layer_nodes.push(path_node(
                move_path(m, frame.map, frame.scale),
                &stroke(colour),
            ));
        } else if Some(at) == below {
            below_nodes.push(path_node(
                move_path(m, frame.map, frame.scale),
                &stroke("#52525b"),
            ));
        }
    }
    for (id, role, nodes) in [
        ("layer-below", "gcode:layer-below", below_nodes),
        ("layer-extrusion", "gcode:layer", layer_nodes),
    ] {
        if !nodes.is_empty() {
            page.nodes.push(Node::Group {
                id: id.into(),
                nodes,
                transform: IDENTITY,
                opacity: 1.0,
                clip_id: None,
                meta: SourceMeta {
                    semantic_role: role.into(),
                    ..Default::default()
                },
            });
        }
    }
    page.nodes.push(Node::Text {
        id: "layer-summary".into(),
        x: 20.0,
        y: frame.page_h - 20.0,
        runs: vec![TextRun {
            text: format!(
                "Layer {ordinal} of {total} | Z: {:.2} mm | Moves laying filament: {filament}{}",
                z as f64 / 1000.0,
                if below.is_some() {
                    " | Grey: the layer below"
                } else {
                    ""
                }
            ),
            font_family: "monospace, monospace".into(),
            font_size: 14.0,
            bold: true,
            italic: false,
            fill: Paint::solid("#94a3b8"),
            baseline_shift: 0.0,
            glyph_x_offsets: Vec::new(),
            target_advance: None,
            underline: false,
            line_through: false,
            ..TextRun::default()
        }],
        anchor: TextAnchor::Start,
        transform: IDENTITY,
        opacity: 1.0,
        stroke: Stroke::default(),
        clip_id: None,
        meta: SourceMeta {
            semantic_role: "gcode:layer-summary".into(),
            ..Default::default()
        },
    });
    page
}

fn path_node(d: String, stroke: &Stroke) -> Node {
    Node::Path {
        id: String::new(),
        d,
        fill_rule: "nonzero".into(),
        fill: Paint::None,
        stroke: stroke.clone(),
        transform: IDENTITY,
        clip_id: None,
        meta: SourceMeta::default(),
    }
}

/// A move as SVG path data on the page.
fn move_path(m: &ToolpathMove, map_pt: &dyn Fn(f64, f64) -> (f64, f64), scale: f64) -> String {
    match *m {
        ToolpathMove::Rapid { from, to } | ToolpathMove::CutLine { from, to, .. } => {
            let p1 = map_pt(from.0, from.1);
            let p2 = map_pt(to.0, to.1);
            format!(
                "M {} {} L {} {}",
                fmt_coord(p1.0),
                fmt_coord(p1.1),
                fmt_coord(p2.0),
                fmt_coord(p2.1)
            )
        }
        ToolpathMove::CutArc {
            from,
            to,
            cx,
            cy,
            clockwise,
            ..
        } => {
            let p1 = map_pt(from.0, from.1);
            let p2 = map_pt(to.0, to.1);
            let r = ((from.0 - cx).powi(2) + (from.1 - cy).powi(2)).sqrt() * scale;
            // SVG Y is inverted, so CW in CNC (sweep 1) becomes CCW in SVG (sweep 0)
            let sweep = if clockwise { 0 } else { 1 };
            let dist = ((from.0 - to.0).powi(2) + (from.1 - to.1).powi(2)).sqrt();
            if dist < 1e-5 && r > 1e-5 {
                // Full 360-degree circle: two 180-degree arcs to avoid degenerate SVG arc
                let opp_x = 2.0 * cx - from.0;
                let opp_y = 2.0 * cy - from.1;
                let p_mid = map_pt(opp_x, opp_y);
                format!(
                    "M {} {} A {} {} 0 0 {} {} {} A {} {} 0 0 {} {} {}",
                    fmt_coord(p1.0),
                    fmt_coord(p1.1),
                    fmt_coord(r),
                    fmt_coord(r),
                    sweep,
                    fmt_coord(p_mid.0),
                    fmt_coord(p_mid.1),
                    fmt_coord(r),
                    fmt_coord(r),
                    sweep,
                    fmt_coord(p1.0),
                    fmt_coord(p1.1)
                )
            } else {
                let theta_1 = (from.1 - cy).atan2(from.0 - cx);
                let theta_2 = (to.1 - cy).atan2(to.0 - cx);
                let mut delta = if clockwise {
                    theta_1 - theta_2
                } else {
                    theta_2 - theta_1
                };
                while delta < 0.0 {
                    delta += 2.0 * std::f64::consts::PI;
                }
                while delta >= 2.0 * std::f64::consts::PI {
                    delta -= 2.0 * std::f64::consts::PI;
                }
                let large_arc = if delta > std::f64::consts::PI { 1 } else { 0 };
                format!(
                    "M {} {} A {} {} 0 {} {} {} {}",
                    fmt_coord(p1.0),
                    fmt_coord(p1.1),
                    fmt_coord(r),
                    fmt_coord(r),
                    large_arc,
                    sweep,
                    fmt_coord(p2.0),
                    fmt_coord(p2.1)
                )
            }
        }
    }
}

fn strip_comments(line: &str) -> String {
    let mut out = String::new();
    let mut in_paren = false;
    for c in line.chars() {
        if c == ';' {
            break;
        } else if c == '(' {
            in_paren = true;
        } else if c == ')' {
            in_paren = false;
        } else if !in_paren {
            out.push(c);
        }
    }
    out
}

fn tokenize_gcode(s: &str) -> Vec<(char, f64)> {
    let mut tokens = Vec::new();
    let mut chars = s.chars().peekable();

    while let Some(&c) = chars.peek() {
        if c.is_ascii_alphabetic() {
            let letter = c.to_ascii_uppercase();
            chars.next();
            let mut num_str = String::new();
            while let Some(&nc) = chars.peek() {
                if nc.is_ascii_digit() || nc == '.' || nc == '-' || nc == '+' {
                    num_str.push(nc);
                    chars.next();
                } else if nc.is_ascii_whitespace() {
                    chars.next();
                } else {
                    break;
                }
            }
            if let Some(val) = crate::cad::dxf::geometry::parse_cad_float(&num_str) {
                tokens.push((letter, val));
            }
        } else {
            chars.next();
        }
    }

    tokens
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
    use super::*;
    use std::io::Cursor;

    struct DummySink(pub Vec<Page>);
    impl PageConsumer for DummySink {
        fn consume(&mut self, page: Page) -> Result<()> {
            self.0.push(page);
            Ok(())
        }
    }

    #[test]
    fn parses_simple_gcode() {
        let gcode = r#"(Header comment)
G21 G90
G00 X0.0 Y0.0 Z5.0
M03 S1200
G01 Z-1.0 F300
G01 X50.0 Y0.0 F1200
G02 X100.0 Y50.0 I0.0 J50.0
G01 X100.0 Y100.0
M05
G00 Z10.0
G00 X0.0 Y0.0
M02
"#;
        let mut sink = DummySink(Vec::new());
        let options = ConvertOptions::default();
        let warnings = convert(Cursor::new(gcode), &options, &mut sink).expect("convert gcode");
        assert!(warnings.is_empty());
        assert_eq!(sink.0.len(), 1);
        let page = &sink.0[0];
        assert_eq!(page.source_format, "gcode");
        assert!(page.nodes.len() >= 2); // workspace substrate + cutting group
    }

    fn group<'a>(page: &'a Page, id: &str) -> Option<&'a [Node]> {
        page.nodes.iter().find_map(|node| match node {
            Node::Group {
                id: group_id,
                nodes,
                ..
            } if group_id == id => Some(nodes.as_slice()),
            _ => None,
        })
    }

    fn label(page: &Page) -> Option<String> {
        page.nodes.iter().find_map(|node| match node {
            Node::Text { id, runs, .. } if id == "print-summary" => {
                let settings: String = page
                    .nodes
                    .iter()
                    .filter_map(|node| match node {
                        Node::Text { id, runs, .. } if id == "print-settings" => {
                            Some(runs.iter().map(|run| run.text.as_str()).collect::<String>())
                        }
                        _ => None,
                    })
                    .collect();
                Some(format!(
                    "{} | {settings}",
                    runs.iter().map(|run| run.text.as_str()).collect::<String>()
                ))
            }
            _ => None,
        })
    }

    fn convert_text(gcode: &str) -> Page {
        let mut sink = DummySink(Vec::new());
        let warnings =
            convert(Cursor::new(gcode), &ConvertOptions::default(), &mut sink).expect("convert");
        assert!(warnings.is_empty(), "{warnings:?}");
        sink.0.remove(0)
    }

    #[test]
    fn a_cnc_program_keeps_its_rapid_and_cutting_groups() {
        let page = convert_text("G21 G90\nG0 X10 Y10\nG1 X20 Y10 F300\n");
        assert_eq!(page.title, "CNC Toolpath");
        assert_eq!(group(&page, "rapid-traverse").unwrap().len(), 1);
        assert_eq!(group(&page, "cutting-toolpath").unwrap().len(), 1);
        assert!(label(&page).is_none());
    }

    #[test]
    fn a_print_draws_only_extruding_moves_solid_and_sums_them_up() {
        let page = convert_text(
            "M140 S60\nM104 S210\nG21\nG90\nM82\nG92 E0\nG1 Z0.2 F3000\n\
             G1 X10 Y10 F6000\nG1 X30 Y10 E1.0\nG1 X30 Y30 E2.0\n\
             G1 E1.2 ; retract\nG1 X50 Y50 ; travel\nG1 E2.0 ; prime\nG1 X60 Y50 E2.5\n\
             G1 Z0.4\nG92 E0\nG1 X10 Y10\nG1 X30 Y10 E1.0\nM104 S0\n",
        );
        assert_eq!(page.title, "3D Print Toolpath");
        // Three filament moves on the first layer and one on the second.
        assert_eq!(group(&page, "extrusion-toolpath").unwrap().len(), 4);
        // The G1 moves without filament are travels, not cuts.
        assert_eq!(group(&page, "travel-moves").unwrap().len(), 3);
        assert!(group(&page, "cutting-toolpath").is_none());
        let label = label(&page).unwrap();
        assert!(label.contains("Layers: 2"), "{label}");
        assert!(label.contains("Filament: 3.5 mm"), "{label}");
        assert!(label.contains("Size: 50.00 x 40.00 x 0.40 mm"), "{label}");
        assert!(label.contains("Nozzle: 210 °C"), "{label}");
        assert!(label.contains("Bed: 60 °C"), "{label}");
    }

    #[test]
    fn slicer_features_colour_the_print_and_its_settings_join_the_label() {
        let page = convert_text(
            ";FLAVOR:Marlin\n;TIME:6683\nM104 S210\nG21\nG90\nM83\nG1 Z0.2\n\
             ;TYPE:SKIRT\nG1 X5 Y5 E1\n;TYPE:WALL-OUTER\nG1 X10 Y0\nG1 X20 Y0 E1\n\
             G1 X20 Y10 E1\n;TYPE:WALL-INNER\nG1 X19 Y1 E1\n;TYPE:FILL\nG1 X11 Y9 E1\n\
             ;TYPE:SKIN\nG1 X11 Y1 E1\n;TYPE:SUPPORT\nG1 X30 Y1 E1\n",
        );
        let work = group(&page, "extrusion-toolpath").unwrap();
        let ids: Vec<&str> = work
            .iter()
            .map(|node| match node {
                Node::Group { id, .. } => id.as_str(),
                other => panic!("expected feature groups, got {other:?}"),
            })
            .collect();
        assert_eq!(
            ids,
            [
                "extrusion-outer-wall",
                "extrusion-inner-wall",
                "extrusion-top-bottom",
                "extrusion-infill",
                "extrusion-support",
                "extrusion-skirt-brim",
            ]
        );
        let outer = work
            .iter()
            .find_map(|node| match node {
                Node::Group { id, nodes, .. } if id == "extrusion-outer-wall" => Some(nodes),
                _ => None,
            })
            .unwrap();
        assert_eq!(outer.len(), 2);
        assert_eq!(group(&page, "feature-legend").unwrap().len(), 6);
        let label = label(&page).unwrap();
        assert!(label.contains("Slicer estimate: 1h 51m 23s"), "{label}");
        assert!(label.contains("Nozzle: 210 °C"), "{label}");
    }

    #[test]
    fn prusaslicer_names_its_features_and_filament_type_in_words() {
        let page = convert_text(
            "G21\nG90\nM83\nG1 Z0.2\n;TYPE:External perimeter\nG1 X10 Y0 E0.5\n\
             ;TYPE:Perimeter\nG1 X10 Y10 E0.5\n;TYPE:Solid infill\nG1 X0 Y10 E0.5\n\
             ;TYPE:Internal infill\nG1 X0 Y0 E0.5\n;TYPE:Support material interface\nG1 X5 Y5 E0.5\n\
             ; estimated printing time (normal mode) = 1h 2m 3s\n; filament_type = PETG\n",
        );
        let work = group(&page, "extrusion-toolpath").unwrap();
        assert_eq!(work.len(), 5);
        let label = label(&page).unwrap();
        assert!(label.contains("Material: PETG"), "{label}");
        assert!(label.contains("Slicer estimate: 1h 2m 3s"), "{label}");
        assert_eq!(Feature::from_slicer("Skirt/Brim"), Feature::SkirtBrim);
        assert_eq!(Feature::from_slicer("Wipe tower"), Feature::Other);
        assert_eq!(Feature::from_slicer("Ironing"), Feature::TopBottom);
        assert_eq!(Feature::from_slicer("Gap infill"), Feature::Infill);
    }

    #[test]
    fn a_print_without_feature_comments_keeps_one_colour() {
        let page = convert_text("G21\nG90\nM83\nG1 Z0.2\nG1 X10 Y0 E0.5\nG1 X10 Y10 E0.5\n");
        let work = group(&page, "extrusion-toolpath").unwrap();
        assert!(work.iter().all(|node| matches!(node, Node::Path { .. })));
        assert!(group(&page, "feature-legend").is_none());
    }

    fn convert_pages(gcode: &str) -> (Vec<Page>, Vec<String>) {
        let mut sink = DummySink(Vec::new());
        let warnings =
            convert(Cursor::new(gcode), &ConvertOptions::default(), &mut sink).expect("convert");
        (sink.0, warnings)
    }

    #[test]
    fn a_print_of_several_layers_gets_a_page_for_each_with_the_layer_below_in_grey() {
        let (pages, warnings) = convert_pages(
            "G21\nG90\nM83\nG1 Z0.2\nG1 X10 Y0 E1\nG1 X10 Y10 E1\nG1 Z0.4\nG1 X0 Y0\n\
             G1 X5 Y0 E1\nG1 Z0.6\nG1 X5 Y5 E1\n",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(pages.len(), 4);
        assert_eq!(pages[0].title, "3D Print Toolpath");
        assert_eq!(pages[2].title, "3D Print Layer 2 of 3");
        assert_eq!(group(&pages[1], "layer-extrusion").unwrap().len(), 2);
        assert!(group(&pages[1], "layer-below").is_none());
        assert_eq!(group(&pages[2], "layer-extrusion").unwrap().len(), 1);
        assert_eq!(group(&pages[2], "layer-below").unwrap().len(), 2);
        // Travels stay on the overview only.
        assert!(group(&pages[2], "travel-moves").is_none());
        let summary = pages[3]
            .nodes
            .iter()
            .find_map(|node| match node {
                Node::Text { id, runs, .. } if id == "layer-summary" => Some(runs[0].text.clone()),
                _ => None,
            })
            .unwrap();
        assert!(
            summary.starts_with("Layer 3 of 3 | Z: 0.60 mm"),
            "{summary}"
        );
    }

    #[test]
    fn a_tall_print_gets_an_even_spread_of_layer_pages_and_one_layer_none() {
        let mut gcode = String::from("G21\nG90\nM83\n");
        for layer in 1..=40 {
            gcode.push_str(&format!(
                "G1 Z{:.1}\nG1 X{layer} Y{layer} E1\n",
                layer as f64 * 0.2
            ));
        }
        let (pages, warnings) = convert_pages(&gcode);
        assert_eq!(pages.len(), 1 + MAX_LAYER_PAGES);
        assert_eq!(pages[1].title, "3D Print Layer 1 of 40");
        assert_eq!(pages[MAX_LAYER_PAGES].title, "3D Print Layer 40 of 40");
        assert!(warnings[0].contains("40 layers"), "{warnings:?}");
        assert_eq!(pick_layers(5, 12), [0, 1, 2, 3, 4]);
        assert_eq!(pick_layers(40, 1), [0]);
        assert!(pick_layers(40, 0).is_empty());

        let (pages, _) = convert_pages("G21\nG90\nM83\nG1 Z0.2\nG1 X10 Y0 E1\n");
        assert_eq!(pages.len(), 1);
        let (pages, _) =
            convert_pages("G21 G90\nG0 X10 Y10\nG1 Z-1\nG1 X20 Y10 F300\nG1 Z-2\nG1 X30 Y10\n");
        assert_eq!(pages.len(), 1, "a CNC program is one page");
    }

    #[test]
    fn relative_extrusion_counts_each_e_word_as_pushed_filament() {
        let page = convert_text(
            "G21\nG90\nM83\nG1 Z0.3\nG1 X10 Y0 E0.5\nG1 X10 Y10 E0.5\nG1 E-0.8\nG1 X0 Y0\n",
        );
        assert_eq!(group(&page, "extrusion-toolpath").unwrap().len(), 2);
        assert_eq!(group(&page, "travel-moves").unwrap().len(), 1);
        let label = label(&page).unwrap();
        assert!(label.contains("Layers: 1"), "{label}");
        assert!(label.contains("Filament: 1.0 mm"), "{label}");
    }

    #[test]
    fn parses_gcode_with_non_utf8_comments() {
        // G-code containing Latin-1 characters in parentheses comment: 0xB0 (°), 0xE9 (é)
        let gcode_bytes =
            b"(Temperature: 210\xB0C, Pi\xE8ce)\nG21 G90\nG01 X10.0 Y20.0 F500\n".to_vec();
        let mut sink = DummySink(Vec::new());
        let options = ConvertOptions::default();
        let warnings = convert(Cursor::new(gcode_bytes), &options, &mut sink)
            .expect("convert gcode with Latin-1");
        assert!(warnings.is_empty());
        assert_eq!(sink.0.len(), 1);
    }
}
