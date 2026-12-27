//! `sketch=1`: a shape drawn as if by hand.
//!
//! draw.io hands such a shape to rough.js (MIT, Preet Shihn), which draws every
//! line twice with a slight bow and hatches the fill, and seeds its random
//! numbers from the cell's id so that a diagram looks the same each time. The
//! same steps are taken here in the same order, so the wobble is draw.io's own.
//! Two things can differ. draw.io counts the hatching from the corner of the page
//! for some shapes and from the shape's own corner for others, and here it is
//! always the shape's. And a shape whose outline this module traces in other
//! steps than draw.io does, such as a message channel's pipe in one path rather
//! than two, wobbles alike but not line for line. So does a `datastore`, whose
//! three lids draw.io's sketch draws one on top of the other, and a `rounded` box whose
//! `arcSize` is 0.
//!
//! `comic=1`, or `sketchStyle=comic`, is an older look that only breaks up
//! straight lines. draw.io draws that one differently on every export.
//!
//! The hand-drawn strokes and fills follow the source of rough.js (MIT) as
//! draw.io bundles it, and the comic look and the arcs that of draw.io and
//! mxGraph (Apache-2.0), closely. See `THIRD_PARTY_NOTICES.md`.

use super::*;

type Point = (f64, f64);
/// The step round an ellipse in radians, and its radii.
type Round = (f64, f64, f64);

/// How far rough.js lets a point stray at a roughness of one.
const MAX_OFFSET: f64 = 2.0;
/// The points rough.js puts round an ellipse, at least.
const CURVE_STEPS: f64 = 9.0;
/// How many strokes a page may take to sketch. An ordinary shape takes fifty
/// or so.
pub(super) const SKETCH_BUDGET: f64 = 500_000.0;

/// The shapes whose inner lines draw.io draws as one path.
const ONE_PATH: [&str; 10] = [
    "component",
    "crossbar",
    "cube",
    "dimension",
    "isoCube",
    "isoCube2",
    "module",
    "process",
    "umlActor",
    "umlDestroy",
];

/// Whether a style asks for one of the hand-drawn looks, and for the comic one.
fn sketch_kind(style: &Style) -> Option<bool> {
    if style.flag("sketch") {
        Some(style.get("sketchstyle") == Some("comic"))
    } else if style.flag("comic") {
        Some(true)
    } else {
        None
    }
}

/// Whether the fill is left to rough.js, which hatches it in its own way.
pub(super) fn is_rough(style: &Style) -> bool {
    sketch_kind(style) == Some(false)
}

/// Redraw the shapes and lines that `cell` has just drawn in `rect`, which are
/// the `nodes` from `first` on, by hand if its style asks for it. Returns `false` when the page's
/// budget is spent and they are left as they were.
pub(super) fn sketch_nodes(
    cell: &Cell,
    rect: Rect,
    first: usize,
    nodes: &mut Vec<Node>,
    budget: &mut f64,
) -> bool {
    let Some(comic) = sketch_kind(&cell.style) else {
        return true;
    };
    let options = Options::of(&cell.style);
    let seed = cell.id.encode_utf16().fold(1i32, |hash, unit| {
        (hash << 5).wrapping_sub(hash).wrapping_add(i32::from(unit))
    });
    let mut complete = true;
    let mut own = nodes.split_off(first);
    redraw(
        &mut own,
        &options,
        seed,
        (rect.x, rect.y),
        comic,
        budget,
        &mut complete,
    );
    nodes.append(&mut own);
    complete
}

