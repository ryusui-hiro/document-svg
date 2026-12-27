//! The page's own units: rectangles, the path strings a shape is drawn from,
//! and the transforms that turn, flip and place it.
//!
//! `open_corner_path` and `corner_radius` follow the source of mxGraph
//! (Apache-2.0) closely. See `THIRD_PARTY_NOTICES.md`.

use super::*;

/// Every coordinate and length read from a model is held inside this many
/// pixels of the origin.
///
/// A drawing is measured in screen pixels, so a million of them is already
/// hundreds of metres of paper: past that the file is broken rather than large,
/// and letting the value through would put a 300-digit number in the SVG's own
/// width and leave nothing a renderer could use.
pub(super) const MAX_COORDINATE: f64 = 1_000_000.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Rect {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
}

impl Rect {
    pub(super) fn center(self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    pub(super) fn right(self) -> f64 {
        self.x + self.width
    }

    pub(super) fn bottom(self) -> f64 {
        self.y + self.height
    }

    pub(super) fn grow(self, amount: f64) -> Self {
        Self {
            x: self.x - amount,
            y: self.y - amount,
            width: self.width + amount * 2.0,
            height: self.height + amount * 2.0,
        }
    }
}

/// Hold a value read from the model inside the coordinate range, so later
/// arithmetic cannot reach infinity and the SVG cannot inherit a number no
/// renderer can use.
pub(super) fn bounded(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(-MAX_COORDINATE, MAX_COORDINATE)
    } else {
        0.0
    }
}

/// Three decimals, written the way every SVG writer here does (`crate::svg::number`).
pub(super) fn n(value: f64) -> String {
    crate::svg::number(value, 3)
}

pub(super) fn rectangle_path(rect: Rect) -> String {
    format!(
        "M {} {} H {} V {} H {} Z",
        n(rect.x),
        n(rect.y),
        n(rect.right()),
        n(rect.bottom()),
        n(rect.x)
    )
}

pub(super) fn rounded_rect_path(rect: Rect, radius: f64) -> String {
    oval_rect_path(rect, radius, radius)
}

/// A rectangle whose corners are quarters of an ellipse rather than of a
/// circle, which is the form `mxAbstractCanvas2D.roundrect` takes.
pub(super) fn oval_rect_path(rect: Rect, rx: f64, ry: f64) -> String {
    let rx = rx.min(rect.width / 2.0).max(0.0);
    let ry = ry.min(rect.height / 2.0).max(0.0);
    if rx <= 0.0 || ry <= 0.0 {
        return rectangle_path(rect);
    }
    format!(
        "M {} {} H {} A {rx} {ry} 0 0 1 {} {} V {} A {rx} {ry} 0 0 1 {} {} H {} A {rx} {ry} 0 0 1 {} {} V {} A {rx} {ry} 0 0 1 {} {} Z",
        n(rect.x + rx),
        n(rect.y),
        n(rect.right() - rx),
        n(rect.right()),
        n(rect.y + ry),
        n(rect.bottom() - ry),
        n(rect.right() - rx),
        n(rect.bottom()),
        n(rect.x + rx),
        n(rect.x),
        n(rect.bottom() - ry),
        n(rect.y + ry),
        n(rect.x + rx),
        n(rect.y),
        rx = n(rx),
        ry = n(ry),
    )
}

pub(super) fn ellipse_path(rect: Rect) -> String {
    let (cx, cy) = rect.center();
    let (rx, ry) = (rect.width / 2.0, rect.height / 2.0);
    format!(
        "M {} {} A {} {} 0 1 0 {} {} A {} {} 0 1 0 {} {} Z",
        n(cx - rx),
        n(cy),
        n(rx),
        n(ry),
        n(cx + rx),
        n(cy),
        n(rx),
        n(ry),
        n(cx - rx),
        n(cy)
    )
}

