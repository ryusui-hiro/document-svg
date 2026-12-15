//! A Visio shape's paint: fills (solid, gradient and hatch patterns), line
//! strokes and dashes, shadows, glow and the colours its cells name.

use std::collections::{BTreeMap, HashMap};

use super::{RenderContext, cell_number};
use crate::ir::{
    GlowEffect, GradientStop, LineCap, LineJoin, LinearGradient, Node, OuterShadow, Paint,
    RadialGradient, SourceMeta, Stroke, TilingPatternDefinition,
};

/// A shape's fill: its gradient when `FillGradientEnabled` is set, the
/// legacy gradient of `FillPattern` 25–40, otherwise the foreground color.
/// Hatch patterns 2–24 need a pattern definition on the page and are made
/// by [`hatch_fill`]. `width` and `height` are the shape's size in inches
/// and `page_angle` its rotation on the page, for gradients that keep their
/// direction when the shape turns.
pub(super) fn fill_paint(
    cells: &HashMap<String, String>,
    width: f64,
    height: f64,
    page_angle: f64,
) -> Paint {
    let pattern = cell_number(cells, "FillPattern", 1.0);
    if pattern == 0.0 {
        return Paint::None;
    }
    let foreground = cells
        .get("FillForegnd")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#f3f4f6".into());
    let foreground_opacity = opacity(cells, "FillForegndTrans");
    let solid = Paint::Solid {
        color: foreground.clone(),
        opacity: foreground_opacity,
    };
    let sized = width.is_finite() && height.is_finite() && width.max(height) > 0.0;
    if !sized {
        return solid;
    }
    if cell_number(cells, "FillGradientEnabled", 0.0) != 0.0 {
        let stops = gradient_stops(cells);
        if stops.len() < 2 {
            return solid;
        }
        let direction = cell_number(cells, "FillGradientDir", 0.0);
        if direction == 0.0 {
            // The angle runs clockwise from left-to-right on the page, as in
            // Office: 90° goes from the top down. Local coordinates point up.
            let mut angle = cell_number(cells, "FillGradientAngle", std::f64::consts::FRAC_PI_2);
            if cell_number(cells, "RotateGradientWithShape", 1.0) == 0.0 {
                angle += page_angle;
            }
            return linear_across(width, height, (angle.cos(), -angle.sin()), stops);
        }
        // Radial gradients start at a corner, an edge's middle or the centre.
        // Rectangular and path gradients have no SVG counterpart and are drawn
        // as radial ones from the same point.
        let (w, h) = (width, height);
        let centre = match direction as i32 {
            1 | 8 => (w, 0.0),
            2 | 9 => (0.0, 0.0),
            4 => (w / 2.0, 0.0),
            5 => (w / 2.0, h),
            6 | 11 => (w, h),
            7 | 12 => (0.0, h),
            _ => (w / 2.0, h / 2.0),
        };
        return radial_from(width, height, centre, stops);
    }
    if !(25.0..41.0).contains(&pattern) {
        return solid;
    }
    // Visio 2003–2010 gradients run between the background and foreground
    // colors, as LibreOffice reads them.
    let background = cells
        .get("FillBkgnd")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#ffffff".into());
    let background_opacity = opacity(cells, "FillBkgndTrans");
    let stop = |offset: f64, foreground_stop: bool| GradientStop {
        offset,
        color: if foreground_stop {
            foreground.clone()
        } else {
            background.clone()
        },
        opacity: if foreground_stop {
            foreground_opacity
        } else {
            background_opacity
        },
    };
    let to_foreground = vec![stop(0.0, false), stop(1.0, true)];
    let from_foreground = vec![stop(0.0, true), stop(1.0, false)];
    let axial = vec![stop(0.0, true), stop(0.5, false), stop(1.0, true)];
    let diagonal = std::f64::consts::FRAC_1_SQRT_2;
    // Directions from the background toward the foreground, in the shape's
    // coordinates (y up).
    let (w, h) = (width, height);
    match pattern as i32 {
        25 => linear_across(w, h, (-1.0, 0.0), to_foreground),
        26 => linear_across(w, h, (1.0, 0.0), axial),
        27 => linear_across(w, h, (1.0, 0.0), to_foreground),
        28 => linear_across(w, h, (0.0, 1.0), to_foreground),
        29 => linear_across(w, h, (0.0, 1.0), axial),
        30 => linear_across(w, h, (0.0, -1.0), to_foreground),
        31 => linear_across(w, h, (-diagonal, diagonal), to_foreground),
        32 => linear_across(w, h, (diagonal, diagonal), to_foreground),
        33 => linear_across(w, h, (-diagonal, -diagonal), to_foreground),
        34 => linear_across(w, h, (diagonal, -diagonal), to_foreground),
        36 => radial_from(w, h, (0.0, h), from_foreground),
        37 => radial_from(w, h, (w, h), from_foreground),
        38 => radial_from(w, h, (0.0, 0.0), from_foreground),
        39 => radial_from(w, h, (w, 0.0), from_foreground),
        // 35 is rectangular from the centre, drawn as radial; 40 is radial.
        _ => radial_from(w, h, (w / 2.0, h / 2.0), from_foreground),
    }
}