fn redraw(
    nodes: &mut Vec<Node>,
    options: &Options,
    seed: i32,
    origin: Point,
    comic: bool,
    budget: &mut f64,
    complete: &mut bool,
) {
    let mut out = Vec::with_capacity(nodes.len());
    let mut run: Option<(Stroke, i32)> = None;
    for mut node in std::mem::take(nodes) {
        if let Node::Group { nodes, .. } = &mut node {
            redraw(nodes, options, seed, origin, comic, budget, complete);
            out.push(node);
            continue;
        }
        let Node::Path {
            id,
            d,
            fill_rule,
            fill,
            stroke,
            transform,
            clip_id,
            meta,
        } = &node
        else {
            out.push(node);
            continue;
        };
        let drawn = is_shape_part(meta);
        let blank = matches!(fill, Paint::None) && matches!(stroke.paint, Paint::None);
        if !drawn || blank || d.is_empty() {
            out.push(node);
            continue;
        }
        // draw.io draws each bar of a parallel marker by itself, with the same
        // random numbers again.
        // Its shadow is three boxes too.
        let boxes = |d: &str| {
            d.chars()
                .filter(char::is_ascii_alphabetic)
                .eq("MHVHZ".chars().cycle().take(15))
        };
        let of_bars = ["parallelMarker", ""].contains(&meta.semantic_role.as_str());
        if of_bars && boxes(d) {
            let mut bars = d
                .split_inclusive('Z')
                .enumerate()
                .map(|(index, bar)| Node::Path {
                    id: match index {
                        0 => id.clone(),
                        _ => format!("{id}-bar-{index}"),
                    },
                    d: bar.trim().to_owned(),
                    fill_rule: fill_rule.clone(),
                    fill: fill.clone(),
                    stroke: stroke.clone(),
                    transform: *transform,
                    clip_id: clip_id.clone(),
                    meta: meta.clone(),
                })
                .collect();
            redraw(&mut bars, options, seed, origin, comic, budget, complete);
            out.append(&mut bars);
            continue;
        }
        let steps = parse(d, origin);
        let cost = cost(&steps, options, comic, !matches!(fill, Paint::None));
        if cost > *budget {
            *complete = false;
            out.push(node);
            continue;
        }
        *budget -= cost;
        let part = |suffix: &str, d: String, fill: Paint, stroke: Stroke| Node::Path {
            id: format!("{id}{suffix}"),
            d,
            fill_rule: fill_rule.clone(),
            fill,
            stroke,
            transform: *transform,
            clip_id: clip_id.clone(),
            meta: meta.clone(),
        };
        let round = |stroke: &Stroke| Stroke {
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..stroke.clone()
        };
        // draw.io draws the inner lines of some shapes as one path, so the
        // random numbers run on from one to the next.
        let joined = matches!(fill, Paint::None)
            && meta.kind == "drawio-shape-detail"
            && ONE_PATH.contains(&meta.semantic_role.as_str());
        let mut pen = Pen::new(seed, origin);
        if let Some((_, reached)) = run.take().filter(|(last, _)| joined && last == stroke) {
            pen.seed = reached;
        }
        if comic {
            pen.jiggle(&steps, options.jiggle);
            run = joined.then(|| (stroke.clone(), pen.seed));
            out.push(part("", pen.ink, fill.clone(), round(stroke)));
            continue;
        }
        // The outline comes first out of the random numbers and last onto the
        // page.
        let options = &Options {
            width: if stroke.width > 0.0 {
                stroke.width
            } else {
                options.width
            },
            ..options.clone()
        };
        let ellipse = pen.outline(&steps, options);
        let outline = std::mem::take(&mut pen.ink);
        run = joined.then(|| (stroke.clone(), pen.seed));
        let outlined = !matches!(stroke.paint, Paint::None);
        let fill_part = if outlined { "-sketch-fill" } else { "" };
        if !matches!(fill, Paint::None) {
            // draw.io keeps black and white, the colours of its two pages, and
            // gradients plain unless the style names a hatching.
            let page_color =
                |color: &str| ["#FFFFFF", "#000000"].contains(&color.to_ascii_uppercase().as_str());
            let shadowed = if id.ends_with("-lane") {
                &options.lane_fill
            } else {
                &options.fill
            };
            let plain = match fill {
                // A shadow has the texture of what casts it.
                _ if meta.kind == "drawio-shadow" => shadowed.as_deref().is_none_or(page_color),
                Paint::Solid { color, .. } => page_color(color),
                _ => true,
            };
            let hatching = match options.fill_style.as_str() {
                "solid" => None,
                "auto" | "dots" if plain => None,
                kind => Some(kind),
            };
            match hatching {
                None => {
                    pen.solid(&steps, options, ellipse.map(|(size, _)| size));
                    out.push(part(
                        fill_part,
                        std::mem::take(&mut pen.ink),
                        fill.clone(),
                        Stroke::default(),
                    ));
                }
                Some(kind) => {
                    let outlines = match ellipse {
                        Some((_, points)) => vec![points],
                        None => polygons(&steps, options.roughness),
                    };
                    pen.hatch(kind, &outlines, options);
                    out.push(part(
                        fill_part,
                        std::mem::take(&mut pen.ink),
                        Paint::None,
                        Stroke {
                            paint: ink(fill),
                            width: if options.fill_weight < 0.0 {
                                options.width / 2.0
                            } else {
                                options.fill_weight
                            },
                            line_cap: LineCap::Round,
                            line_join: LineJoin::Round,
                            miter_limit: MITER_LIMIT,
                            ..Stroke::default()
                        },
                    ));
                }
            }
        }
        if outlined {
            out.push(part("", outline, Paint::None, round(stroke)));
        }
    }
    *nodes = out;
}

/// The colour a fill is hatched in: a gradient's own fill colour.
fn ink(fill: &Paint) -> Paint {
    let stops = match fill {
        Paint::LinearGradient(gradient) => &gradient.stops,
        Paint::RadialGradient(gradient) => &gradient.stops,
        other => return other.clone(),
    };
    stops.first().map_or(Paint::None, |stop| Paint::Solid {
        color: stop.color.clone(),
        opacity: stop.opacity,
    })
}

#[derive(Clone)]
struct Options {
    roughness: f64,
    bowing: f64,
    width: f64,
    curve_fitting: f64,
    fill_style: String,
    fill_weight: f64,
    angle: f64,
    gap: f64,
    dash_gap: f64,
    dash: f64,
    zigzag: f64,
    single_stroke: bool,
    single_fill_stroke: bool,
    jiggle: f64,
    /// The style's fill and lane fill, or `None` where a gradient or the
    /// default white paints the shape.
    fill: Option<String>,
    lane_fill: Option<String>,
}