pub(super) fn polygon_path(points: &[(f64, f64)]) -> String {
    let mut path = String::new();
    for (index, (x, y)) in points.iter().enumerate() {
        path.push_str(if index == 0 { "M " } else { " L " });
        path.push_str(&n(*x));
        path.push(' ');
        path.push_str(&n(*y));
    }
    path.push_str(" Z");
    path
}

/// A closed outline through `points`, with its corners rounded when the style
/// says `rounded=1`, as draw.io rounds the corners of a shape drawn from
/// points: each corner is cut back by half of `arcSize` (default 20), or half
/// of either side if shorter, and the cut is bridged by a quadratic curve
/// through the corner.
pub(super) fn corner_path(style: &Style, points: &[(f64, f64)]) -> String {
    corner_path_except(style, points, &[])
}

/// The same, leaving the corners at the indices in `sharp` unrounded, as
/// draw.io leaves a callout's tail.
pub(super) fn corner_path_except(style: &Style, points: &[(f64, f64)], sharp: &[usize]) -> String {
    if !style.flag("rounded") || points.len() < 3 {
        return polygon_path(points);
    }
    let arc = style.number("arcsize", 20.0).max(0.0) / 2.0;
    let last = points[points.len() - 1];
    let first = points[0];
    let mut path = format!(
        "M {} {}",
        n(last.0 + (first.0 - last.0) / 2.0),
        n(last.1 + (first.1 - last.1) / 2.0)
    );
    let mut from = (
        last.0 + (first.0 - last.0) / 2.0,
        last.1 + (first.1 - last.1) / 2.0,
    );
    let count = points.len();
    let mut index = 0;
    while index < count {
        let corner = points[index];
        let (dx, dy) = (from.0 - corner.0, from.1 - corner.1);
        if (dx == 0.0 && dy == 0.0) || sharp.contains(&index) {
            path.push_str(&format!(" L {} {}", n(corner.0), n(corner.1)));
            from = corner;
            index += 1;
            continue;
        }
        let distance = (dx * dx + dy * dy).sqrt();
        let cut = arc.min(distance / 2.0) / distance;
        path.push_str(&format!(
            " L {} {}",
            n(corner.0 + dx * cut),
            n(corner.1 + dy * cut)
        ));
        // The next point that does not sit on this corner; past the last
        // corner, the midpoint the outline started from.
        let mut next = if index + 1 < count {
            points[index + 1]
        } else {
            (
                last.0 + (first.0 - last.0) / 2.0,
                last.1 + (first.1 - last.1) / 2.0,
            )
        };
        while index + 1 < count - 1
            && (next.0 - corner.0).round() == 0.0
            && (next.1 - corner.1).round() == 0.0
        {
            index += 1;
            next = points[index + 1];
        }
        let (dx, dy) = (next.0 - corner.0, next.1 - corner.1);
        let distance = (dx * dx + dy * dy).sqrt().max(1.0);
        let cut = arc.min(distance / 2.0) / distance;
        let to = (corner.0 + dx * cut, corner.1 + dy * cut);
        path.push_str(&format!(
            " Q {} {} {} {}",
            n(corner.0),
            n(corner.1),
            n(to.0),
            n(to.1)
        ));
        from = to;
        index += 1;
    }
    path.push_str(" Z");
    path
}

pub(super) fn polyline_path(points: &[(f64, f64)]) -> String {
    let mut path = String::new();
    for (index, (x, y)) in points.iter().enumerate() {
        path.push_str(if index == 0 { "M " } else { " L " });
        path.push_str(&n(*x));
        path.push(' ');
        path.push_str(&n(*y));
    }
    path
}

pub(super) fn line_path(from: (f64, f64), to: (f64, f64)) -> String {
    format!("M {} {} L {} {}", n(from.0), n(from.1), n(to.0), n(to.1))
}

