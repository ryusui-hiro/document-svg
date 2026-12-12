//! The supported subset of a motion as Lottie JSON.
//!
//! The asset is read with the renderer's own SVG reader, so shapes,
//! transforms and text are what a frame draws. Each run of shapes that move
//! together becomes a shape layer in the asset's pixel space, and each bound
//! element that moves becomes a null layer that carries its motion: its
//! translate, rotate and scale written about its origin as seen on the page,
//! so a nested moving part follows its parent through Lottie parenting.
//! Paths with flat fills and strokes, dashes, text drawn as outlines, group
//! opacity and one level of clipping (as masks) are written. Gradients
//! become one flat colour; images, filters, masks and blend modes are left
//! out. Each is named in the report.

use std::collections::BTreeMap;

use resvg::tiny_skia::{PathSegment, Transform};
use resvg::usvg::{self, Node};
use serde_json::{Value, json};

use super::smil::{centers, origin};
use super::{
    Export, ExportReport, Key, Limits, Motion, MotionError, Property, State, checked, keys,
    push_note,
};

/// Shapes that are drawn together: the same moving parents, opacity and
/// clip.
#[derive(Clone, Debug, PartialEq)]
struct Context {
    /// Bound elements that move, outermost first.
    chain: Vec<String>,
    /// Opacity of the groups around, apart from animated ones.
    opacity: f64,
    /// The animated opacity that applies, by binding.
    fading: Option<String>,
    /// Masks of the clip that applies, and how many moving parents were
    /// around it when it was set.
    clip: Option<(usize, usize)>,
}

struct Walker<'a> {
    state: &'a State,
    moved: Vec<String>,
    /// Shapes of the current run and its context.
    runs: Vec<(Context, Vec<Value>)>,
    clips: Vec<Vec<Value>>,
    /// The static transform of each moving element's content.
    frames: BTreeMap<String, Transform>,
    /// The moving parent of each moving element.
    parents: BTreeMap<String, Option<String>>,
    dropped: Vec<String>,
    notes: Vec<String>,
}

fn color(c: usvg::Color) -> [f64; 4] {
    [
        f64::from(c.red) / 255.0,
        f64::from(c.green) / 255.0,
        f64::from(c.blue) / 255.0,
        1.0,
    ]
}

fn apply(t: Transform, x: f32, y: f32) -> [f64; 2] {
    [
        f64::from(t.sx * x + t.kx * y + t.tx),
        f64::from(t.ky * x + t.sy * y + t.ty),
    ]
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [round(a[0] - b[0]), round(a[1] - b[1])]
}

fn round(n: f64) -> f64 {
    let r = (n * 1000.0).round() / 1000.0;
    if r == 0.0 { 0.0 } else { r }
}