impl Options {
    fn of(style: &Style) -> Self {
        // Negative means a size taken from the stroke width.
        let gap = style.number("hachuregap", -1.0);
        Self {
            roughness: style.number("jiggle", 1.0).clamp(0.0, 100.0),
            bowing: style.number("bowing", 1.0).clamp(-100.0, 100.0),
            width: stroke_width(style),
            curve_fitting: style.number("curvefitting", 0.95).clamp(0.0, 1.0),
            fill_style: style.text("fillstyle", "auto"),
            fill_weight: style.number("fillweight", -1.0),
            angle: style.number("hachureangle", -41.0),
            gap,
            dash_gap: style.number("dashgap", gap),
            dash: style.number("dashoffset", gap),
            zigzag: style.number("zigzagoffset", gap),
            single_stroke: style.flag("disablemultistroke"),
            single_fill_stroke: style.flag("disablemultistrokefill"),
            jiggle: style.number("jiggle", 2.0).clamp(0.0, 100.0),
            fill: style
                .color("fillcolor")
                .filter(|_| style.color("gradientcolor").is_none()),
            lane_fill: style.color("swimlanefillcolor"),
        }
    }

    /// One of the hatching's distances, from the stroke width when unset. It
    /// is kept to a whole unit or more, which is also where rough.js rounds it.
    fn distance(&self, value: f64) -> f64 {
        if value < 0.0 { 4.0 * self.width } else { value }.max(1.0)
    }
}

/// A path in the shape's own coordinates, as draw.io passes it to rough.js.
enum Step {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
    Close,
    /// A box or an ellipse, which rough.js draws in ways of its own.
    Box(Point, Point),
    Ellipse(Point, Point),
}

fn parse(d: &str, origin: Point) -> Vec<Step> {
    let mut commands: Vec<(char, Vec<f64>)> = Vec::new();
    for token in d.split_whitespace() {
        match token.parse::<f64>() {
            Ok(value) => {
                if let Some((_, numbers)) = commands.last_mut() {
                    numbers.push(value);
                }
            }
            Err(_) => commands.extend(token.chars().next().map(|letter| (letter, Vec::new()))),
        }
    }
    let cents = |value: f64| (value * 100.0).round() / 100.0;
    let point = |x: f64, y: f64| (cents(x - origin.0), cents(y - origin.1));
    let letters = commands
        .iter()
        .map(|(letter, _)| *letter)
        .collect::<String>();
    // The paths of `rectangle_path` and `ellipse_path`.
    match (letters.as_str(), commands.as_slice()) {
        ("MHVHZ", [(_, from), (_, right), (_, bottom), ..]) if from.len() == 2 => {
            let (x, y) = (from[0], from[1]);
            if let (Some(right), Some(bottom)) = (right.first(), bottom.first()) {
                return vec![Step::Box(point(x, y), (right - x, bottom - y))];
            }
        }
        ("MAAZ", [(_, from), (_, arc), (_, back), _])
            if from.len() == 2 && arc.len() == 7 && back.get(5) == from.first() =>
        {
            let centre = point((from[0] + arc[5]) / 2.0, from[1]);
            return vec![Step::Ellipse(centre, (arc[0] * 2.0, arc[1] * 2.0))];
        }
        _ => {}
    }
    // The corners of a rounded box are quadratic in draw.io, and the outline
    // ends where it began.
    let rounded_box = letters.contains('H') && letters.contains('A');
    let mut steps = Vec::new();
    let mut at = (0.0, 0.0);
    let mut start = at;
    let mut level = true;
    let quadratic = |from: Point, control: Point, to: Point| {
        let third = |end: Point| {
            (
                end.0 + 2.0 * (control.0 - end.0) / 3.0,
                end.1 + 2.0 * (control.1 - end.1) / 3.0,
            )
        };
        Step::Curve(third(from), third(to), to)
    };
    for (letter, v) in &commands {
        match (*letter, v.as_slice()) {
            ('M', [x, y, rest @ ..]) => {
                at = point(*x, *y);
                start = at;
                steps.push(Step::Move(at));
                for pair in rest.chunks_exact(2) {
                    at = point(pair[0], pair[1]);
                    steps.push(Step::Line(at));
                }
            }
            ('L', pairs) => {
                for pair in pairs.chunks_exact(2) {
                    at = point(pair[0], pair[1]);
                    steps.push(Step::Line(at));
                }
            }
            ('H', [x]) => {
                at = (point(*x, 0.0).0, at.1);
                level = true;
                steps.push(Step::Line(at));
            }
            ('V', [y]) => {
                at = (at.0, point(0.0, *y).1);
                level = false;
                steps.push(Step::Line(at));
            }
            ('Q', values) => {
                for q in values.chunks_exact(4) {
                    let to = point(q[2], q[3]);
                    steps.push(quadratic(at, point(q[0], q[1]), to));
                    at = to;
                }
            }
            ('C', values) => {
                for c in values.chunks_exact(6) {
                    at = point(c[4], c[5]);
                    steps.push(Step::Curve(point(c[0], c[1]), point(c[2], c[3]), at));
                }
            }
            ('A', values) => {
                for a in values.chunks_exact(7) {
                    let to = point(a[5], a[6]);
                    if rounded_box {
                        let corner = if level { (to.0, at.1) } else { (at.0, to.1) };
                        steps.push(quadratic(at, corner, to));
                    } else if a[0] == 0.0 || a[1] == 0.0 {
                        // Without a radius an arc is a straight line.
                        steps.push(Step::Line(to));
                    } else {
                        for curve in arc_curves(at, a, to) {
                            steps.push(Step::Curve(curve[0], curve[1], curve[2]));
                        }
                    }
                    at = to;
                }
            }
            ('Z', _) if !(rounded_box && at == start) => {
                at = start;
                steps.push(Step::Close);
            }
            _ => {}
        }
    }
    steps
}