/// A shape's drawn geometry: one outline that takes the fill, plus strokes that
/// sit on top of it, such as the inner bars of a flowchart process.
pub(super) struct Paths {
    pub(super) outline: String,
    pub(super) decorations: Vec<String>,
    /// Whether the outline takes the stroke as well as the fill. A shape that
    /// draws only some of its sides fills the whole outline and strokes those
    /// sides as decorations instead.
    pub(super) stroke_outline: bool,
    /// Further parts painted after the outline, in order: stencils such as a
    /// multi-document's sheets or a sun's rays. A filled part takes the shape's
    /// fill and stroke; the others only its stroke.
    pub(super) layers: Vec<(String, bool)>,
    /// Faces tinted over the fill before the lines are drawn: how strongly,
    /// darker where positive and lighter where negative.
    pub(super) shades: Vec<(String, f64)>,
}

impl Paths {
    pub(super) fn new(outline: String) -> Self {
        Self {
            outline,
            decorations: Vec::new(),
            stroke_outline: true,
            layers: Vec::new(),
            shades: Vec::new(),
        }
    }

    pub(super) fn with(outline: String, decorations: Vec<String>) -> Self {
        Self {
            outline,
            decorations,
            stroke_outline: true,
            layers: Vec::new(),
            shades: Vec::new(),
        }
    }

    pub(super) fn fill_only(outline: String, decorations: Vec<String>) -> Self {
        Self {
            outline,
            decorations,
            stroke_outline: false,
            layers: Vec::new(),
            shades: Vec::new(),
        }
    }
}

/// The line through `points`, left open, with its bends rounded when the style
/// says `rounded=1`: each is cut back by half of `arcSize` (default 20), or
/// half of the way to its neighbour if that is shorter.
pub(super) fn open_corner_path(style: &Style, points: &[(f64, f64)]) -> String {
    let (Some(&first), Some(&last)) = (points.first(), points.last()) else {
        return String::new();
    };
    if !style.flag("rounded") {
        return polyline_path(points);
    }
    let arc = style.number("arcsize", 20.0).max(0.0) / 2.0;
    let mut path = format!("M {} {}", n(first.0), n(first.1));
    let mut from = first;
    for bend in points.windows(2).skip(1) {
        let (corner, next) = (bend[0], bend[1]);
        let cut = |to: (f64, f64)| {
            let (dx, dy) = (to.0 - corner.0, to.1 - corner.1);
            let distance = (dx * dx + dy * dy).sqrt().max(f64::EPSILON);
            let share = arc.min(distance / 2.0) / distance;
            (corner.0 + dx * share, corner.1 + dy * share)
        };
        let (near, far) = (cut(from), cut(next));
        path.push_str(&format!(
            " L {} {} Q {} {} {} {}",
            n(near.0),
            n(near.1),
            n(corner.0),
            n(corner.1),
            n(far.0),
            n(far.1)
        ));
        from = far;
    }
    path.push_str(&format!(" L {} {}", n(last.0), n(last.1)));
    path
}

/// The corner radius mxGraph would use for a rounded rectangle.
pub(super) fn corner_radius(rect: Rect, style: &Style) -> f64 {
    if style.flag("absolutearcsize") {
        // `arcSize` is then a length, `mxConstants.LINE_ARCSIZE` by default,
        // and a corner is never cut back past the middle of a side.
        (style.number("arcsize", 20.0) / 2.0).min(rect.width.min(rect.height) / 2.0)
    } else {
        // `mxConstants.RECTANGLE_ROUNDING_FACTOR` is 0.15 and `arcSize` is the
        // same factor written as a percentage.
        rect.width.min(rect.height) * (style.number("arcsize", 15.0) / 100.0)
    }
}

/// mxGraph draws a `direction` other than east by painting the shape in an
/// upright box and rotating the result about the centre; north and south also
/// swap the box's width and height.
pub(super) fn directed_rect(rect: Rect, direction: &str) -> (Rect, f64) {
    let (cx, cy) = rect.center();
    let swapped = Rect {
        x: cx - rect.height / 2.0,
        y: cy - rect.width / 2.0,
        width: rect.height,
        height: rect.width,
    };
    match direction {
        "north" => (swapped, -90.0),
        "south" => (swapped, 90.0),
        "west" => (rect, 180.0),
        _ => (rect, 0.0),
    }
}