/// A linear gradient across a `width` × `height` box along the unit vector
/// `(dx, dy)`, with the first stop at the box's first corner in that
/// direction and the last at the opposite one.
fn linear_across(width: f64, height: f64, (dx, dy): (f64, f64), stops: Vec<GradientStop>) -> Paint {
    let half = (width * dx.abs() + height * dy.abs()) / 2.0;
    let (cx, cy) = (width / 2.0, height / 2.0);
    Paint::LinearGradient(Box::new(LinearGradient {
        x1: cx - dx * half,
        y1: cy - dy * half,
        x2: cx + dx * half,
        y2: cy + dy * half,
        stops,
    }))
}

/// A radial gradient from `centre` that reaches the box's farthest corner.
fn radial_from(width: f64, height: f64, (cx, cy): (f64, f64), stops: Vec<GradientStop>) -> Paint {
    let radius = [(0.0, 0.0), (width, 0.0), (0.0, height), (width, height)]
        .iter()
        .map(|(x, y)| (x - cx).hypot(y - cy))
        .fold(0.0, f64::max);
    Paint::RadialGradient(Box::new(RadialGradient {
        fx: cx,
        fy: cy,
        fr: 0.0,
        cx,
        cy,
        radius,
        transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        stops,
    }))
}

/// How LibreOffice draws Visio's hatch patterns 2–24: lines in one, two or
/// three directions, turned by an angle in degrees, this far apart in inches.
const HATCHES: [(u8, f64, f64); 23] = [
    (1, 45.0, 0.1),
    (2, 0.0, 0.1),
    (2, 45.0, 0.1),
    (1, 315.0, 0.1),
    (1, 0.0, 0.1),
    (1, 90.0, 0.1),
    (3, 0.0, 0.05),
    (3, 0.0, 0.05),
    (3, 0.0, 0.05),
    (3, 0.0, 0.05),
    (3, 0.0, 0.05),
    (1, 0.0, 0.05),
    (1, 90.0, 0.05),
    (1, 315.0, 0.05),
    (1, 45.0, 0.05),
    (3, 0.0, 0.05),
    (3, 0.0, 0.05),
    (1, 0.0, 0.05),
    (1, 90.0, 0.05),
    (1, 315.0, 0.05),
    (1, 45.0, 0.05),
    (2, 0.0, 0.05),
    (3, 0.0, 0.05),
];

