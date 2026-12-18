//! 2D CAD geometry calculations and conversion to SVG path strings.

use std::f64::consts::PI;

/// A 2D bounding box representing `[min_x, min_y, max_x, max_y]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BBox {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl Default for BBox {
    fn default() -> Self {
        Self {
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }
}

impl BBox {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, x: f64, y: f64) {
        if x.is_finite() {
            if x < self.min_x {
                self.min_x = x;
            }
            if x > self.max_x {
                self.max_x = x;
            }
        }
        if y.is_finite() {
            if y < self.min_y {
                self.min_y = y;
            }
            if y > self.max_y {
                self.max_y = y;
            }
        }
    }

    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
            && self.min_x <= self.max_x
            && self.min_y <= self.max_y
    }

    #[must_use]
    pub fn width(&self) -> f64 {
        if self.is_valid() {
            (self.max_x - self.min_x).max(0.0)
        } else {
            0.0
        }
    }

    #[must_use]
    pub fn height(&self) -> f64 {
        if self.is_valid() {
            (self.max_y - self.min_y).max(0.0)
        } else {
            0.0
        }
    }
}

/// Formats a coordinate float compactly with precision up to 5 decimal places.
#[must_use]
pub fn fmt_coord(v: f64) -> String {
    if !v.is_finite() {
        return "0".into();
    }
    let rounded = (v * 100_000.0).round() / 100_000.0;
    if rounded == 0.0 {
        "0".into()
    } else {
        let mut s = format!("{rounded:.5}");
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
        s
    }
}

/// Robust float parser for CAD files (STEP, IGES, DXF, G-code, Excellon, STL).
/// Handles omitted leading zeros (e.g. `.5`, `-.5`, `+.5`).
///
/// A literal that overflows (`1e999`) or spells `inf` or `NaN` is not a
/// coordinate: it is rejected like any other unreadable number, because one
/// such value turns a whole model's bounding box, and every path on the
/// page, into `inf`.
#[must_use]
pub fn parse_cad_float(s: &str) -> Option<f64> {
    parse_cad_float_unchecked(s).filter(|value| value.is_finite())
}

fn parse_cad_float_unchecked(s: &str) -> Option<f64> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = trimmed.parse::<f64>() {
        return Some(v);
    }
    if trimmed.starts_with('.') {
        format!("0{trimmed}").parse().ok()
    } else if let Some(rest) = trimmed.strip_prefix("-.") {
        format!("-0.{rest}").parse().ok()
    } else if let Some(rest) = trimmed.strip_prefix("+.") {
        format!("+0.{rest}").parse().ok()
    } else {
        None
    }
}

/// Converts an angle in degrees to radians.
#[must_use]
pub fn deg_to_rad(deg: f64) -> f64 {
    deg * PI / 180.0
}

/// Generates an SVG path for a full circle at `(cx, cy)` with radius `r`.
#[must_use]
pub fn circle_path(cx: f64, cy: f64, r: f64) -> String {
    if !r.is_finite() || r <= 0.0 {
        return String::new();
    }
    let x1 = cx - r;
    let x2 = cx + r;
    format!(
        "M {} {} A {} {} 0 1 0 {} {} A {} {} 0 1 0 {} {} Z",
        fmt_coord(x1),
        fmt_coord(cy),
        fmt_coord(r),
        fmt_coord(r),
        fmt_coord(x2),
        fmt_coord(cy),
        fmt_coord(r),
        fmt_coord(r),
        fmt_coord(x1),
        fmt_coord(cy)
    )
}