/// Where a cell's own drawing goes: turned to its `direction`, mirrored, then
/// rotated. The mirror acts on what is seen, so on a shape turned on its side
/// `flipH` swaps the drawing's top and bottom.
pub(super) fn cell_transform(rect: Rect, style: &Style, direction_turn: f64) -> Matrix {
    let (flip_h, flip_v) = (style.flag("fliph"), style.flag("flipv"));
    let sideways = direction_turn.abs() == 90.0;
    shape_transform(
        rect,
        style.number("rotation", 0.0) + direction_turn,
        if sideways { flip_v } else { flip_h },
        if sideways { flip_h } else { flip_v },
    )
}

pub(super) fn shape_transform(rect: Rect, degrees: f64, flip_h: bool, flip_v: bool) -> Matrix {
    if degrees == 0.0 && !flip_h && !flip_v {
        return IDENTITY;
    }
    let (cx, cy) = rect.center();
    let mut matrix: Matrix = [1.0, 0.0, 0.0, 1.0, -cx, -cy];
    if flip_h || flip_v {
        let scale: Matrix = [
            if flip_h { -1.0 } else { 1.0 },
            0.0,
            0.0,
            if flip_v { -1.0 } else { 1.0 },
            0.0,
            0.0,
        ];
        matrix = compose(scale, matrix);
    }
    if degrees != 0.0 {
        let radians = degrees * PI / 180.0;
        let (sin, cos) = radians.sin_cos();
        matrix = compose([cos, sin, -sin, cos, 0.0, 0.0], matrix);
    }
    compose([1.0, 0.0, 0.0, 1.0, cx, cy], matrix)
}

/// One step of a path draw.io's own code draws segment by segment.
///
/// The shapes the editor implements in JavaScript are long runs of `moveTo`,
/// `lineTo` and curves over coordinates derived from the shape's own box.
/// Keeping them as steps rather than as formatted strings means the geometry
/// reads the way the editor writes it.
pub(super) enum Step {
    Move(f64, f64),
    Line(f64, f64),
    Curve(f64, f64, f64, f64, f64, f64),
    Quad(f64, f64, f64, f64),
    /// Radii, the large-arc and sweep flags, then the point to end at.
    Arc(f64, f64, u8, u8, f64, f64),
    Close,
}

pub(super) fn path_of(steps: &[Step]) -> String {
    let mut path = String::new();
    for step in steps {
        if !path.is_empty() {
            path.push(' ');
        }
        match step {
            Step::Move(x, y) => path.push_str(&format!("M {} {}", n(*x), n(*y))),
            Step::Line(x, y) => path.push_str(&format!("L {} {}", n(*x), n(*y))),
            Step::Curve(x1, y1, x2, y2, x, y) => path.push_str(&format!(
                "C {} {} {} {} {} {}",
                n(*x1),
                n(*y1),
                n(*x2),
                n(*y2),
                n(*x),
                n(*y)
            )),
            Step::Quad(x1, y1, x, y) => {
                path.push_str(&format!("Q {} {} {} {}", n(*x1), n(*y1), n(*x), n(*y)));
            }
            Step::Arc(rx, ry, large, sweep, x, y) => path.push_str(&format!(
                "A {} {} 0 {large} {sweep} {} {}",
                n(*rx),
                n(*ry),
                n(*x),
                n(*y)
            )),
            Step::Close => path.push('Z'),
        }
    }
    path
}

#[cfg(test)]
mod number_tests {
    use super::n;

    #[test]
    fn diagram_numbers_keep_three_decimals_and_stay_readable_svg() {
        assert_eq!(n(12.3456), "12.346");
        assert_eq!(n(0.0625), "0.063");
        assert_eq!(n(-7.25), "-7.25");
        assert_eq!(n(120.0), "120");
        assert_eq!(n(-0.0), "0");
        assert_eq!(n(-0.0004), "0");
        assert_eq!(n(1e12), "1000000000000");
        assert_eq!(n(f64::NAN), "0");
        assert_eq!(n(f64::INFINITY), "0");
    }
}