/// Lottie bezier contours for `path` drawn through `transform`.
fn contours(path: &resvg::tiny_skia::Path, transform: Transform) -> Vec<Value> {
    #[derive(Default)]
    struct Contour {
        v: Vec<[f64; 2]>,
        i: Vec<[f64; 2]>,
        o: Vec<[f64; 2]>,
        closed: bool,
    }
    let mut out: Vec<Contour> = Vec::new();
    let mut current = Contour::default();
    let finish = |c: &mut Contour, out: &mut Vec<Contour>| {
        if c.v.len() > 1 || (c.v.len() == 1 && c.closed) {
            // A closing line back to the start is the closed edge itself.
            if c.closed && c.v.len() > 1 {
                let (first, last) = (c.v[0], c.v[c.v.len() - 1]);
                if (first[0] - last[0]).abs() < 1e-6 && (first[1] - last[1]).abs() < 1e-6 {
                    c.v.pop();
                    let i = c.i.pop().unwrap_or([0.0, 0.0]);
                    c.o.pop();
                    c.i[0] = i;
                }
            }
            out.push(std::mem::take(c));
        } else {
            *c = Contour::default();
        }
    };
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                finish(&mut current, &mut out);
                current.v.push(apply(transform, p.x, p.y));
                current.i.push([0.0, 0.0]);
                current.o.push([0.0, 0.0]);
            }
            PathSegment::LineTo(p) => {
                current.v.push(apply(transform, p.x, p.y));
                current.i.push([0.0, 0.0]);
                current.o.push([0.0, 0.0]);
            }
            PathSegment::QuadTo(q, p) => {
                let start = current.v.last().copied().unwrap_or([0.0, 0.0]);
                let q = apply(transform, q.x, q.y);
                let end = apply(transform, p.x, p.y);
                let c1 = [
                    start[0] + 2.0 / 3.0 * (q[0] - start[0]),
                    start[1] + 2.0 / 3.0 * (q[1] - start[1]),
                ];
                let c2 = [
                    end[0] + 2.0 / 3.0 * (q[0] - end[0]),
                    end[1] + 2.0 / 3.0 * (q[1] - end[1]),
                ];
                if let Some(o) = current.o.last_mut() {
                    *o = sub(c1, start);
                }
                current.v.push(end);
                current.i.push(sub(c2, end));
                current.o.push([0.0, 0.0]);
            }
            PathSegment::CubicTo(a, b, p) => {
                let start = current.v.last().copied().unwrap_or([0.0, 0.0]);
                let c1 = apply(transform, a.x, a.y);
                let c2 = apply(transform, b.x, b.y);
                let end = apply(transform, p.x, p.y);
                if let Some(o) = current.o.last_mut() {
                    *o = sub(c1, start);
                }
                current.v.push(end);
                current.i.push(sub(c2, end));
                current.o.push([0.0, 0.0]);
            }
            PathSegment::Close => {
                current.closed = true;
                finish(&mut current, &mut out);
            }
        }
    }
    finish(&mut current, &mut out);
    out.into_iter()
        .map(|c| {
            let points = |list: &[[f64; 2]]| {
                list.iter()
                    .map(|p| [round(p[0]), round(p[1])])
                    .collect::<Vec<_>>()
            };
            json!({"c": c.closed, "v": points(&c.v), "i": points(&c.i), "o": points(&c.o)})
        })
        .collect()
}

/// How much `t` scales lengths, and whether it scales every direction the
/// same (so a stroke width or a rotation carries over exactly).
fn scale_of(t: Transform) -> (f64, bool) {
    let (a, b, c, d) = (
        f64::from(t.sx),
        f64::from(t.ky),
        f64::from(t.kx),
        f64::from(t.sy),
    );
    let det = a * d - b * c;
    let conformal = ((a - d).abs() < 1e-4 && (b + c).abs() < 1e-4)
        || ((a + d).abs() < 1e-4 && (b - c).abs() < 1e-4);
    (det.abs().sqrt(), conformal)
}