/// Generates an SVG path arc from `(x1, y1)` to `(x2, y2)` with a given DXF bulge factor.
///
/// In DXF, `bulge = tan(theta / 4)`, where `theta` is the included angle.
/// A positive bulge means counter-clockwise (CCW), negative means clockwise (CW).
/// When mapped to SVG coordinates (where Y grows downwards), a CCW CAD arc becomes
/// a CW SVG arc (sweep-flag = 1) if no prior Y-flip was done on points, or sweep-flag = 0
/// if points `(x1, y1)` and `(x2, y2)` have already been flipped into SVG coordinates.
/// Here we assume `y_is_flipped` indicates whether the points are already in SVG display space.
#[must_use]
pub fn bulge_to_svg_arc(
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    bulge: f64,
    y_is_flipped: bool,
) -> String {
    if !bulge.is_finite() || bulge.abs() < 1e-9 {
        return format!("L {} {}", fmt_coord(x2), fmt_coord(y2));
    }
    let dx = x2 - x1;
    let dy = y2 - y1;
    let chord_len = (dx * dx + dy * dy).sqrt();
    if chord_len < 1e-9 {
        return String::new();
    }
    // Radius formula: R = (chord / 2) * (1 + bulge^2) / (2 * |bulge|)
    let r = (chord_len * (1.0 + bulge * bulge)) / (4.0 * bulge.abs());
    let large_arc = if bulge.abs() > 1.0 { 1 } else { 0 };
    // Reflecting CAD Y into page space reverses the signed sweep.
    // A positive bulge from left to right passes below the chord in
    // CAD and must still appear below it on the page (SVG sweep 0).
    let sweep = u8::from((bulge > 0.0) != y_is_flipped);

    format!(
        "A {} {} 0 {} {} {} {}",
        fmt_coord(r),
        fmt_coord(r),
        large_arc,
        sweep,
        fmt_coord(x2),
        fmt_coord(y2)
    )
}

/// Adds the extent of one polyline segment from `(x1, y1)` to `(x2, y2)`
/// with a DXF bulge to `bbox`, in CAD coordinates (Y up).
///
/// A straight segment contributes its two ends. A bulged one also
/// contributes every point where the arc that [`bulge_to_svg_arc`] draws is
/// furthest left, right, up or down, so the page is sized for the curve
/// rather than for its chord. The same thresholds decide what counts as
/// straight or degenerate, so the measured shape is the drawn one.
pub fn update_bbox_with_bulge_segment(
    bbox: &mut BBox,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    bulge: f64,
) {
    bbox.update(x1, y1);
    bbox.update(x2, y2);
    if !bulge.is_finite() || bulge.abs() < 1e-9 {
        return;
    }
    let dx = x2 - x1;
    let dy = y2 - y1;
    let chord_len = dx.hypot(dy);
    if !chord_len.is_finite() || chord_len < 1e-9 {
        return;
    }
    // The centre lies on the chord's perpendicular bisector, to the left of
    // the direction of travel for a counter-clockwise (positive) minor arc.
    let offset = (1.0 - bulge * bulge) / (4.0 * bulge);
    let cx = (x1 + x2) / 2.0 - dy * offset;
    let cy = (y1 + y2) / 2.0 + dx * offset;
    let r = (chord_len * (1.0 + bulge * bulge)) / (4.0 * bulge.abs());
    if !(cx.is_finite() && cy.is_finite() && r.is_finite()) {
        return;
    }
    let start = (y1 - cy).atan2(x1 - cx);
    let included = 4.0 * bulge.abs().atan();
    for (quadrant, (ux, uy)) in [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)]
        .into_iter()
        .enumerate()
    {
        let angle = quadrant as f64 * (PI / 2.0);
        // Angle travelled from the start to this axis direction, measured
        // the way the arc turns.
        let travelled = if bulge > 0.0 {
            (angle - start).rem_euclid(2.0 * PI)
        } else {
            (start - angle).rem_euclid(2.0 * PI)
        };
        if travelled <= included {
            bbox.update(cx + r * ux, cy + r * uy);
        }
    }
}