/// mxGraph's `arcToCurves`: an SVG arc as Bézier curves of a quarter turn or
/// less.
fn arc_curves(from: Point, arc: &[f64], to: Point) -> Vec<[Point; 3]> {
    let (mut rx, mut ry) = (arc[0].abs(), arc[1].abs());
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    if dx == 0.0 && dy == 0.0 {
        return Vec::new();
    }
    let (sin, cos) = (arc[2] * PI / 180.0).sin_cos();
    let (large, sweep) = (arc[3] != 0.0, arc[4] != 0.0);
    let (hx, hy) = (
        -cos * dx / 2.0 - sin * dy / 2.0,
        sin * dx / 2.0 - cos * dy / 2.0,
    );
    let spread = hx * hx / (rx * rx) + hy * hy / (ry * ry);
    let mut offset = 0.0;
    if spread > 1.0 {
        rx *= spread.sqrt();
        ry *= spread.sqrt();
    } else {
        let sign = if large == sweep { -1.0 } else { 1.0 };
        offset = sign * (1.0 / spread - 1.0).max(0.0).sqrt();
    }
    let (ox, oy) = (offset * rx * hy / ry, -offset * ry * hx / rx);
    let centre = (
        from.0 + cos * ox - sin * oy + dx / 2.0,
        from.1 + sin * ox + cos * oy + dy / 2.0,
    );
    let begin = ((hy - oy) / ry).atan2((hx - ox) / rx);
    let end = ((-hy - oy) / ry).atan2((-hx - ox) / rx);
    let mut span = (end - begin).rem_euclid(2.0 * PI);
    if !sweep && span > 0.0 {
        span -= 2.0 * PI;
    }
    let pieces = (2.0 * span / PI).abs().ceil().max(1.0);
    let step = span / pieces;
    let pull = 4.0 / 3.0 * (step / 4.0).tan();
    let at = |angle: f64| {
        let (sine, cosine) = angle.sin_cos();
        let place = |x: f64, y: f64| (cos * x * rx - sin * y * ry, sin * x * rx + cos * y * ry);
        let (px, py) = place(cosine, sine);
        ((centre.0 + px, centre.1 + py), place(-sine, cosine))
    };
    (0..pieces as usize)
        .map(|piece| {
            let (p, ahead) = at(begin + step * piece as f64);
            let (q, behind) = at(begin + step * (piece + 1) as f64);
            [
                (p.0 + ahead.0 * pull, p.1 + ahead.1 * pull),
                (q.0 - behind.0 * pull, q.1 - behind.1 * pull),
                q,
            ]
        })
        .collect()
}

/// How many strokes a path takes at most, hatching included, and a little for
/// the length a hatching has to sweep over.
fn cost(steps: &[Step], options: &Options, comic: bool, filled: bool) -> f64 {
    let mut points = Vec::new();
    for step in steps {
        match step {
            Step::Box(_, (width, height)) | Step::Ellipse(_, (width, height)) => {
                points.extend([(0.0, 0.0), (*width, 0.0), (*width, *height), (0.0, *height)]);
            }
            Step::Move(point) | Step::Line(point) => points.push(*point),
            Step::Curve(a, b, c) => points.extend([*a, *b, *c]),
            Step::Close => points.extend(points.first().copied()),
        }
    }
    let length = points
        .windows(2)
        .map(|pair| distance(pair[0], pair[1]))
        .sum::<f64>();
    let strokes = points.len() as f64 + 1.0 + length / 200.0;
    if comic {
        return strokes + length / 10.0;
    }
    if !filled {
        return strokes;
    }
    let lines = length / options.distance(options.gap);
    strokes
        + lines
            * match options.fill_style.as_str() {
                "cross-hatch" | "zigzag" => 2.0,
                "dashed" => {
                    1.0 + length
                        / (options.distance(options.dash) + options.distance(options.dash_gap))
                }
                "zigzag-line" => 1.0 + length / options.distance(options.zigzag),
                _ => 1.0,
            }
}

/// The box a path fills, which is what draw.io runs a gradient across.
pub(super) fn path_bounds(d: &str) -> Option<Rect> {
    let steps = parse(d, (0.0, 0.0));
    let outlines = match steps.as_slice() {
        [Step::Ellipse(centre, (width, height))] => {
            return Some(Rect {
                x: centre.0 - width / 2.0,
                y: centre.1 - height / 2.0,
                width: *width,
                height: *height,
            });
        }
        // The curves flattened, but nothing thinned out of note.
        _ => polygons(&steps, -1.0),
    };
    let mut bounds = None;
    for (x, y) in outlines.into_iter().flatten() {
        extend(
            &mut bounds,
            Rect {
                x,
                y,
                width: 0.0,
                height: 0.0,
            },
        );
    }
    bounds
}