impl Walker<'_> {
    fn paint(&mut self, paint: &usvg::Paint, what: &str) -> Option<[f64; 4]> {
        match paint {
            usvg::Paint::Color(c) => Some(color(*c)),
            usvg::Paint::LinearGradient(g) => self.gradient(g.stops(), what),
            usvg::Paint::RadialGradient(g) => self.gradient(g.stops(), what),
            usvg::Paint::Pattern(_) => {
                push_note(&mut self.dropped, format!("a pattern {what} was left out"));
                None
            }
        }
    }

    fn gradient(&mut self, stops: &[usvg::Stop], what: &str) -> Option<[f64; 4]> {
        push_note(
            &mut self.dropped,
            format!("a gradient {what} was drawn as one flat colour, the mean of its stops"),
        );
        if stops.is_empty() {
            return None;
        }
        let n = stops.len() as f64;
        let mut sum = [0.0; 4];
        for stop in stops {
            let c = color(stop.color());
            for (s, v) in sum.iter_mut().zip(c) {
                *s += v / n;
            }
        }
        sum[3] = 1.0;
        Some(sum)
    }

    fn shape(&mut self, path: &usvg::Path) -> Option<Value> {
        if !path.is_visible() {
            return None;
        }
        let transform = path.abs_transform();
        let mut items: Vec<Value> = contours(path.data(), transform)
            .into_iter()
            .map(|k| json!({"ty": "sh", "ks": {"a": 0, "k": k}}))
            .collect();
        if items.is_empty() {
            return None;
        }
        let mut fill = None;
        if let Some(f) = path.fill()
            && let Some(c) = self.paint(f.paint(), "fill")
        {
            fill = Some(json!({
                "ty": "fl",
                "c": {"a": 0, "k": c},
                "o": {"a": 0, "k": round(f64::from(f.opacity().get()) * 100.0)},
                "r": if f.rule() == usvg::FillRule::EvenOdd { 2 } else { 1 },
            }));
        }
        let mut stroke = None;
        if let Some(s) = path.stroke()
            && let Some(c) = self.paint(s.paint(), "stroke")
        {
            let (factor, conformal) = scale_of(transform);
            if !conformal {
                push_note(
                    &mut self.dropped,
                    "a stroke under a stretched or skewed transform was drawn with one width"
                        .into(),
                );
            }
            let mut value = json!({
                "ty": "st",
                "c": {"a": 0, "k": c},
                "o": {"a": 0, "k": round(f64::from(s.opacity().get()) * 100.0)},
                "w": {"a": 0, "k": round(f64::from(s.width().get()) * factor)},
                "lc": match s.linecap() { usvg::LineCap::Butt => 1, usvg::LineCap::Round => 2, usvg::LineCap::Square => 3 },
                "lj": match s.linejoin() { usvg::LineJoin::Round => 2, usvg::LineJoin::Bevel => 3, _ => 1 },
                "ml": round(f64::from(s.miterlimit().get())),
            });
            if let Some(dashes) = s.dasharray() {
                let mut d: Vec<Value> = dashes
                    .iter()
                    .enumerate()
                    .map(|(i, n)| {
                        json!({"n": if i % 2 == 0 { "d" } else { "g" }, "nm": if i % 2 == 0 { "dash" } else { "gap" },
                               "v": {"a": 0, "k": round(f64::from(*n) * factor)}})
                    })
                    .collect();
                d.push(json!({"n": "o", "nm": "offset", "v": {"a": 0, "k": round(f64::from(s.dashoffset()) * factor)}}));
                value["d"] = Value::Array(d);
            }
            stroke = Some(value);
        }
        // Lottie draws items listed first on top.
        match path.paint_order() {
            usvg::PaintOrder::FillAndStroke => {
                items.extend(stroke);
                items.extend(fill);
            }
            usvg::PaintOrder::StrokeAndFill => {
                items.extend(fill);
                items.extend(stroke);
            }
        }
        items.push(identity_group_transform());
        let name = if path.id().is_empty() {
            "path".to_string()
        } else {
            path.id().to_string()
        };
        Some(json!({"ty": "gr", "nm": name, "it": items}))
    }

    fn push(&mut self, context: &Context, shape: Value) {
        match self.runs.last_mut() {
            Some((c, shapes)) if c == context => shapes.push(shape),
            _ => self.runs.push((context.clone(), vec![shape])),
        }
    }

    fn clip_shapes(&mut self, group: &usvg::Group, clip: &usvg::ClipPath) -> Vec<Value> {
        if clip.clip_path().is_some() {
            push_note(
                &mut self.dropped,
                "a clip path clipped by another was drawn with the outer clip only".into(),
            );
        }
        let base = group.abs_transform().pre_concat(clip.transform());
        let mut out = Vec::new();
        collect_clip(clip.root(), base, &mut out);
        out
    }

    fn walk(&mut self, node: &Node, context: &Context) {
        let mut context = context.clone();
        let id = node.id();
        if !id.is_empty() && self.moved.iter().any(|m| m == id) {
            let tracks: Vec<Property> = self
                .state
                .tracks
                .iter()
                .filter(|t| t.target == id)
                .map(|t| t.property)
                .collect();
            if tracks.iter().any(|p| p.is_transform()) {
                self.frames.insert(id.to_string(), node.abs_transform());
                self.parents
                    .insert(id.to_string(), context.chain.last().cloned());
                if let Some((_, depth)) = context.clip
                    && depth == context.chain.len()
                {
                    push_note(
                        &mut self.dropped,
                        format!(
                            "#{id} moves inside a clip set around it; in Lottie the clip moves with it"
                        ),
                    );
                }
                context.chain.push(id.to_string());
            }
            if tracks.contains(&Property::Opacity) {
                if context.fading.is_some() {
                    push_note(
                        &mut self.dropped,
                        format!(
                            "#{id} fades inside another fading part; Lottie shows only the inner fade there"
                        ),
                    );
                }
                context.fading = Some(id.to_string());
            }
        }
        match node {
            Node::Group(group) => {
                let fades_here = context.fading.as_deref() == Some(id) && !id.is_empty();
                if !fades_here {
                    context.opacity *= f64::from(group.opacity().get());
                }
                if !group.filters().is_empty() {
                    push_note(
                        &mut self.dropped,
                        "filters (blur, shadow and the like) were left out".into(),
                    );
                }
                if group.mask().is_some() {
                    push_note(&mut self.dropped, "masks were left out".into());
                }
                if group.blend_mode() != usvg::BlendMode::Normal {
                    push_note(&mut self.dropped, "blend modes were drawn as normal".into());
                }
                if let Some(clip) = group.clip_path() {
                    if context.clip.is_some() {
                        push_note(
                            &mut self.dropped,
                            "a clip inside another clip was left out; the outer one applies".into(),
                        );
                    } else {
                        let shapes = self.clip_shapes(group, clip);
                        self.clips.push(shapes);
                        context.clip = Some((self.clips.len() - 1, context.chain.len()));
                    }
                }
                for child in group.children() {
                    self.walk(child, &context);
                }
            }
            Node::Path(path) => {
                if let Some(shape) = self.shape(path) {
                    self.push(&context, shape);
                }
            }
            Node::Text(text) => {
                push_note(
                    &mut self.notes,
                    "text was written as outlines in the fonts present at export; it is no longer editable text in Lottie".into(),
                );
                let flat = text.flattened();
                if flat.children().is_empty() {
                    push_note(
                        &mut self.dropped,
                        "text with no font present to draw it was left out".into(),
                    );
                }
                for child in flat.children() {
                    self.walk(child, &context);
                }
            }
            Node::Image(_) => push_note(&mut self.dropped, "embedded images were left out".into()),
        }
    }
}