/// Generates an SVG path segment for an ARC entity given in CAD coordinates
/// with center `(cx, cy)`, radius `r`, start angle (deg), and end angle (deg).
///
/// If `y_is_flipped` is true, the center coordinates and angles are assumed
/// mapped to SVG coordinate space.
#[must_use]
pub fn arc_to_svg_path(
    cx: f64,
    cy: f64,
    r: f64,
    start_deg: f64,
    end_deg: f64,
    y_is_flipped: bool,
) -> String {
    if r <= 0.0 {
        return String::new();
    }
    // Into (0, 360] by `rem_euclid`: repeated additions of 360 stop
    // changing the value long before a hostile 1e308 degrees is reached.
    let mut sweep_angle = (end_deg - start_deg).rem_euclid(360.0);
    if sweep_angle <= 0.0 {
        sweep_angle = 360.0;
    }

    let start_rad = deg_to_rad(start_deg);
    let end_rad = deg_to_rad(end_deg);

    let (start_x, start_y, end_x, end_y, sweep_flag) = if y_is_flipped {
        // Y is down: CAD angle theta has y = cy - r * sin(theta)
        let sx = cx + r * start_rad.cos();
        let sy = cy - r * start_rad.sin();
        let ex = cx + r * end_rad.cos();
        let ey = cy - r * end_rad.sin();
        // In SVG coordinates, a CCW CAD arc moves in the direction of increasing screen angle (CW)
        (sx, sy, ex, ey, 0)
    } else {
        let sx = cx + r * start_rad.cos();
        let sy = cy + r * start_rad.sin();
        let ex = cx + r * end_rad.cos();
        let ey = cy + r * end_rad.sin();
        (sx, sy, ex, ey, 1)
    };

    let large_arc = if sweep_angle > 180.0 { 1 } else { 0 };

    format!(
        "M {} {} A {} {} 0 {} {} {} {}",
        fmt_coord(start_x),
        fmt_coord(start_y),
        fmt_coord(r),
        fmt_coord(r),
        large_arc,
        sweep_flag,
        fmt_coord(end_x),
        fmt_coord(end_y)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bbox_calculation() {
        let mut bbox = BBox::new();
        assert!(!bbox.is_valid());
        bbox.update(10.0, 20.0);
        bbox.update(50.0, -10.0);
        assert!(bbox.is_valid());
        assert_eq!(bbox.min_x, 10.0);
        assert_eq!(bbox.max_x, 50.0);
        assert_eq!(bbox.min_y, -10.0);
        assert_eq!(bbox.max_y, 20.0);
        assert_eq!(bbox.width(), 40.0);
        assert_eq!(bbox.height(), 30.0);
    }

    #[test]
    fn test_circle_path() {
        let path = circle_path(100.0, 100.0, 50.0);
        assert!(path.starts_with("M 50 100 A 50 50 0 1 0 150 100"));
        assert!(path.ends_with("Z"));
    }

    #[test]
    fn test_bulge_to_arc() {
        // Bulge = 1.0 is a semicircle (180 deg)
        let arc_cmd = bulge_to_svg_arc(0.0, 0.0, 100.0, 0.0, 1.0, true);
        assert_eq!(arc_cmd, "A 50 50 0 0 0 100 0");
        assert_eq!(
            bulge_to_svg_arc(0., 0., 100., 0., -1., true),
            "A 50 50 0 0 1 100 0"
        );
        // The same curve reflected in X starts on the right and has
        // negative bulge. Its midpoint must remain below the chord.
        assert_eq!(
            bulge_to_svg_arc(100., 0., 0., 0., -1., true),
            "A 50 50 0 0 1 0 0"
        );
        assert_eq!(
            bulge_to_svg_arc(0., 0., 100., 0., 2., true),
            "A 62.5 62.5 0 1 0 100 0"
        );
        assert_eq!(
            bulge_to_svg_arc(0., 0., 100., 0., 1., false),
            "A 50 50 0 0 1 100 0"
        );

        // Bulge = 0.0 is a straight line
        let line_cmd = bulge_to_svg_arc(0.0, 0.0, 100.0, 0.0, 0.0, true);
        assert_eq!(line_cmd, "L 100 0");
    }

    fn bulge_bounds(x1: f64, y1: f64, x2: f64, y2: f64, bulge: f64) -> [f64; 4] {
        let mut bbox = BBox::new();
        update_bbox_with_bulge_segment(&mut bbox, x1, y1, x2, y2, bulge);
        [bbox.min_x, bbox.min_y, bbox.max_x, bbox.max_y]
    }

    fn assert_bounds(actual: [f64; 4], expected: [f64; 4]) {
        for (a, e) in actual.iter().zip(expected) {
            assert!((a - e).abs() < 1e-9, "{actual:?} != {expected:?}");
        }
    }

    #[test]
    fn bulge_segment_bounds_follow_the_drawn_side() {
        // CAD Y is up: a counter-clockwise semicircle from left to right
        // passes below its chord, a clockwise one above it.
        assert_bounds(bulge_bounds(0., 0., 100., 0., 1.), [0., -50., 100., 0.]);
        assert_bounds(bulge_bounds(0., 0., 100., 0., -1.), [0., 0., 100., 50.]);
        // Reversing the chord swaps the side for the same sign.
        assert_bounds(bulge_bounds(100., 0., 0., 0., 1.), [0., 0., 100., 50.]);
        assert_bounds(bulge_bounds(100., 0., 0., 0., -1.), [0., -50., 100., 0.]);
        // The X-mirrored twin of the first curve (reflected chord, negated
        // bulge) is the same shape on the other side of the Y axis.
        assert_bounds(bulge_bounds(0., 0., -100., 0., -1.), [-100., -50., 0., 0.]);
        // Vertical chord.
        assert_bounds(bulge_bounds(0., 0., 0., 100., 1.), [0., 0., 50., 100.]);
    }

    #[test]
    fn bulge_segment_bounds_cover_minor_and_major_arcs() {
        // Bulge 0.5: radius 62.5, centre 37.5 above the chord, sagitta 25.
        assert_bounds(bulge_bounds(0., 0., 100., 0., 0.5), [0., -25., 100., 0.]);
        // Bulge 2: the same circle size, but the arc is the long way round
        // and so wider than its chord. Sagitta = bulge * chord / 2 = 100.
        assert_bounds(
            bulge_bounds(0., 0., 100., 0., 2.),
            [-12.5, -100., 112.5, 0.],
        );
        assert_bounds(
            bulge_bounds(0., 0., 100., 0., -2.),
            [-12.5, 0., 112.5, 100.],
        );
        // A diagonal quarter-ish arc: every sampled point of the arc must be
        // inside the bounds, and the bounds must be tight.
        for &(x1, y1, x2, y2, bulge) in &[
            (3.0, -2.0, 11.0, 7.0, 0.3),
            (3.0, -2.0, 11.0, 7.0, -1.7),
            (-5.0, 4.0, -9.0, -6.0, 4.0),
            (1.0, 1.0, 2.0, 1.5, -0.125),
        ] {
            let b = bulge_bounds(x1, y1, x2, y2, bulge);
            let (dx, dy): (f64, f64) = (x2 - x1, y2 - y1);
            let offset = (1.0 - bulge * bulge) / (4.0 * bulge);
            let (cx, cy) = ((x1 + x2) / 2.0 - dy * offset, (y1 + y2) / 2.0 + dx * offset);
            let r = dx.hypot(dy) * (1.0 + bulge * bulge) / (4.0 * bulge.abs());
            let start = (y1 - cy).atan2(x1 - cx);
            let total = 4.0 * bulge.atan();
            let mut sampled = BBox::new();
            for step in 0..=20_000 {
                let a = start + total * f64::from(step) / 20_000.0;
                sampled.update(cx + r * a.cos(), cy + r * a.sin());
            }
            // The sampled arc ends at the second vertex.
            let end = start + total;
            assert!((cx + r * end.cos() - x2).abs() < 1e-9);
            assert!((cy + r * end.sin() - y2).abs() < 1e-9);
            let s = [sampled.min_x, sampled.min_y, sampled.max_x, sampled.max_y];
            for (a, e) in b.iter().zip(s) {
                assert!((a - e).abs() < 1e-6, "{b:?} != {s:?} for bulge {bulge}");
            }
        }
    }

    #[test]
    fn bulge_segment_bounds_guard_straight_and_degenerate_input() {
        let chord = [0., 0., 100., 0.];
        assert_bounds(bulge_bounds(0., 0., 100., 0., 0.), chord);
        assert_bounds(bulge_bounds(0., 0., 100., 0., 1e-12), chord);
        assert_bounds(bulge_bounds(0., 0., 100., 0., f64::NAN), chord);
        assert_bounds(bulge_bounds(0., 0., 100., 0., f64::INFINITY), chord);
        // Coincident ends draw nothing, whatever the bulge says.
        assert_bounds(bulge_bounds(7., 8., 7., 8., 1.), [7., 8., 7., 8.]);
        // Overflowing radius: keep the chord instead of an infinite box.
        let b = bulge_bounds(0., 0., 1e300, 0., 1e300);
        assert!(b.iter().all(|v| v.is_finite()));
    }
}