/// The hatch of `FillPattern` 2–24 as a tiling pattern on the page: lines
/// in the foreground color over the background color, unless the background
/// is fully transparent. Shapes with the same hatch share one pattern.
pub(super) fn hatch_fill(
    context: &mut RenderContext<'_>,
    cells: &HashMap<String, String>,
) -> Option<Paint> {
    let pattern = cell_number(cells, "FillPattern", 1.0);
    if cell_number(cells, "FillGradientEnabled", 0.0) != 0.0 || !(2.0..25.0).contains(&pattern) {
        return None;
    }
    let (directions, rotation, distance) = HATCHES[pattern as usize - 2];
    let foreground = cells
        .get("FillForegnd")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#000000".into());
    let background = cells
        .get("FillBkgnd")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#ffffff".into());
    let foreground_opacity = opacity(cells, "FillForegndTrans");
    let background_opacity = opacity(cells, "FillBkgndTrans");
    let solid_background = background_opacity > 0.0;
    let fill_opacity = if solid_background {
        foreground_opacity.min(background_opacity)
    } else {
        foreground_opacity
    };
    let key = format!("{pattern}|{foreground}|{background}|{solid_background}");
    if let Some(id) = context.patterns.get(&key) {
        return Some(Paint::PatternRef {
            id: id.clone(),
            opacity: fill_opacity,
        });
    }
    if context.patterns.len() >= MAX_VSDX_PATTERNS {
        return None;
    }
    let id = format!(
        "visio-pattern-{}-{}",
        context.page.number,
        context.patterns.len() + 1
    );
    let d = context.paper(distance);
    let mut nodes = Vec::new();
    let path = |id: String, d: String, fill: Paint, stroke: Stroke| Node::Path {
        id,
        d,
        fill_rule: "nonzero".into(),
        fill,
        stroke,
        transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        clip_id: None,
        meta: SourceMeta::default(),
    };
    if solid_background {
        nodes.push(path(
            format!("{id}-background"),
            format!("M 0 0 L {d} 0 L {d} {d} L 0 {d} Z"),
            Paint::solid(background),
            Stroke::default(),
        ));
    }
    let half = d / 2.0;
    let mut lines = format!("M 0 {half} L {d} {half}");
    if directions >= 2 {
        lines.push_str(&format!(" M {half} 0 L {half} {d}"));
    }
    if directions >= 3 {
        lines.push_str(&format!(" M 0 0 L {d} {d}"));
    }
    nodes.push(path(
        format!("{id}-lines"),
        lines,
        Paint::None,
        Stroke {
            paint: Paint::solid(foreground),
            width: context.paper(0.75 / 72.0),
            line_cap: LineCap::Square,
            ..Stroke::default()
        },
    ));
    let (sin, cos) = rotation.to_radians().sin_cos();
    context.page.patterns.push(TilingPatternDefinition {
        id: id.clone(),
        x: 0.0,
        y: 0.0,
        width: d,
        height: d,
        transform: [cos, sin, -sin, cos, 0.0, 0.0],
        nodes,
    });
    context.patterns.insert(key, id.clone());
    Some(Paint::PatternRef {
        id,
        opacity: fill_opacity,
    })
}

/// Distinct hatch patterns defined on one page.
const MAX_VSDX_PATTERNS: usize = 4_096;

/// Prefix of the cells of `FillGradient` rows, which are kept with the
/// shape's other cells (`FillGradient.0.GradientStopColor`) so that masters
/// and styles supply them row by row.
pub(super) const GRADIENT_PREFIX: &str = "FillGradient.";
pub(super) const MAX_GRADIENT_STOPS: usize = 10;

fn gradient_stops(cells: &HashMap<String, String>) -> Vec<GradientStop> {
    let mut rows: BTreeMap<(u64, &str), HashMap<&str, &str>> = BTreeMap::new();
    for (name, value) in cells {
        let Some(rest) = name.strip_prefix(GRADIENT_PREFIX) else {
            continue;
        };
        let Some((ix, cell)) = rest.split_once('.') else {
            continue;
        };
        let order = ix.parse::<u64>().unwrap_or(u64::MAX);
        rows.entry((order, ix))
            .or_default()
            .insert(cell, value.as_str());
    }
    let mut stops: Vec<GradientStop> = rows
        .values()
        .filter(|row| row.get("Del") != Some(&"1"))
        .take(MAX_GRADIENT_STOPS)
        .filter_map(|row| {
            let color = parse_visio_color(row.get("GradientStopColor")?)?;
            let offset = fraction(row.get("GradientStopPosition").copied().unwrap_or("0"))?;
            let transparency = fraction(row.get("GradientStopColorTrans").copied().unwrap_or("0"))?;
            Some(GradientStop {
                offset: offset.clamp(0.0, 1.0),
                color,
                opacity: (1.0 - transparency).clamp(0.0, 1.0),
            })
        })
        .collect();
    stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    stops
}