fn collect_clip(group: &usvg::Group, base: Transform, out: &mut Vec<Value>) {
    for child in group.children() {
        match child {
            Node::Group(g) => collect_clip(g, base, out),
            Node::Path(p) => {
                for k in contours(p.data(), base.pre_concat(p.abs_transform())) {
                    out.push(json!({
                        "inv": false, "mode": "a", "nm": "clip",
                        "pt": {"a": 0, "k": k},
                        "o": {"a": 0, "k": 100},
                        "x": {"a": 0, "k": 0}
                    }));
                }
            }
            Node::Text(t) => collect_clip(t.flattened(), base, out),
            Node::Image(_) => {}
        }
    }
}

fn identity_group_transform() -> Value {
    json!({"ty": "tr", "p": {"a": 0, "k": [0, 0]}, "a": {"a": 0, "k": [0, 0]},
           "s": {"a": 0, "k": [100, 100]}, "r": {"a": 0, "k": 0}, "o": {"a": 0, "k": 100}})
}

/// An animated Lottie property from `keys`, each value mapped by `map`.
fn animated(keys: &[Key], frames: f64, map: impl Fn([f64; 2]) -> Vec<f64>) -> Value {
    let list: Vec<Value> = keys
        .iter()
        .enumerate()
        .map(|(i, key)| {
            let s: Vec<f64> = map(key.value).into_iter().map(round).collect();
            let n = s.len();
            let mut item = json!({"t": round(key.at * frames), "s": s});
            if i + 1 < keys.len() {
                match key.curve {
                    Some(c) => {
                        item["o"] = json!({"x": vec![c[0]; n], "y": vec![c[1]; n]});
                        item["i"] = json!({"x": vec![c[2]; n], "y": vec![c[3]; n]});
                    }
                    None => item["h"] = json!(1),
                }
            }
            item
        })
        .collect();
    json!({"a": 1, "k": list})
}

fn fixed(value: Value) -> Value {
    json!({"a": 0, "k": value})
}