/// The polygons rough.js hatches for a path: its curves flattened, and points
/// that hardly bend the outline left out.
fn polygons(steps: &[Step], roughness: f64) -> Vec<Vec<Point>> {
    let mut found = Vec::new();
    let mut points: Vec<Point> = Vec::new();
    let mut start = (0.0, 0.0);
    // Consecutive curves are flattened together.
    let mut run: Vec<Point> = Vec::new();
    for step in steps {
        if !matches!(step, Step::Curve(..)) {
            flatten_run(&mut run, &mut points);
        }
        match step {
            Step::Move(point) => {
                if !points.is_empty() {
                    found.push(std::mem::take(&mut points));
                }
                start = *point;
                points.push(start);
            }
            Step::Line(point) => points.push(*point),
            Step::Close => points.push(start),
            Step::Curve(a, b, c) => {
                if run.is_empty() {
                    run.push(points.last().copied().unwrap_or(start));
                }
                run.extend([*a, *b, *c]);
            }
            Step::Box((x, y), (width, height)) => found.push(vec![
                (*x, *y),
                (x + width, *y),
                (x + width, y + height),
                (*x, y + height),
            ]),
            Step::Ellipse(..) => {}
        }
    }
    flatten_run(&mut run, &mut points);
    if !points.is_empty() {
        found.push(points);
    }
    found
        .into_iter()
        .map(|points| thin(&points, (1.0 + roughness) / 2.0))
        .collect()
}

fn flatten_run(run: &mut Vec<Point>, points: &mut Vec<Point>) {
    let mut flat = Vec::new();
    for index in (0..run.len().saturating_sub(3)).step_by(3) {
        flatten(
            [run[index], run[index + 1], run[index + 2], run[index + 3]],
            0,
            &mut flat,
        );
    }
    run.clear();
    points.extend(flat);
}

fn flatten(curve: [Point; 4], depth: u8, out: &mut Vec<Point>) {
    let [a, b, c, d] = curve;
    let bend = |p: f64, q: f64, r: f64, s: f64| {
        let near = 3.0 * q - 2.0 * p - s;
        let far = 3.0 * r - 2.0 * s - p;
        (near * near).max(far * far)
    };
    if depth >= 12 || bend(a.0, b.0, c.0, d.0) + bend(a.1, b.1, c.1, d.1) < 1.0 {
        if out.last().is_none_or(|&last| distance(last, a) > 1.0) {
            out.push(a);
        }
        out.push(d);
        return;
    }
    let half = |p: Point, q: Point| ((p.0 + q.0) / 2.0, (p.1 + q.1) / 2.0);
    let (ab, bc, cd) = (half(a, b), half(b, c), half(c, d));
    let (abc, bcd) = (half(ab, bc), half(bc, cd));
    let middle = half(abc, bcd);
    flatten([a, ab, abc, middle], depth + 1, out);
    flatten([middle, bcd, cd, d], depth + 1, out);
}