/// A number written as a fraction (0.4) or a percentage (40%).
pub(super) fn fraction(value: &str) -> Option<f64> {
    let value = value.trim();
    let number = match value.strip_suffix('%') {
        Some(percent) => percent.trim().parse::<f64>().ok()? / 100.0,
        None => value.parse::<f64>().ok()?,
    };
    number.is_finite().then_some(number)
}

/// Visio's page default shadow offset, in inches to the right and up.
pub(super) const DEFAULT_SHADOW_OFFSET: (f64, f64) = (0.125, -0.125);

/// A shape's drop shadow: its geometry again, in one color, moved by an
/// offset given in page points.
pub(super) struct Shadow {
    pub(super) color: String,
    pub(super) opacity: f64,
    pub(super) dx: f64,
    pub(super) dy: f64,
    /// `ShapeShdwBlur` in points; a blurred shadow is drawn with a filter.
    pub(super) blur: f64,
}

impl Shadow {
    pub(super) fn outer(&self) -> OuterShadow {
        OuterShadow {
            color: self.color.clone(),
            opacity: self.opacity,
            blur_radius: self.blur,
            distance: self.dx.hypot(self.dy),
            direction_degrees: self.dy.atan2(self.dx).to_degrees(),
        }
    }
}

/// The glow of `GlowSize`, in points, around the shape's outline.
pub(super) fn shape_glow(cells: &HashMap<String, String>) -> Option<GlowEffect> {
    let radius = cell_number(cells, "GlowSize", 0.0) * 72.0;
    if !(radius.is_finite() && radius > 0.0) {
        return None;
    }
    let color = cells
        .get("GlowColor")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#ffffff".into());
    Some(GlowEffect {
        color,
        opacity: opacity(cells, "GlowColorTrans"),
        radius: radius.min(512.0),
    })
}

/// The shadow set by `ShdwPattern`. Shadow types 0 (the page's default)
/// take the page's offset; simple and oblique shadows take the shape's own.
/// Pattern and oblique shadows are drawn as simple solid ones.
pub(super) fn shape_shadow(
    cells: &HashMap<String, String>,
    page_offset: (f64, f64),
) -> Option<Shadow> {
    let pattern = cell_number(cells, "ShdwPattern", 0.0);
    if pattern < 1.0 {
        return None;
    }
    let color = cells
        .get("ShdwForegnd")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#000000".into());
    let (x, y) = if cell_number(cells, "ShapeShdwType", 0.0) == 0.0 {
        page_offset
    } else {
        (
            cell_number(cells, "ShapeShdwOffsetX", DEFAULT_SHADOW_OFFSET.0),
            cell_number(cells, "ShapeShdwOffsetY", DEFAULT_SHADOW_OFFSET.1),
        )
    };
    let (dx, dy) = (x * 72.0, -y * 72.0);
    if !(dx.is_finite() && dy.is_finite()) || dx.abs().max(dy.abs()) > 72.0 * 1000.0 {
        return None;
    }
    let blur = cell_number(cells, "ShapeShdwBlur", 0.0) * 72.0;
    Some(Shadow {
        color,
        opacity: opacity(cells, "ShdwForegndTrans"),
        dx,
        dy,
        blur: if blur.is_finite() {
            blur.clamp(0.0, 512.0)
        } else {
            0.0
        },
    })
}