/// Lottie JSON for state `state` (the initial one for `None`) of `motion` on
/// `asset`, with a report of what was left out or drawn as a still. Lottie
/// has no app states: one state is one file, and whether it loops is the
/// player's setting.
pub fn export_lottie(
    motion: &Motion,
    asset: &str,
    state: Option<&str>,
    limits: &Limits,
) -> Result<Export, MotionError> {
    let validation = checked(motion, asset, limits)?;
    let (name, state) = motion.state(state)?;
    let mut report = ExportReport {
        format: "lottie",
        state: name.to_string(),
        ..ExportReport::default()
    };
    for issue in &validation.issues {
        push_note(&mut report.notes, issue.message.clone());
    }
    let centers = centers(motion, asset, &mut report.notes);
    let (clean, removed) = super::asset::sanitize(asset, &BTreeMap::new())
        .map_err(|e| MotionError::Invalid(format!("the asset does not parse: {e}")))?;
    if removed.scripts + removed.handlers > 0 {
        push_note(
            &mut report.dropped,
            "scripts and event handlers of the asset were left out; they are never run".into(),
        );
    }
    let tree = usvg::Tree::from_str(&clean, &crate::reverse::system_render_options())
        .map_err(|e| MotionError::Render(format!("the asset cannot be drawn: {e}")))?;
    let moved: Vec<String> = motion
        .bindings
        .keys()
        .filter(|id| state.tracks.iter().any(|t| &t.target == *id))
        .cloned()
        .collect();
    let mut walker = Walker {
        state,
        moved: moved.clone(),
        runs: Vec::new(),
        clips: Vec::new(),
        frames: BTreeMap::new(),
        parents: BTreeMap::new(),
        dropped: Vec::new(),
        notes: Vec::new(),
    };
    let root = Context {
        chain: Vec::new(),
        opacity: 1.0,
        fading: None,
        clip: None,
    };
    for child in tree.root().children() {
        walker.walk(child, &root);
    }
    let fps = motion.fps;
    let frames = state.duration * fps;
    let out_point = round(frames.max(1.0));
    let mut layers: Vec<Value> = Vec::new();
    // Null layers carry the motion, numbered after the shape layers.
    let mut null_index: BTreeMap<String, usize> = BTreeMap::new();
    let first_null = walker.runs.len() + 1;
    for (i, id) in walker.frames.keys().enumerate() {
        null_index.insert(id.clone(), first_null + i);
    }
    let base = |ind: usize, ty: u8, name: &str, ks: Value| {
        json!({"ddd": 0, "ind": ind, "ty": ty, "nm": name, "sr": 1, "ks": ks, "ao": 0,
               "ip": 0, "op": out_point, "st": 0, "bm": 0})
    };
    let track = |id: &str, property: Property| {
        state
            .tracks
            .iter()
            .find(|t| t.target == id && t.property == property)
    };
    // Shape layers, the last drawn first.
    for (i, (context, shapes)) in walker.runs.iter().rev().enumerate() {
        let opacity = match context
            .fading
            .as_deref()
            .and_then(|id| track(id, Property::Opacity))
        {
            Some(t) => {
                let factor = context.opacity * 100.0;
                animated(&keys(t, state.duration), frames, |[o, _]| vec![o * factor])
            }
            None => fixed(json!(round(context.opacity * 100.0))),
        };
        let ks = json!({"o": opacity, "r": fixed(json!(0)), "p": fixed(json!([0, 0, 0])),
                        "a": fixed(json!([0, 0, 0])), "s": fixed(json!([100, 100, 100]))});
        let name = context
            .chain
            .last()
            .or(context.fading.as_ref())
            .cloned()
            .unwrap_or_else(|| "still".into());
        let mut layer = base(i + 1, 4, &name, ks);
        layer["shapes"] = Value::Array(shapes.iter().rev().cloned().collect());
        if let Some(parent) = context.chain.last().and_then(|id| null_index.get(id)) {
            layer["parent"] = json!(parent);
        }
        if let Some((clip, _)) = context.clip
            && let Some(masks) = walker.clips.get(clip)
            && !masks.is_empty()
        {
            layer["hasMask"] = json!(true);
            layer["masksProperties"] = Value::Array(masks.clone());
        }
        layers.push(layer);
    }
    for (id, frame) in &walker.frames {
        let o = origin(motion, &centers, id);
        let anchor = apply(*frame, o[0] as f32, o[1] as f32);
        let (_, conformal) = scale_of(*frame);
        let det = f64::from(frame.sx * frame.sy - frame.kx * frame.ky);
        let linear = |v: [f64; 2]| {
            [
                f64::from(frame.sx) * v[0] + f64::from(frame.kx) * v[1],
                f64::from(frame.ky) * v[0] + f64::from(frame.sy) * v[1],
            ]
        };
        let position = match track(id, Property::Translate) {
            Some(t) => animated(&keys(t, state.duration), frames, |v| {
                let d = linear(v);
                vec![anchor[0] + d[0], anchor[1] + d[1], 0.0]
            }),
            None => fixed(json!([round(anchor[0]), round(anchor[1]), 0])),
        };
        let sign = if det < 0.0 { -1.0 } else { 1.0 };
        let rotation = match track(id, Property::Rotate) {
            Some(t) => animated(&keys(t, state.duration), frames, |[r, _]| vec![r * sign]),
            None => fixed(json!(0)),
        };
        let scale = match track(id, Property::Scale) {
            Some(t) => animated(&keys(t, state.duration), frames, |[x, y]| {
                vec![x * 100.0, y * 100.0, 100.0]
            }),
            None => fixed(json!([100, 100, 100])),
        };
        let turns = track(id, Property::Rotate).is_some()
            || track(id, Property::Scale).is_some_and(|t| {
                t.keyframes
                    .iter()
                    .any(|k| matches!(k.value, super::KeyValue::Pair([x, y]) if x != y))
            });
        if !conformal && turns {
            push_note(
                &mut walker.dropped,
                format!(
                    "#{id} turns or stretches inside a stretched or skewed transform; Lottie turns it on the page instead, which differs"
                ),
            );
        }
        let ks = json!({"o": fixed(json!(100)), "r": rotation, "p": position,
                        "a": fixed(json!([round(anchor[0]), round(anchor[1]), 0])), "s": scale});
        let mut layer = base(null_index[id], 3, id, ks);
        if let Some(parent) = walker
            .parents
            .get(id)
            .cloned()
            .flatten()
            .and_then(|p| null_index.get(&p))
        {
            layer["parent"] = json!(parent);
        }
        layers.push(layer);
    }
    let size = tree.size();
    let (w, h) = (f64::from(size.width()), f64::from(size.height()));
    if w.fract() != 0.0 || h.fract() != 0.0 {
        push_note(
            &mut report.notes,
            format!(
                "the composition was rounded to {} × {} pixels",
                w.round(),
                h.round()
            ),
        );
    }
    let document = json!({
        "v": "5.7.4",
        "fr": fps,
        "ip": 0,
        "op": out_point,
        "w": w.round().max(1.0),
        "h": h.round().max(1.0),
        "nm": name,
        "ddd": 0,
        "assets": [],
        "layers": layers,
        "meta": {"g": format!("docsvg motion {}", super::VERSION)},
    });
    let text = serde_json::to_string(&document).map_err(|e| MotionError::Render(e.to_string()))?;
    if text.len() > limits.max_output_bytes {
        return Err(MotionError::Limit(format!(
            "the Lottie file is {} bytes; at most {}",
            text.len(),
            limits.max_output_bytes
        )));
    }
    report.moved = moved;
    report.dropped.extend(walker.dropped);
    report.notes.extend(walker.notes);
    if state.looping {
        push_note(
            &mut report.notes,
            "the state loops; Lottie has no loop flag, so set the player to loop".into(),
        );
    }
    if motion.states.len() > 1 {
        push_note(
            &mut report.notes,
            format!(
                "only state {name:?} is in this file; Lottie has no app states, so export each and let the host switch on its events"
            ),
        );
    }
    push_note(
        &mut report.notes,
        "Lottie covers paths with flat fills and strokes, text as outlines, one level of clipping and translate, rotate, scale and opacity motion; it is not a full copy of the SVG, so compare it with drawn frames".into(),
    );
    Ok(Export { text, report })
}