/// Douglas and Peucker's thinning, without recursion.
fn thin(points: &[Point], tolerance: f64) -> Vec<Point> {
    let Some(last) = points.len().checked_sub(1) else {
        return Vec::new();
    };
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[last] = true;
    let mut spans = vec![(0, last)];
    while let Some((from, to)) = spans.pop() {
        let (a, b) = (points[from], points[to]);
        let square = (b.0 - a.0).powi(2) + (b.1 - a.1).powi(2);
        let mut far = (0.0, from);
        for (index, p) in points.iter().enumerate().take(to).skip(from + 1) {
            let along = if square == 0.0 {
                0.0
            } else {
                (((p.0 - a.0) * (b.0 - a.0) + (p.1 - a.1) * (b.1 - a.1)) / square).clamp(0.0, 1.0)
            };
            let nearest = (a.0 + (b.0 - a.0) * along, a.1 + (b.1 - a.1) * along);
            let off = distance(*p, nearest);
            if off > far.0 {
                far = (off, index);
            }
        }
        if far.0 > tolerance {
            keep[far.1] = true;
            spans.push((from, far.1));
            spans.push((far.1, to));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(point, keep)| keep.then_some(*point))
        .collect()
}

/// rough.js's hand: its random numbers and the path drawn so far.
struct Pen {
    seed: i32,
    origin: Point,
    ink: String,
}

impl Pen {
    fn new(seed: i32, origin: Point) -> Self {
        Self {
            // A seed of zero would never leave zero.
            seed: if seed == 0 { 1 } else { seed },
            origin,
            ink: String::new(),
        }
    }

    fn random(&mut self) -> f64 {
        self.seed = self.seed.wrapping_mul(48_271);
        f64::from(self.seed & i32::MAX) / 2_147_483_648.0
    }

    /// A random distance up to `reach` either way.
    fn stray(&mut self, reach: f64, roughness: f64) -> f64 {
        roughness * (self.random() * 2.0 * reach - reach)
    }

    fn put(&mut self, letter: char, points: &[Point]) {
        if !self.ink.is_empty() {
            self.ink.push(' ');
        }
        self.ink.push(letter);
        for point in points {
            self.ink.push_str(&format!(
                " {} {}",
                n(point.0 + self.origin.0),
                n(point.1 + self.origin.1)
            ));
        }
    }

    /// One pass of the pen along a line: a curve with a slight bow. The second
    /// pass strays half as far as the first.
    fn pass(&mut self, from: Point, to: Point, options: &Options, second: bool, lift: bool) {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = (dx * dx + dy * dy).sqrt();
        // Long lines are drawn more steadily.
        let steady = if length < 200.0 {
            1.0
        } else if length > 500.0 {
            0.4
        } else {
            -0.001_666_8 * length + 1.233_334
        };
        let roughness = options.roughness * steady;
        let reach = if MAX_OFFSET * MAX_OFFSET * 100.0 > length * length {
            length / 10.0
        } else {
            MAX_OFFSET
        };
        let reach = if second { reach / 2.0 } else { reach };
        let middle = 0.2 + 0.2 * self.random();
        let bow_x = self.stray(options.bowing * MAX_OFFSET * dy / 200.0, roughness);
        let bow_y = self.stray(options.bowing * MAX_OFFSET * -dx / 200.0, roughness);
        let mut control = |share: f64| {
            let x = bow_x + from.0 + dx * share + self.stray(reach, roughness);
            let y = bow_y + from.1 + dy * share + self.stray(reach, roughness);
            (x, y)
        };
        let (near, far) = (control(middle), control(2.0 * middle));
        if lift {
            self.put('M', &[from]);
        }
        self.put('C', &[near, far, to]);
    }

    fn line(&mut self, from: Point, to: Point, options: &Options) {
        self.pass(from, to, options, false, true);
        if !options.single_stroke {
            self.pass(from, to, options, true, true);
        }
    }

    fn hatch_line(&mut self, from: Point, to: Point, options: &Options) {
        self.pass(from, to, options, false, true);
        if !options.single_fill_stroke {
            self.pass(from, to, options, true, true);
        }
    }

    /// Draw the outline. For an ellipse, also returns the size it was drawn at,
    /// which a plain fill shares, and the points it was drawn through, which
    /// are what gets hatched.
    fn outline(&mut self, steps: &[Step], options: &Options) -> Option<(Round, Vec<Point>)> {
        if let [Step::Ellipse(centre, size)] = steps {
            let round = self.ellipse_size(*size, options);
            return Some((round, self.ellipse(*centre, round, options)));
        }
        self.trace(steps, options, false);
        None
    }

    /// Draw along a path, lifting the pen between its parts, or in one go for
    /// a fill.
    fn trace(&mut self, steps: &[Step], options: &Options, merged: bool) {
        let mut at = (0.0, 0.0);
        let mut start = at;
        for step in steps {
            let lift = !merged || self.ink.is_empty();
            match step {
                Step::Move(point) => {
                    at = *point;
                    start = at;
                }
                Step::Line(_) | Step::Close => {
                    let to = if let Step::Line(to) = step {
                        *to
                    } else {
                        start
                    };
                    self.pass(at, to, options, false, lift);
                    if !options.single_stroke {
                        self.pass(at, to, options, true, !merged);
                    }
                    at = to;
                }
                Step::Curve(a, b, to) => {
                    for (pass, reach) in [MAX_OFFSET, MAX_OFFSET + 0.3].into_iter().enumerate() {
                        if pass == 1 && options.single_stroke {
                            break;
                        }
                        let mut near = |point: &Point| {
                            let x = point.0 + self.stray(reach, options.roughness);
                            (x, point.1 + self.stray(reach, options.roughness))
                        };
                        let (a, b) = (near(a), near(b));
                        if lift || !merged {
                            self.put('M', &[at]);
                        }
                        self.put('C', &[a, b, *to]);
                    }
                    at = *to;
                }
                Step::Box((x, y), (width, height)) => {
                    let corners = [
                        (*x, *y),
                        (x + width, *y),
                        (x + width, y + height),
                        (*x, y + height),
                    ];
                    for index in 0..4 {
                        self.line(corners[index], corners[(index + 1) % 4], options);
                    }
                }
                Step::Ellipse(..) => {}
            }
        }
    }

    /// The step round an ellipse and its radii, which stray a little too.
    fn ellipse_size(&mut self, size: Point, options: &Options) -> Round {
        let (rx, ry) = ((size.0 / 2.0).abs(), (size.1 / 2.0).abs());
        let around = (2.0 * PI * ((rx * rx + ry * ry) / 2.0).sqrt()).sqrt();
        let steps = CURVE_STEPS
            .max(CURVE_STEPS / 200.0f64.sqrt() * around)
            .ceil();
        let slack = 1.0 - options.curve_fitting;
        let rx = rx + self.stray(rx * slack, options.roughness);
        let ry = ry + self.stray(ry * slack, options.roughness);
        (2.0 * PI / steps, rx, ry)
    }

    fn ellipse(&mut self, centre: Point, round: Round, options: &Options) -> Vec<Point> {
        let step = round.0;
        let most = options.roughness * (self.random() * 0.6 + 0.4);
        let overlap = step * options.roughness * (self.random() * (most - 0.1) + 0.1);
        let (first, points) = self.ellipse_points(centre, round, 1.0, overlap, options);
        self.curve_through(&first);
        if !options.single_stroke && options.roughness != 0.0 {
            let (second, _) = self.ellipse_points(centre, round, 1.5, 0.0, options);
            self.curve_through(&second);
        }
        points
    }

    fn ellipse_points(
        &mut self,
        centre: Point,
        (step, rx, ry): Round,
        reach: f64,
        overlap: f64,
        options: &Options,
    ) -> (Vec<Point>, Vec<Point>) {
        let exact = |angle: f64, share: f64| {
            (
                centre.0 + share * rx * angle.cos(),
                centre.1 + share * ry * angle.sin(),
            )
        };
        let mut all = Vec::new();
        let mut round = Vec::new();
        let roughness = options.roughness;
        if roughness == 0.0 {
            let step = step / 4.0;
            all.push(exact(-step, 1.0));
            let mut angle = 0.0;
            while angle <= 2.0 * PI {
                round.push(exact(angle, 1.0));
                angle += step;
            }
            all.extend(&round);
            all.push(exact(0.0, 1.0));
            all.push(exact(step, 1.0));
            return (all, round);
        }
        let first = self.stray(0.5, roughness) - PI / 2.0;
        let mut near = |angle: f64, share: f64| {
            let (dx, dy) = (self.stray(reach, roughness), self.stray(reach, roughness));
            let point = exact(angle, share);
            (point.0 + dx, point.1 + dy)
        };
        all.push(near(first - step, 0.9));
        let mut angle = first;
        while angle < 2.0 * PI + first - 0.01 {
            let point = near(angle, 1.0);
            round.push(point);
            all.push(point);
            angle += step;
        }
        all.push(near(first + 2.0 * PI + overlap * 0.5, 1.0));
        all.push(near(first + overlap, 0.98));
        all.push(near(first + overlap * 0.5, 0.9));
        (all, round)
    }

    /// A smooth curve through all but the first and last of `points`.
    fn curve_through(&mut self, points: &[Point]) {
        if points.len() < 4 {
            return;
        }
        self.put('M', &[points[1]]);
        for part in points.windows(4) {
            let [before, from, to, after] = [part[0], part[1], part[2], part[3]];
            self.put(
                'C',
                &[
                    (
                        from.0 + (to.0 - before.0) / 6.0,
                        from.1 + (to.1 - before.1) / 6.0,
                    ),
                    (
                        to.0 + (from.0 - after.0) / 6.0,
                        to.1 + (from.1 - after.1) / 6.0,
                    ),
                    to,
                ],
            );
        }
    }

    /// The outline of a plain fill, which strays from the drawn one.
    fn solid(&mut self, steps: &[Step], options: &Options, round: Option<Round>) {
        if let (Some(round), [Step::Ellipse(centre, _)]) = (round, steps) {
            self.ellipse(*centre, round, options);
            return;
        }
        let outlines = polygons(steps, options.roughness);
        if outlines.len() == 1 && !matches!(steps, [Step::Box(..)]) {
            let roughness = if options.roughness == 0.0 {
                0.0
            } else {
                options.roughness + 0.8
            };
            let options = Options {
                roughness,
                single_stroke: true,
                ..options.clone()
            };
            self.trace(steps, &options, true);
            return;
        }
        for outline in outlines.iter().filter(|outline| outline.len() > 2) {
            for (index, point) in outline.iter().enumerate() {
                let x = point.0 + self.stray(MAX_OFFSET, options.roughness);
                let y = point.1 + self.stray(MAX_OFFSET, options.roughness);
                self.put(if index == 0 { 'M' } else { 'L' }, &[(x, y)]);
            }
        }
    }

    /// Hatch the inside of `outlines` in one of rough.js's styles.
    fn hatch(&mut self, kind: &str, outlines: &[Vec<Point>], options: &Options) {
        let gap = options.distance(options.gap);
        let angle = options.angle;
        match kind {
            "zigzag" => {
                let (sin, cos) = (angle * PI / 180.0).sin_cos();
                let (dx, dy) = (0.5 * gap * cos, 0.5 * gap * sin);
                for (from, to) in self.hatch_lines(outlines, angle, gap, options) {
                    if from != to {
                        self.hatch_line((from.0 - dx, from.1 + dy), to, options);
                        self.hatch_line((from.0 + dx, from.1 - dy), to, options);
                    }
                }
            }
            "dashed" => {
                let (dash, space) = (
                    options.distance(options.dash),
                    options.distance(options.dash_gap),
                );
                for (from, to) in self.hatch_lines(outlines, angle, gap, options) {
                    let length = distance(from, to);
                    let count = (length / (dash + space)).floor();
                    let margin = (length + space - count * (dash + space)) / 2.0;
                    let at = along(from, to);
                    for index in 0..count as usize {
                        let begin = index as f64 * (dash + space) + margin;
                        self.hatch_line(at(begin), at(begin + dash), options);
                    }
                }
            }
            "zigzag-line" => {
                let size = options.distance(options.zigzag);
                for (from, to) in self.hatch_lines(outlines, angle, gap + size, options) {
                    let count = (distance(from, to) / (2.0 * size)).round();
                    let at = along(from, to);
                    let (left, right) = if from.0 > to.0 {
                        (to, from)
                    } else {
                        (from, to)
                    };
                    let slope = ((right.1 - left.1) / (right.0 - left.0)).atan() + PI / 4.0;
                    let reach = (2.0 * size * size).sqrt();
                    for index in 0..count as usize {
                        let begin = at(2.0 * index as f64 * size);
                        let end = at(2.0 * (index + 1) as f64 * size);
                        let peak = (begin.0 + reach * slope.cos(), begin.1 + reach * slope.sin());
                        self.hatch_line(begin, peak, options);
                        self.hatch_line(peak, end, options);
                    }
                }
            }
            _ => {
                let turns: &[f64] = if kind == "cross-hatch" {
                    &[0.0, 90.0]
                } else {
                    &[0.0]
                };
                for turn in turns {
                    for (from, to) in self.hatch_lines(outlines, angle + turn, gap, options) {
                        self.hatch_line(from, to, options);
                    }
                }
            }
        }
    }

    /// Parallel lines `gap` apart across the inside of `outlines`.
    fn hatch_lines(
        &mut self,
        outlines: &[Vec<Point>],
        angle: f64,
        gap: f64,
        options: &Options,
    ) -> Vec<(Point, Point)> {
        // Three times in ten rough.js steps a whole gap at once instead of unit
        // by unit, which rounds the lines' ends differently.
        let gap = gap.round();
        let stride = if options.roughness >= 1.0 && self.random() > 0.7 {
            gap
        } else {
            1.0
        };
        let (sin, cos) = ((angle + 90.0) * PI / 180.0).sin_cos();
        let mut edges = Vec::new();
        for outline in outlines {
            let turned = outline
                .iter()
                .map(|p| (p.0 * cos - p.1 * sin, p.0 * sin + p.1 * cos))
                .collect::<Vec<_>>();
            if turned.len() < 3 {
                continue;
            }
            for (index, a) in turned.iter().enumerate() {
                let b = turned[(index + 1) % turned.len()];
                if a.1 == b.1 {
                    continue;
                }
                let top = if a.1 < b.1 { *a } else { b };
                edges.push(Edge {
                    top: top.1,
                    bottom: a.1.max(b.1),
                    x: top.0,
                    slope: (b.0 - a.0) / (b.1 - a.1),
                });
            }
        }
        edges.sort_by(|a, b| {
            a.top
                .total_cmp(&b.top)
                .then(a.x.total_cmp(&b.x))
                .then(a.bottom.total_cmp(&b.bottom))
        });
        let mut lines = Vec::new();
        let Some(mut y) = edges.first().map(|edge| edge.top) else {
            return lines;
        };
        let mut waiting = edges.into_iter().peekable();
        let mut active: Vec<Edge> = Vec::new();
        let mut row = 0.0;
        while !active.is_empty() || waiting.peek().is_some() {
            while let Some(edge) = waiting.next_if(|edge| edge.top <= y) {
                active.push(edge);
            }
            active.retain(|edge| edge.bottom > y);
            active.sort_by(|a, b| a.x.total_cmp(&b.x));
            if stride != 1.0 || row % gap == 0.0 {
                for pair in active.chunks_exact(2) {
                    let back = |x: f64| {
                        let x = (x + 0.5).floor();
                        (x * cos + y * sin, y * cos - x * sin)
                    };
                    lines.push((back(pair[0].x), back(pair[1].x)));
                }
            }
            y += stride;
            for edge in &mut active {
                edge.x += stride * edge.slope;
            }
            row += 1.0;
        }
        lines
    }

    /// The comic look: straight lines broken up every ten units or so, each
    /// piece a little off.
    fn jiggle(&mut self, steps: &[Step], variation: f64) {
        let mut at = (0.0, 0.0);
        for step in steps {
            match step {
                Step::Move(point) => {
                    self.put('M', &[*point]);
                    at = *point;
                }
                Step::Line(point) => {
                    self.jiggle_line(at, *point, variation);
                    at = *point;
                }
                Step::Curve(a, b, to) => {
                    self.put('C', &[*a, *b, *to]);
                    at = *to;
                }
                Step::Close => self.put('Z', &[]),
                Step::Box((x, y), (width, height)) => {
                    let corners = [
                        (*x, *y),
                        (x + width, *y),
                        (x + width, y + height),
                        (*x, y + height),
                    ];
                    self.put('M', &[corners[0]]);
                    for index in 0..4 {
                        self.jiggle_line(corners[index], corners[(index + 1) % 4], variation);
                    }
                    self.put('Z', &[]);
                }
                Step::Ellipse((cx, cy), (width, height)) => {
                    let (left, right) = (cx - width / 2.0, cx + width / 2.0);
                    self.put('M', &[(left, *cy)]);
                    for (from, to) in [(left, right), (right, left)] {
                        let arc = [width / 2.0, height / 2.0, 0.0, 1.0, 1.0, to, *cy];
                        for curve in arc_curves((from, *cy), &arc, (to, *cy)) {
                            self.put('C', &curve);
                        }
                    }
                    self.put('Z', &[]);
                }
            }
        }
    }

    fn jiggle_line(&mut self, from: Point, to: Point, variation: f64) {
        let length = distance(from, to);
        if length >= 2.0 {
            let mut pieces = (length / 10.0).round();
            let mut variation = variation;
            if pieces < 5.0 {
                pieces = 5.0;
                variation /= 3.0;
            }
            let (dx, dy) = (to.0 - from.0, to.1 - from.1);
            for piece in 0..pieces as usize {
                let share = piece as f64 / pieces;
                let off = (self.random() - 0.5) * variation;
                let point = (
                    from.0 + dx * share - off * dy.abs() / length,
                    from.1 + dy * share - off * dx.abs() / length,
                );
                self.put('L', &[point]);
            }
        }
        self.put('L', &[to]);
    }
}

/// Points along the line between two others, from the left one.
fn along(from: Point, to: Point) -> impl Fn(f64) -> Point {
    let (left, right) = if from.0 > to.0 {
        (to, from)
    } else {
        (from, to)
    };
    let length = distance(left, right).max(f64::EPSILON);
    let unit = ((right.0 - left.0) / length, (right.1 - left.1) / length);
    move |far| (left.0 + unit.0 * far, left.1 + unit.1 * far)
}

struct Edge {
    top: f64,
    bottom: f64,
    x: f64,
    slope: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_arc_without_a_radius_as_a_line() {
        let steps = parse("M 0 0 A 50 0 0 0 1 100 0 L 100 80", (0.0, 0.0));
        assert!(matches!(
            steps[..],
            [Step::Move(_), Step::Line((100.0, 0.0)), Step::Line(_)]
        ));
    }
}