/// `1 - transparency`, from a cell such as `FillForegndTrans` written as a
/// fraction (0.4) or a percentage (40%).
pub(super) fn opacity(cells: &HashMap<String, String>, name: &str) -> f64 {
    let Some(value) = cells.get(name) else {
        return 1.0;
    };
    let value = value.trim();
    let transparency = match value.strip_suffix('%') {
        Some(percent) => percent.trim().parse::<f64>().map(|value| value / 100.0),
        None => value.parse::<f64>(),
    };
    match transparency {
        Ok(value) if value.is_finite() => (1.0 - value).clamp(0.0, 1.0),
        _ => 1.0,
    }
}

/// Dash patterns for Visio's line patterns, in multiples of the line width.
pub(super) fn line_dashes(pattern: f64, width: f64) -> Vec<f64> {
    let unit = width.max(0.75 / 72.0);
    let pattern: &[f64] = match pattern as i32 {
        2 => &[4.0, 3.0],
        3 => &[1.0, 2.0],
        4 => &[4.0, 2.0, 1.0, 2.0],
        5 => &[4.0, 2.0, 1.0, 2.0, 1.0, 2.0],
        6 => &[4.0, 2.0, 4.0, 2.0, 1.0, 2.0],
        7 => &[8.0, 3.0],
        8 => &[8.0, 2.0, 3.0, 2.0],
        9 => &[6.0, 3.0],
        10 => &[1.0, 1.0],
        11..=23 => &[4.0, 3.0],
        _ => &[],
    };
    pattern.iter().map(|value| value * unit).collect()
}

/// The line of a shape. `LineWeight` is in paper inches; the stroke is in
/// drawing units, `scale` paper inches each.
pub(super) fn line_stroke(cells: &HashMap<String, String>, scale: f64) -> Stroke {
    if cell_number(cells, "LinePattern", 1.0) == 0.0 {
        return Stroke::default();
    }
    let color = cells
        .get("LineColor")
        .and_then(|value| parse_visio_color(value))
        .unwrap_or_else(|| "#334155".into());
    let width = cell_number(cells, "LineWeight", 0.01);
    let width = if width.is_finite() && (0.0..=1.0).contains(&width) {
        width
    } else {
        0.01
    } / scale;
    Stroke {
        paint: Paint::Solid {
            color,
            opacity: opacity(cells, "LineColorTrans"),
        },
        width,
        // Visio's LineCap: 0 round (the default), 1 square, 2 extended.
        line_cap: match cell_number(cells, "LineCap", 0.0) as i32 {
            1 => LineCap::Butt,
            2 => LineCap::Square,
            _ => LineCap::Round,
        },
        line_join: LineJoin::Round,
        miter_limit: 4.0,
        dash_array: line_dashes(cell_number(cells, "LinePattern", 1.0), width),
        ..Stroke::default()
    }
}

/// Visio's built-in colors 0–23, which a color cell may name by index.
const STANDARD_COLORS: [&str; 24] = [
    "#000000", "#FFFFFF", "#FF0000", "#00FF00", "#0000FF", "#FFFF00", "#FF00FF", "#00FFFF",
    "#800000", "#008000", "#000080", "#808000", "#800080", "#008080", "#C0C0C0", "#E6E6E6",
    "#CDCDCD", "#B3B3B3", "#9A9A9A", "#808080", "#666666", "#4D4D4D", "#333333", "#1A1A1A",
];

pub(super) fn parse_visio_color(value: &str) -> Option<String> {
    let value = value.trim();
    if let Ok(index) = value.parse::<usize>() {
        return STANDARD_COLORS.get(index).map(|color| (*color).to_owned());
    }
    if value.starts_with('#') {
        let color = value.trim_start_matches('#');
        if color.len() == 6 && color.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Some(format!("#{}", color.to_ascii_uppercase()));
        }
    }
    let inside = value
        .strip_prefix("RGB(")
        .or_else(|| value.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let values = inside
        .split(',')
        .map(|value| value.trim().parse::<u8>().ok())
        .collect::<Option<Vec<_>>>()?;
    if values.len() != 3 {
        return None;
    }
    Some(format!(
        "#{:02X}{:02X}{:02X}",
        values[0], values[1], values[2]
    ))
}
