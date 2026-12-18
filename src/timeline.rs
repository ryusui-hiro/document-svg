//! What an animated SVG shows at a given second.
//!
//! Qwen-SVG's CodeVideo moves parts with SMIL (`<animate>`,
//! `<animateTransform>`, `<set>`) and CSS `@keyframes`, and shows each
//! subtitle by animating the opacity of its group. Static renderers draw none
//! of that: resvg, PDF and Office copies show the file as written, and resvg
//! also ignores the CSS `transform` property. [`Scene::frame`] writes a still
//! SVG of the moment `t` instead, with every animated and CSS-set value baked
//! into attributes and inline styles, so any renderer draws what a browser
//! shows at that second; [`Scene::shown`] says which texts are visible then.
//!
//! What is followed: SMIL `begin` (numeric offsets), `dur`, `end`,
//! `repeatCount`, `repeatDur`, `fill`, `values`, `keyTimes`, `from`/`to`/`by`,
//! `calcMode` discrete and spline (with `keySplines`); `animateTransform` of translate, scale, rotate and
//! skew, replacing or adding to the element's own transform; CSS animation
//! shorthands and longhands (duration, delay, iteration count, direction,
//! fill mode, `linear`, `ease*`, `cubic-bezier()`, `steps()`), keyframe
//! offsets with their own timing functions, `transform-origin` in user units,
//! and percentages of the view box or (with `transform-box: fill-box`) of the
//! element's box. Values that interpolate: numbers and lengths, colours,
//! transform lists with the same functions, and `visibility` and `display`
//! as browsers do. What is not: event-based begins (`click`), `animateMotion`
//! along a path, `paced` mode (read as linear), CSS selectors
//! with pseudo-classes, and properties other than the drawn ones listed in
//! [`ANIMATED`]. Each is named in the frame's notes.

use std::collections::HashMap;

use quick_xml::Reader;
use quick_xml::escape::escape;
use quick_xml::events::{BytesStart, Event};

use crate::layers::clock_seconds;

/// Most elements read from one file.
pub const MAX_ELEMENTS: usize = 500_000;
/// Deepest nesting read.
pub const MAX_DEPTH: usize = 512;

/// Properties whose animated or CSS value is written into a frame.
pub const ANIMATED: &[&str] = &[
    "opacity",
    "fill-opacity",
    "stroke-opacity",
    "visibility",
    "display",
    "fill",
    "stroke",
    "stop-color",
    "stop-opacity",
    "color",
    "stroke-width",
    "stroke-dasharray",
    "stroke-dashoffset",
    "font-size",
    "letter-spacing",
];

/// Geometry attributes SMIL may animate; written back as attributes.
const GEOMETRY: &[&str] = &[
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "width",
    "height",
    "d",
    "points",
    "offset",
    "dx",
    "dy",
    "href",
    "xlink:href",
    "viewBox",
];

#[derive(Debug, PartialEq)]
pub enum TimelineError {
    Markup(String),
    TooLarge(String),
}

impl std::fmt::Display for TimelineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Markup(why) => write!(f, "the SVG does not parse: {why}"),
            Self::TooLarge(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for TimelineError {}

#[derive(Clone, Debug)]
enum Child {
    Element(usize),
    /// Text, comments, CDATA and declarations, kept as written.
    Raw(String),
}

#[derive(Clone, Debug)]
struct Element {
    /// The qualified name, as written.
    name: String,
    attributes: Vec<(String, String)>,
    parent: Option<usize>,
    children: Vec<Child>,
}

impl Element {
    fn local(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or(&self.name)
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn set(&mut self, name: &str, value: String) {
        match self.attributes.iter_mut().find(|(key, _)| key == name) {
            Some(slot) => slot.1 = value,
            None => self.attributes.push((name.to_string(), value)),
        }
    }

    fn remove(&mut self, name: &str) {
        self.attributes.retain(|(key, _)| key != name);
    }
}

/// A parsed SVG whose state can be read at any time.
#[derive(Clone, Debug)]
pub struct Scene {
    elements: Vec<Element>,
    top: Vec<Child>,
    ids: HashMap<String, usize>,
    rules: Vec<Rule>,
    keyframes: HashMap<String, Vec<Keyframe>>,
    /// Per element: its CSS animations.
    animations: Vec<Vec<CssAnimation>>,
    /// Per element: static CSS declarations from the sheet and its style.
    cascade: Vec<Vec<(String, String)>>,
    /// SMIL animation elements, by index.
    smil: Vec<usize>,
    /// The view box, for percentage origins.
    view_box: Option<[f64; 4]>,
    /// Element boxes in their own user space, by element index, from the
    /// still drawing, for `transform-box: fill-box`.
    boxes: HashMap<usize, [f64; 4]>,
    notes: Vec<String>,
    /// CSS selectors left out because they are not understood.
    skipped_selectors: usize,
}

/// A still SVG of one moment.
#[derive(Clone, Debug)]
pub struct Frame {
    pub seconds: f64,
    pub svg: String,
    /// How many values were set from animations.
    pub animated: usize,
    pub notes: Vec<String>,
}

impl Scene {
    /// Read `svg`. Element boxes for `fill-box` origins are measured from a
    /// still drawing of it.
    pub fn parse(svg: &str) -> Result<Self, TimelineError> {
        let mut scene = read(svg)?;
        scene.style();
        scene.measure(svg);
        Ok(scene)
    }

    /// Notes about what the scene uses that is not followed.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// A still SVG of the moment `seconds` after the start.
    pub fn frame(&self, seconds: f64) -> Frame {
        let (elements, animated, notes) = self.state(seconds);
        let mut svg = String::new();
        let removed: Vec<bool> = elements
            .iter()
            .map(|e| {
                matches!(
                    e.local(),
                    "animate" | "animateTransform" | "animateMotion" | "set" | "script" | "discard"
                )
            })
            .collect();
        for child in &self.top {
            write(&elements, &removed, child, &mut svg);
        }
        Frame {
            seconds,
            svg,
            animated,
            notes,
        }
    }

    /// The elements as they are at `seconds`, how many values animations
    /// set, and notes.
    fn state(&self, seconds: f64) -> (Vec<Element>, usize, Vec<String>) {
        let mut elements = self.elements.clone();
        let mut notes = self.notes.clone();
        let mut animated = 0;
        // Static CSS first: properties resvg would miss or that animations
        // override.
        let mut values: Vec<HashMap<String, String>> = vec![HashMap::new(); elements.len()];
        for (index, declarations) in self.cascade.iter().enumerate() {
            for (property, value) in declarations {
                if property == "transform" {
                    values[index].insert("transform".into(), value.clone());
                }
            }
        }
        // CSS animations, later ones winning.
        for (index, list) in self.animations.iter().enumerate() {
            for animation in list {
                let Some(frames) = self.keyframes.get(&animation.name) else {
                    continue;
                };
                let Some((progress, _)) = animation.progress(seconds) else {
                    continue;
                };
                for property in keyframe_properties(frames) {
                    let base = self.base_value(index, &property);
                    if let Some(value) = interpolate_keyframes(
                        frames,
                        &property,
                        progress,
                        &animation.timing,
                        base.as_deref(),
                    ) {
                        values[index].insert(property, value);
                        animated += 1;
                    }
                }
            }
        }
        // SMIL, in document order, onto their targets.
        let mut transforms: HashMap<usize, (Vec<String>, bool)> = HashMap::new();
        for &index in &self.smil {
            let element = &self.elements[index];
            let Some(target) = self.smil_target(index) else {
                continue;
            };
            let Some(value) = smil_value(element, seconds, &mut notes) else {
                continue;
            };
            animated += 1;
            if element.local() == "animateTransform" {
                let kind = element
                    .get("type")
                    .unwrap_or("translate")
                    .trim()
                    .to_string();
                let additive = element.get("additive").is_some_and(|a| a.trim() == "sum");
                let entry = transforms
                    .entry(target)
                    .or_insert_with(|| (Vec::new(), true));
                if !additive {
                    entry.0.clear();
                    entry.1 = false;
                }
                entry.0.push(format!("{kind}({value})"));
                continue;
            }
            let Some(name) = element.get("attributeName").map(str::trim) else {
                continue;
            };
            if GEOMETRY.contains(&name) {
                elements[target].set(name, value);
            } else {
                values[target].insert(name.to_string(), value);
            }
        }
        for (target, (list, keep_own)) in transforms {
            let own = elements[target].get("transform").unwrap_or("").to_string();
            let smil = list.join(" ");
            let combined = if keep_own && !own.trim().is_empty() {
                format!("{own} {smil}")
            } else {
                smil
            };
            elements[target].set("transform", combined);
        }
        for (index, values) in values.into_iter().enumerate() {
            if values.is_empty() {
                continue;
            }
            let element = &mut elements[index];
            let mut inline = declarations(element.get("style").unwrap_or(""));
            for (property, value) in values {
                if property == "transform" {
                    let origin = self.origin(index);
                    let functions = svg_transform(&value);
                    let transform = match origin {
                        Some((x, y)) if x != 0.0 || y != 0.0 => format!(
                            "translate({} {}) {functions} translate({} {})",
                            number(x),
                            number(y),
                            number(-x),
                            number(-y)
                        ),
                        _ => functions,
                    };
                    element.set("transform", transform);
                    // resvg applies transform-origin itself; it is now part of
                    // the transform.
                    inline.retain(|(p, _)| p != "transform" && p != "transform-origin");
                    inline.push(("transform-origin".into(), "0px 0px".into()));
                    element.remove("transform-origin");
                    continue;
                }
                inline.retain(|(p, _)| *p != property);
                inline.push((property, value));
            }
            let style = inline
                .iter()
                .map(|(p, v)| format!("{p}:{v}"))
                .collect::<Vec<_>>()
                .join(";");
            element.set("style", style);
        }
        (elements, animated, notes)
    }

    /// The texts shown at `seconds`, with the words of each, in document
    /// order. A text is shown when it and every group around it are displayed,
    /// visible and more than 1% opaque.
    pub fn shown(&self, seconds: f64) -> Vec<String> {
        let (elements, _, _) = self.state(seconds);
        self.shown_in(&elements)
            .into_iter()
            .map(|index| words(&elements, index))
            .collect()
    }

    /// The `<text>` elements shown at `seconds`, as in [`Scene::shown`], by
    /// their number among all elements in document order.
    pub(crate) fn shown_texts(&self, seconds: f64) -> Vec<usize> {
        let (elements, _, _) = self.state(seconds);
        self.shown_in(&elements)
    }

    fn shown_in(&self, elements: &[Element]) -> Vec<usize> {
        (0..elements.len())
            .filter(|&index| {
                elements[index].local() == "text"
                    && self.displayed(elements, index)
                    && !words(elements, index).is_empty()
            })
            .collect()
    }

    /// Whether the scene follows exactly when the element at `index` (by
    /// its number in document order) is shown. It does not when a CSS
    /// selector was left out, or when an `<animate>`, `<set>` or `<discard>`
    /// on the element or a group around it changes its opacity, visibility
    /// or display on an event, at another animation's begin or end, with
    /// `min`, `max` or `restart`, along a spline or paced, or by adding up.
    pub(crate) fn showing_is_followed(&self, index: usize) -> bool {
        if self.skipped_selectors > 0 || index >= self.elements.len() {
            return false;
        }
        let mut around = Vec::new();
        let mut current = Some(index);
        while let Some(at) = current {
            around.push(at);
            current = self.elements[at].parent;
        }
        for (at, element) in self.elements.iter().enumerate() {
            let shows = match element.local() {
                "discard" => true,
                "animate" | "set" => element.get("attributeName").is_some_and(|name| {
                    matches!(name.trim(), "opacity" | "visibility" | "display")
                }),
                _ => false,
            };
            if !shows
                || !self
                    .smil_target(at)
                    .is_some_and(|target| around.contains(&target))
            {
                continue;
            }
            if element.local() == "discard" || !timing_is_followed(element) {
                return false;
            }
        }
        true
    }

    /// The latest time, in seconds, an animation is written to begin or
    /// end at, and the latest CSS animation delay: after it, nothing starts.
    pub(crate) fn last_timed(&self) -> f64 {
        let mut last: f64 = 0.0;
        for &index in &self.smil {
            let element = &self.elements[index];
            let duration = element.get("dur").and_then(clock_seconds).unwrap_or(0.0);
            for (name, add) in [("begin", duration), ("end", 0.0)] {
                for time in element
                    .get(name)
                    .unwrap_or("")
                    .split(';')
                    .filter_map(signed_seconds)
                {
                    if time.is_finite() {
                        last = last.max(time + add);
                    }
                }
            }
        }
        for animation in self.animations.iter().flatten() {
            if animation.delay.is_finite() {
                last = last.max(animation.delay);
            }
        }
        last
    }

    /// When the last animation ends, in seconds, and whether one repeats
    /// without end. `None` when nothing is timed.
    pub fn motion_end(&self) -> (Option<f64>, bool) {
        let mut end: Option<f64> = None;
        let mut loops = false;
        let mut extend = |value: f64| {
            if value.is_finite() {
                end = Some(end.map_or(value, |e: f64| e.max(value)));
            }
        };
        for animation in self.animations.iter().flatten() {
            if !self.keyframes.contains_key(&animation.name) {
                continue;
            }
            if animation.iterations.is_infinite() {
                loops = true;
                extend(animation.delay.max(0.0) + animation.duration);
            } else {
                extend(animation.delay + animation.duration * animation.iterations);
            }
        }
        for &index in &self.smil {
            let element = &self.elements[index];
            let begin = element
                .get("begin")
                .unwrap_or("0s")
                .split(';')
                .filter_map(signed_seconds)
                .fold(f64::NEG_INFINITY, f64::max);
            if !begin.is_finite() {
                continue;
            }
            let duration = element
                .get("dur")
                .and_then(clock_seconds)
                .filter(|d| *d > 0.0);
            let repeat = element.get("repeatCount").map(str::trim);
            let forever = repeat == Some("indefinite")
                || element.get("repeatDur").map(str::trim) == Some("indefinite");
            if let Some(stop) = element.get("end").and_then(|e| {
                e.split(';')
                    .filter_map(signed_seconds)
                    .find(|e| *e >= begin)
            }) {
                extend(stop);
                continue;
            }
            if forever {
                loops = true;
                extend(begin + duration.unwrap_or(0.0));
                continue;
            }
            let count = repeat.and_then(|r| r.parse::<f64>().ok()).unwrap_or(1.0);
            let mut active = duration.map(|d| d * count);
            if let Some(limit) = element.get("repeatDur").and_then(clock_seconds) {
                active = Some(active.map_or(limit, |a| a.min(limit)));
            }
            // With no duration the animation is still running when the
            // scene ends, and gives no length.
            if let Some(active) = active {
                extend(begin + active);
            }
        }
        (end, loops)
    }

    /// Texts that appear and disappear before `end` seconds, such as
    /// subtitles: their words and when each is shown. Texts shown the whole
    /// time are left out.
    pub fn captions(&self, end: f64) -> Vec<(String, f64, f64)> {
        let end = end.clamp(0.0, 600.0);
        if end <= 0.0 {
            return Vec::new();
        }
        let step = (end / 1500.0).max(0.02);
        let mut list = Vec::new();
        for (words, spans) in self.text_times(end, step) {
            if spans.len() == 1 && spans[0].0 <= 0.0 && spans[0].1 >= end - step {
                continue;
            }
            for (start, stop) in spans {
                // A text that only appears as the end is reached is shown
                // after the scene, not during it.
                if stop - start >= step / 2.0 {
                    list.push((words.clone(), start, stop));
                }
            }
        }
        list.sort_by(|a, b| a.1.total_cmp(&b.1));
        list
    }

    /// When each text is shown, sampling every `step` seconds up to `end`:
    /// its words and the stretches it is visible.
    pub fn text_times(&self, end: f64, step: f64) -> Vec<(String, Vec<(f64, f64)>)> {
        let step = step.max(0.01);
        let count = ((end / step).ceil() as usize).min(20_000);
        let mut spans: Vec<(String, Vec<(f64, f64)>)> = Vec::new();
        let mut open: HashMap<String, f64> = HashMap::new();
        for i in 0..=count {
            let t = i as f64 * step;
            let shown = self.shown(t);
            for words in &shown {
                open.entry(words.clone()).or_insert(t);
            }
            let closing: Vec<String> = open
                .keys()
                .filter(|words| !shown.contains(words))
                .cloned()
                .collect();
            for words in closing {
                let start = open.remove(&words).expect("listed above");
                push_span(&mut spans, words, start, t);
            }
        }
        let last = count as f64 * step;
        let mut rest: Vec<(String, f64)> = open.into_iter().collect();
        rest.sort_by(|a, b| a.1.total_cmp(&b.1));
        for (words, start) in rest {
            push_span(&mut spans, words, start, last);
        }
        spans
    }

    fn property(&self, index: usize, name: &str) -> Option<String> {
        self.property_in(&self.elements, index, name)
    }

    /// A property's value: the inline style, then the style sheet, then the
    /// presentation attribute.
    fn property_in(&self, elements: &[Element], index: usize, name: &str) -> Option<String> {
        let element = &elements[index];
        let inline = declarations(element.get("style").unwrap_or(""));
        if let Some((_, value)) = inline.iter().rev().find(|(p, _)| p == name) {
            return Some(value.clone());
        }
        if let Some((_, value)) = self.cascade[index].iter().rev().find(|(p, _)| p == name) {
            return Some(value.clone());
        }
        element.get(name).map(str::to_string)
    }

    fn displayed(&self, elements: &[Element], index: usize) -> bool {
        let mut current = Some(index);
        let mut visibility: Option<String> = None;
        while let Some(i) = current {
            if self
                .property_in(elements, i, "display")
                .is_some_and(|d| d.trim() == "none")
            {
                return false;
            }
            if let Some(opacity) = self.property_in(elements, i, "opacity")
                && parse_number(&opacity).is_some_and(|o| o <= 0.01)
            {
                return false;
            }
            if visibility.is_none()
                && let Some(value) = self.property_in(elements, i, "visibility")
                && value.trim() != "inherit"
            {
                visibility = Some(value.trim().to_string());
            }
            if matches!(
                elements[i].local(),
                "defs" | "clipPath" | "mask" | "symbol" | "pattern" | "marker"
            ) {
                return false;
            }
            current = elements[i].parent;
        }
        !matches!(visibility.as_deref(), Some("hidden" | "collapse"))
    }

    fn base_value(&self, index: usize, property: &str) -> Option<String> {
        self.property(index, property)
    }

    fn smil_target(&self, index: usize) -> Option<usize> {
        let element = &self.elements[index];
        let href = element.get("href").or_else(|| element.get("xlink:href"));
        match href {
            Some(href) => self.ids.get(href.trim().trim_start_matches('#')).copied(),
            None => element.parent,
        }
    }

    /// The transform origin of an element, in its user units.
    fn origin(&self, index: usize) -> Option<(f64, f64)> {
        let value = self.property(index, "transform-origin")?;
        let fill_box = self
            .property(index, "transform-box")
            .is_some_and(|b| b.trim() == "fill-box");
        let reference = if fill_box {
            self.boxes.get(&index).copied().or(self.view_box)
        } else {
            self.view_box
        };
        let parts: Vec<&str> = value.split_whitespace().collect();
        let (horizontal, vertical) = match parts.as_slice() {
            [] => return None,
            [one] => match *one {
                "top" | "bottom" => ("center", *one),
                _ => (*one, "center"),
            },
            [a, b, ..] => {
                if matches!(*a, "top" | "bottom") || matches!(*b, "left" | "right") {
                    (*b, *a)
                } else {
                    (*a, *b)
                }
            }
        };
        let axis = |value: &str, start: f64, size: f64| -> Option<f64> {
            let value = value.trim();
            let fraction = match value {
                "left" | "top" => Some(0.0),
                "center" => Some(0.5),
                "right" | "bottom" => Some(1.0),
                _ => value
                    .strip_suffix('%')
                    .and_then(|p| p.trim().parse::<f64>().ok())
                    .map(|p| p / 100.0),
            };
            match fraction {
                Some(fraction) => Some(start + fraction * size),
                None => parse_number(value),
            }
        };
        let [x, y, w, h] = reference.unwrap_or([0.0, 0.0, 0.0, 0.0]);
        Some((axis(horizontal, x, w)?, axis(vertical, y, h)?))
    }

    /// Link each element to its CSS rules and animations.
    fn style(&mut self) {
        let sheet: String = self
            .elements
            .iter()
            .enumerate()
            .filter(|(_, e)| e.local() == "style")
            .map(|(i, _)| {
                let mut text = String::new();
                collect_words(&self.elements, i, &mut text);
                text
            })
            .collect::<Vec<_>>()
            .join("\n");
        let sheet = strip_cdata(&sheet);
        let (rules, keyframes, skipped) = parse_sheet(&sheet);
        self.skipped_selectors = skipped;
        if skipped > 0 {
            self.notes.push(format!(
                "{skipped} CSS selector(s) with pseudo-classes or unsupported syntax were not applied"
            ));
        }
        self.rules = rules;
        self.keyframes = keyframes;
        let count = self.elements.len();
        self.cascade = vec![Vec::new(); count];
        self.animations = vec![Vec::new(); count];
        for index in 0..count {
            let mut matched: Vec<(&Rule, (usize, usize, usize))> = Vec::new();
            for rule in &self.rules {
                if let Some(specificity) = rule
                    .selectors
                    .iter()
                    .filter(|s| matches(&self.elements, index, s))
                    .map(|s| s.specificity())
                    .max()
                {
                    matched.push((rule, specificity));
                }
            }
            matched.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.order.cmp(&b.0.order)));
            let mut list: Vec<(String, String)> = Vec::new();
            for (rule, _) in matched {
                list.extend(rule.declarations.iter().cloned());
            }
            let inline = declarations(self.elements[index].get("style").unwrap_or(""));
            let mut all = list.clone();
            all.extend(inline);
            self.animations[index] = css_animations(&all);
            self.cascade[index] = list;
        }
        let unknown: Vec<String> = self
            .animations
            .iter()
            .flatten()
            .filter(|a| !self.keyframes.contains_key(&a.name) && a.name != "none")
            .map(|a| a.name.clone())
            .collect();
        if let Some(name) = unknown.first() {
            self.notes.push(format!(
                "animation {name:?} has no @keyframes rule and does nothing"
            ));
        }
    }

    /// Boxes of elements with an id, for fill-box origins.
    fn measure(&mut self, svg: &str) {
        let needs = self.elements.iter().enumerate().any(|(i, _)| {
            self.property(i, "transform-box")
                .is_some_and(|b| b.trim() == "fill-box")
        });
        if !needs {
            return;
        }
        let (still, _) = crate::layers::still_frame(svg);
        let options = usvg::Options::default();
        let Ok(tree) = usvg::Tree::from_str(&still, &options) else {
            return;
        };
        for (id, &index) in &self.ids {
            if let Some(node) = tree.node_by_id(id) {
                let rect = node.bounding_box();
                self.boxes.insert(
                    index,
                    [
                        f64::from(rect.x()),
                        f64::from(rect.y()),
                        f64::from(rect.width()),
                        f64::from(rect.height()),
                    ],
                );
            }
        }
        let unmeasured = (0..self.elements.len())
            .filter(|i| {
                self.property(*i, "transform-box")
                    .is_some_and(|b| b.trim() == "fill-box")
                    && self.property(*i, "transform-origin").is_some()
                    && !self.boxes.contains_key(i)
            })
            .count();
        if unmeasured > 0 {
            self.notes.push(format!(
                "{unmeasured} element(s) turn about a point in their own box but have no id to measure it by; the view box was used"
            ));
        }
    }
}

use resvg::usvg;

/// `svg` as a still picture any renderer draws as a browser would show it at
/// `seconds`: animation and CSS transforms applied, and scripts, animation
/// elements and audio code taken out. A file that does not move is returned
/// without its audio and scripts. Notes say what was not followed.
pub fn drawable(svg: &str, seconds: f64) -> (String, Vec<String>) {
    match Scene::parse(svg) {
        Ok(scene) => {
            let frame = scene.frame(seconds);
            (crate::layers::still_frame(&frame.svg).0, frame.notes)
        }
        Err(error) => (
            crate::layers::still_frame(svg).0,
            vec![format!("{error}; drawn as written, without animation")],
        ),
    }
}

/// Whether [`Scene`] follows the timing of an `<animate>` or `<set>`:
/// clock values for `begin`, `end`, `dur` and `repeatDur`, a numeric or
/// indefinite `repeatCount`, linear or discrete steps, values that replace
/// rather than add, and no `min`, `max` or `restart` other than `always`.
fn timing_is_followed(element: &Element) -> bool {
    let clocks = |name: &str| {
        element.get(name).is_none_or(|value| {
            value
                .split(';')
                .all(|token| signed_seconds(token).is_some())
        })
    };
    let clock_or_indefinite = |name: &str| {
        element
            .get(name)
            .is_none_or(|value| value.trim() == "indefinite" || clock_seconds(value).is_some())
    };
    let one_of = |name: &str, allowed: &[&str]| {
        element
            .get(name)
            .is_none_or(|value| allowed.contains(&value.trim()))
    };
    clocks("begin")
        && clocks("end")
        && clock_or_indefinite("dur")
        && clock_or_indefinite("repeatDur")
        && element
            .get("repeatCount")
            .is_none_or(|count| count.trim() == "indefinite" || count.trim().parse::<f64>().is_ok())
        && one_of("calcMode", &["linear", "discrete"])
        && one_of("additive", &["replace"])
        && one_of("accumulate", &["none"])
        && one_of("restart", &["always"])
        && element.get("min").is_none()
        && element.get("max").is_none()
}

fn words(elements: &[Element], index: usize) -> String {
    let mut text = String::new();
    collect_words(elements, index, &mut text);
    let text = quick_xml::escape::unescape(&text)
        .map(|t| t.into_owned())
        .unwrap_or(text);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn push_span(spans: &mut Vec<(String, Vec<(f64, f64)>)>, words: String, start: f64, end: f64) {
    match spans.iter_mut().find(|(w, _)| *w == words) {
        Some((_, list)) => list.push((start, end)),
        None => spans.push((words, vec![(start, end)])),
    }
}

fn collect_words(elements: &[Element], index: usize, out: &mut String) {
    for child in &elements[index].children {
        match child {
            Child::Raw(raw) => {
                if !raw.starts_with("<!--") && !raw.starts_with("<?") {
                    out.push_str(raw);
                }
            }
            Child::Element(i) => {
                if !matches!(elements[*i].local(), "set" | "animate" | "title" | "desc") {
                    collect_words(elements, *i, out);
                }
            }
        }
    }
}

fn strip_cdata(text: &str) -> String {
    text.replace("<![CDATA[", "").replace("]]>", "")
}

fn read(svg: &str) -> Result<Scene, TimelineError> {
    let mut reader = Reader::from_str(svg);
    let mut elements: Vec<Element> = Vec::new();
    let mut top: Vec<Child> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut ids = HashMap::new();
    let mut smil = Vec::new();
    let mut view_box = None;
    let push_child =
        |elements: &mut Vec<Element>, top: &mut Vec<Child>, stack: &[usize], child: Child| {
            match stack.last() {
                Some(&parent) => elements[parent].children.push(child),
                None => top.push(child),
            }
        };
    loop {
        let event = reader
            .read_event()
            .map_err(|e| TimelineError::Markup(e.to_string()))?;
        match event {
            Event::Start(ref element) | Event::Empty(ref element) => {
                let empty = matches!(event, Event::Empty(_));
                if elements.len() >= MAX_ELEMENTS {
                    return Err(TimelineError::TooLarge(format!(
                        "the SVG has more than {MAX_ELEMENTS} elements"
                    )));
                }
                if stack.len() >= MAX_DEPTH {
                    return Err(TimelineError::TooLarge(format!(
                        "the SVG nests deeper than {MAX_DEPTH} elements"
                    )));
                }
                let index = elements.len();
                let node = element_of(element, stack.last().copied());
                if let Some(id) = node.get("id") {
                    ids.entry(id.trim().to_string()).or_insert(index);
                }
                if matches!(node.local(), "animate" | "animateTransform" | "set") {
                    smil.push(index);
                }
                if view_box.is_none() && node.local() == "svg" {
                    view_box = node.get("viewBox").and_then(parse_view_box).or_else(|| {
                        let w = node.get("width").and_then(parse_number)?;
                        let h = node.get("height").and_then(parse_number)?;
                        Some([0.0, 0.0, w, h])
                    });
                }
                elements.push(node);
                push_child(&mut elements, &mut top, &stack, Child::Element(index));
                if !empty {
                    stack.push(index);
                }
            }
            Event::End(_) => {
                stack.pop();
            }
            Event::Text(text) => {
                let raw = String::from_utf8_lossy(&text).into_owned();
                push_child(&mut elements, &mut top, &stack, Child::Raw(raw));
            }
            Event::GeneralRef(name) => {
                let raw = format!("&{};", String::from_utf8_lossy(&name));
                push_child(&mut elements, &mut top, &stack, Child::Raw(raw));
            }
            Event::CData(text) => {
                let raw = format!("<![CDATA[{}]]>", String::from_utf8_lossy(&text));
                push_child(&mut elements, &mut top, &stack, Child::Raw(raw));
            }
            Event::Comment(text) => {
                let raw = format!("<!--{}-->", String::from_utf8_lossy(&text));
                push_child(&mut elements, &mut top, &stack, Child::Raw(raw));
            }
            Event::Decl(decl) => {
                let raw = format!("<?{}?>", String::from_utf8_lossy(&decl));
                push_child(&mut elements, &mut top, &stack, Child::Raw(raw));
            }
            Event::PI(pi) => {
                let raw = format!("<?{}?>", String::from_utf8_lossy(&pi));
                push_child(&mut elements, &mut top, &stack, Child::Raw(raw));
            }
            Event::DocType(doctype) => {
                let raw = format!("<!DOCTYPE {}>", String::from_utf8_lossy(&doctype));
                push_child(&mut elements, &mut top, &stack, Child::Raw(raw));
            }
            Event::Eof => break,
        }
    }
    let mut notes = Vec::new();
    let motion = elements
        .iter()
        .filter(|e| e.local() == "animateMotion")
        .count();
    if motion > 0 {
        notes.push(format!(
            "{motion} <animateMotion> element(s) move along a path, which frames do not follow"
        ));
    }
    let count = elements.len();
    Ok(Scene {
        elements,
        top,
        ids,
        rules: Vec::new(),
        keyframes: HashMap::new(),
        animations: vec![Vec::new(); count],
        cascade: vec![Vec::new(); count],
        smil,
        view_box,
        boxes: HashMap::new(),
        notes,
        skipped_selectors: 0,
    })
}

fn element_of(element: &BytesStart<'_>, parent: Option<usize>) -> Element {
    let name = String::from_utf8_lossy(element.name().as_ref()).into_owned();
    let attributes = element
        .attributes()
        .with_checks(false)
        .flatten()
        .map(|attribute| {
            let key = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
            let raw = String::from_utf8_lossy(&attribute.value).into_owned();
            let value = quick_xml::escape::unescape(&raw)
                .map(|v| v.into_owned())
                .unwrap_or(raw);
            (key, value)
        })
        .collect();
    Element {
        name,
        attributes,
        parent,
        children: Vec::new(),
    }
}

fn write(elements: &[Element], removed: &[bool], child: &Child, out: &mut String) {
    match child {
        Child::Raw(raw) => out.push_str(raw),
        Child::Element(index) => {
            if removed[*index] {
                return;
            }
            let element = &elements[*index];
            out.push('<');
            out.push_str(&element.name);
            for (key, value) in &element.attributes {
                out.push(' ');
                out.push_str(key);
                out.push_str("=\"");
                out.push_str(&escape(value.as_str()));
                out.push('"');
            }
            if element.children.is_empty() {
                out.push_str("/>");
                return;
            }
            out.push('>');
            for child in &element.children {
                write(elements, removed, child, out);
            }
            out.push_str("</");
            out.push_str(&element.name);
            out.push('>');
        }
    }
}

fn parse_view_box(value: &str) -> Option<[f64; 4]> {
    let numbers: Vec<f64> = value
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|p| !p.is_empty())
        .map(|p| p.parse::<f64>().ok())
        .collect::<Option<_>>()?;
    match numbers.as_slice() {
        [x, y, w, h] if w.is_finite() && h.is_finite() => Some([*x, *y, *w, *h]),
        _ => None,
    }
}

/// A number with an optional `px` unit.
fn parse_number(value: &str) -> Option<f64> {
    let value = value.trim();
    let value = value.strip_suffix("px").unwrap_or(value);
    value.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// A value written into the frame, to four decimals, as the rest of the
/// crate writes SVG numbers: an interpolation that overflows writes `0`, not
/// `NaN` or `inf`, which no SVG reader accepts.
fn number(value: f64) -> String {
    crate::svg::number(value, 4)
}

// ---------------------------------------------------------------- CSS

#[derive(Clone, Debug)]
struct Rule {
    selectors: Vec<Selector>,
    declarations: Vec<(String, String)>,
    order: usize,
}

#[derive(Clone, Debug)]
struct Keyframe {
    offset: f64,
    declarations: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attributes: Vec<(String, Option<String>)>,
}

#[derive(Clone, Debug)]
struct Selector {
    /// Compounds left to right, each with whether it must be the direct
    /// child of the one before.
    parts: Vec<(Compound, bool)>,
}

impl Selector {
    fn specificity(&self) -> (usize, usize, usize) {
        self.parts.iter().fold((0, 0, 0), |(a, b, c), (part, _)| {
            (
                a + usize::from(part.id.is_some()),
                b + part.classes.len() + part.attributes.len(),
                c + usize::from(part.tag.is_some()),
            )
        })
    }
}

/// Split at `separator` outside parentheses and quotes.
fn split_top(text: &str, separator: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut current = String::new();
    for c in text.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth -= 1,
            (None, c) if c == separator && depth <= 0 => {
                parts.push(std::mem::take(&mut current));
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    parts.push(current);
    parts
}

fn declarations(text: &str) -> Vec<(String, String)> {
    split_top(text, ';')
        .iter()
        .filter_map(|part| {
            let (property, value) = part.split_once(':')?;
            let property = property.trim().to_ascii_lowercase();
            let value = value.trim();
            let value = value
                .strip_suffix("!important")
                .unwrap_or(value)
                .trim()
                .to_string();
            (!property.is_empty() && !value.is_empty()).then_some((property, value))
        })
        .collect()
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Blocks of `css`: each prelude and the text between its braces.
fn blocks(css: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let bytes: Vec<char> = css.chars().collect();
    let mut i = 0;
    let mut prelude = String::new();
    while i < bytes.len() {
        let c = bytes[i];
        if c == ';' && prelude.trim_start().starts_with('@') {
            prelude.clear();
            i += 1;
            continue;
        }
        if c != '{' {
            prelude.push(c);
            i += 1;
            continue;
        }
        let mut depth = 1;
        let mut body = String::new();
        i += 1;
        while i < bytes.len() && depth > 0 {
            match bytes[i] {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            if depth > 0 {
                body.push(bytes[i]);
            }
            i += 1;
        }
        found.push((std::mem::take(&mut prelude).trim().to_string(), body));
    }
    found
}

fn parse_sheet(css: &str) -> (Vec<Rule>, HashMap<String, Vec<Keyframe>>, usize) {
    let mut rules = Vec::new();
    let mut keyframes = HashMap::new();
    let mut skipped = 0;
    sheet_into(
        &strip_comments(css),
        &mut rules,
        &mut keyframes,
        &mut skipped,
        0,
    );
    (rules, keyframes, skipped)
}

fn sheet_into(
    css: &str,
    rules: &mut Vec<Rule>,
    keyframes: &mut HashMap<String, Vec<Keyframe>>,
    skipped: &mut usize,
    level: usize,
) {
    for (prelude, body) in blocks(css) {
        let lower = prelude.to_ascii_lowercase();
        if let Some(name) = lower
            .strip_prefix("@keyframes")
            .or_else(|| lower.strip_prefix("@-webkit-keyframes"))
        {
            let name = prelude[prelude.len() - name.len()..]
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .to_string();
            let mut frames = Vec::new();
            for (selectors, declarations_text) in blocks(&body) {
                let declarations = declarations(&declarations_text);
                for selector in selectors.split(',') {
                    let offset = match selector.trim().to_ascii_lowercase().as_str() {
                        "from" => Some(0.0),
                        "to" => Some(1.0),
                        other => other
                            .strip_suffix('%')
                            .and_then(|p| p.trim().parse::<f64>().ok())
                            .map(|p| (p / 100.0).clamp(0.0, 1.0)),
                    };
                    if let Some(offset) = offset {
                        frames.push(Keyframe {
                            offset,
                            declarations: declarations.clone(),
                        });
                    }
                }
            }
            frames.sort_by(|a, b| a.offset.total_cmp(&b.offset));
            keyframes.insert(name, frames);
            continue;
        }
        if lower.starts_with("@media") || lower.starts_with("@supports") {
            if level < 4
                && !lower.contains("prefers-reduced-motion: reduce")
                && !lower.contains("print")
            {
                sheet_into(&body, rules, keyframes, skipped, level + 1);
            }
            continue;
        }
        if lower.starts_with('@') {
            continue;
        }
        let mut selectors = Vec::new();
        for text in prelude.split(',') {
            match parse_selector(text) {
                Some(selector) => selectors.push(selector),
                None => *skipped += 1,
            }
        }
        if !selectors.is_empty() {
            let order = rules.len();
            rules.push(Rule {
                selectors,
                declarations: declarations(&body),
                order,
            });
        }
    }
}

fn parse_selector(text: &str) -> Option<Selector> {
    let text = text.trim();
    if text.is_empty() || text.contains(':') || text.contains('+') || text.contains('~') {
        return None;
    }
    let spaced = text.replace('>', " > ");
    let mut parts = Vec::new();
    let mut child = false;
    for token in spaced.split_whitespace() {
        if token == ">" {
            child = true;
            continue;
        }
        parts.push((parse_compound(token)?, child));
        child = false;
    }
    (!parts.is_empty()).then_some(Selector { parts })
}

fn parse_compound(token: &str) -> Option<Compound> {
    let mut compound = Compound::default();
    let mut rest = token;
    let name_end = rest.find(['#', '.', '[']).unwrap_or(rest.len());
    let tag = &rest[..name_end];
    if !tag.is_empty() && tag != "*" {
        compound.tag = Some(tag.to_string());
    }
    rest = &rest[name_end..];
    while !rest.is_empty() {
        let kind = rest.chars().next()?;
        if kind == '[' {
            let end = rest.find(']')?;
            let inner = &rest[1..end];
            match inner.split_once('=') {
                Some((name, value)) => compound.attributes.push((
                    name.trim().to_string(),
                    Some(
                        value
                            .trim()
                            .trim_matches(|c| c == '"' || c == '\'')
                            .to_string(),
                    ),
                )),
                None => compound.attributes.push((inner.trim().to_string(), None)),
            }
            rest = &rest[end + 1..];
            continue;
        }
        let body = &rest[1..];
        let end = body.find(['#', '.', '[']).unwrap_or(body.len());
        let value = body[..end].to_string();
        if value.is_empty() {
            return None;
        }
        match kind {
            '#' => compound.id = Some(value),
            '.' => compound.classes.push(value),
            _ => return None,
        }
        rest = &body[end..];
    }
    Some(compound)
}

fn compound_matches(element: &Element, compound: &Compound) -> bool {
    if compound
        .tag
        .as_deref()
        .is_some_and(|tag| tag != element.local())
    {
        return false;
    }
    if compound
        .id
        .as_deref()
        .is_some_and(|id| element.get("id").map(str::trim) != Some(id))
    {
        return false;
    }
    if !compound.classes.is_empty() {
        let classes: Vec<&str> = element
            .get("class")
            .unwrap_or("")
            .split_whitespace()
            .collect();
        if !compound
            .classes
            .iter()
            .all(|c| classes.contains(&c.as_str()))
        {
            return false;
        }
    }
    compound
        .attributes
        .iter()
        .all(|(name, value)| match (element.get(name), value) {
            (Some(actual), Some(expected)) => actual == expected,
            (Some(_), None) => true,
            (None, _) => false,
        })
}

fn matches(elements: &[Element], index: usize, selector: &Selector) -> bool {
    matches_from(elements, Some(index), &selector.parts)
}

fn matches_from(elements: &[Element], index: Option<usize>, parts: &[(Compound, bool)]) -> bool {
    let Some(((last, child), before)) = parts.split_last() else {
        return true;
    };
    let Some(index) = index else {
        return false;
    };
    if !compound_matches(&elements[index], last) {
        return false;
    }
    if before.is_empty() {
        return true;
    }
    let mut ancestor = elements[index].parent;
    if *child {
        return matches_from(elements, ancestor, before);
    }
    while let Some(a) = ancestor {
        if matches_from(elements, Some(a), before) {
            return true;
        }
        ancestor = elements[a].parent;
    }
    false
}

// ------------------------------------------------------------ timing

#[derive(Clone, Debug, PartialEq)]
enum Timing {
    Bezier(f64, f64, f64, f64),
    Steps(u32, StepPosition),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum StepPosition {
    Start,
    End,
    None,
    Both,
}

impl Timing {
    const LINEAR: Timing = Timing::Bezier(0.0, 0.0, 1.0, 1.0);
    const EASE: Timing = Timing::Bezier(0.25, 0.1, 0.25, 1.0);

    fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        Some(match text.as_str() {
            "linear" => Self::LINEAR,
            "ease" => Self::EASE,
            "ease-in" => Self::Bezier(0.42, 0.0, 1.0, 1.0),
            "ease-out" => Self::Bezier(0.0, 0.0, 0.58, 1.0),
            "ease-in-out" => Self::Bezier(0.42, 0.0, 0.58, 1.0),
            "step-start" => Self::Steps(1, StepPosition::Start),
            "step-end" => Self::Steps(1, StepPosition::End),
            _ => {
                let (name, args) = text.strip_suffix(')')?.split_once('(')?;
                let args: Vec<&str> = args.split(',').map(str::trim).collect();
                match name.trim() {
                    "cubic-bezier" => {
                        let n: Vec<f64> =
                            args.iter().map(|a| a.parse().ok()).collect::<Option<_>>()?;
                        match n.as_slice() {
                            [a, b, c, d]
                                if a.is_finite()
                                    && b.is_finite()
                                    && c.is_finite()
                                    && d.is_finite() =>
                            {
                                Self::Bezier(a.clamp(0.0, 1.0), *b, c.clamp(0.0, 1.0), *d)
                            }
                            _ => return None,
                        }
                    }
                    "steps" => {
                        let count = args.first()?.parse::<u32>().ok()?.max(1);
                        let position = match args.get(1).copied().unwrap_or("end") {
                            "start" | "jump-start" => StepPosition::Start,
                            "end" | "jump-end" => StepPosition::End,
                            "jump-none" => StepPosition::None,
                            "jump-both" => StepPosition::Both,
                            _ => return None,
                        };
                        Self::Steps(count, position)
                    }
                    _ => return None,
                }
            }
        })
    }

    fn apply(&self, x: f64) -> f64 {
        match self {
            Self::Steps(count, position) => {
                let count = f64::from(*count);
                let (jumps, offset) = match position {
                    StepPosition::Start => (count, 1.0),
                    StepPosition::End => (count, 0.0),
                    StepPosition::None => ((count - 1.0).max(1.0), 0.0),
                    StepPosition::Both => (count + 1.0, 1.0),
                };
                let step = (x * count).floor().min(count - 1.0) + offset;
                let step = if x >= 1.0 { count - 1.0 + offset } else { step };
                (step / jumps).clamp(0.0, 1.0)
            }
            Self::Bezier(x1, y1, x2, y2) => {
                if (*x1, *y1, *x2, *y2) == (0.0, 0.0, 1.0, 1.0) {
                    return x;
                }
                let bezier = |t: f64, a: f64, b: f64| {
                    3.0 * (1.0 - t).powi(2) * t * a + 3.0 * (1.0 - t) * t * t * b + t.powi(3)
                };
                let (mut low, mut high) = (0.0, 1.0);
                let mut t = x;
                for _ in 0..40 {
                    let value = bezier(t, *x1, *x2);
                    if (value - x).abs() < 1e-7 {
                        break;
                    }
                    if value < x {
                        low = t;
                    } else {
                        high = t;
                    }
                    t = (low + high) / 2.0;
                }
                bezier(t, *y1, *y2)
            }
        }
    }
}

#[derive(Clone, Debug)]
struct CssAnimation {
    name: String,
    duration: f64,
    delay: f64,
    iterations: f64,
    direction: String,
    fill: String,
    timing: Timing,
    paused: bool,
}

impl Default for CssAnimation {
    fn default() -> Self {
        Self {
            name: "none".into(),
            duration: 0.0,
            delay: 0.0,
            iterations: 1.0,
            direction: "normal".into(),
            fill: "none".into(),
            timing: Timing::EASE,
            paused: false,
        }
    }
}

impl CssAnimation {
    /// Progress through the current iteration (0-1, after direction), and
    /// whether the iteration runs forwards, at `seconds`. `None` when the
    /// animation has no effect then.
    fn progress(&self, seconds: f64) -> Option<(f64, bool)> {
        let seconds = if self.paused { 0.0 } else { seconds };
        let local = seconds - self.delay;
        let total = self.duration * self.iterations;
        let (iteration, fraction) = if local < 0.0 {
            if !matches!(self.fill.as_str(), "backwards" | "both") {
                return None;
            }
            (0.0, 0.0)
        } else if self.duration <= 0.0 || local >= total {
            if !matches!(self.fill.as_str(), "forwards" | "both") {
                return None;
            }
            if !total.is_finite() {
                return None;
            }
            let end = self.iterations;
            let iteration = if end.fract() == 0.0 {
                (end - 1.0).max(0.0)
            } else {
                end.floor()
            };
            let fraction = if end.fract() == 0.0 { 1.0 } else { end.fract() };
            (iteration, fraction)
        } else {
            let position = local / self.duration;
            (position.floor(), position.fract())
        };
        let forwards = match self.direction.as_str() {
            "reverse" => false,
            "alternate" => (iteration as u64).is_multiple_of(2),
            "alternate-reverse" => !(iteration as u64).is_multiple_of(2),
            _ => true,
        };
        Some((if forwards { fraction } else { 1.0 - fraction }, forwards))
    }
}

fn css_animations(declarations: &[(String, String)]) -> Vec<CssAnimation> {
    let mut list: Vec<CssAnimation> = Vec::new();
    let longhand =
        |list: &mut Vec<CssAnimation>, value: &str, set: &dyn Fn(&mut CssAnimation, &str)| {
            let values = split_top(value, ',');
            if list.is_empty() {
                list.resize(values.len(), CssAnimation::default());
            }
            for (i, animation) in list.iter_mut().enumerate() {
                set(animation, values[i % values.len().max(1)].trim());
            }
        };
    for (property, value) in declarations {
        match property.as_str() {
            "animation" => {
                list = split_top(value, ',')
                    .iter()
                    .map(|item| shorthand(item))
                    .collect();
            }
            "animation-name" => {
                let names: Vec<String> = split_top(value, ',')
                    .iter()
                    .map(|n| n.trim().to_string())
                    .collect();
                list.resize(names.len(), CssAnimation::default());
                for (animation, name) in list.iter_mut().zip(names) {
                    animation.name = name;
                }
            }
            "animation-duration" => longhand(&mut list, value, &|a, v| {
                a.duration = clock_seconds(v).unwrap_or(0.0)
            }),
            "animation-delay" => longhand(&mut list, value, &|a, v| {
                a.delay = signed_seconds(v).unwrap_or(0.0)
            }),
            "animation-iteration-count" => longhand(&mut list, value, &|a, v| {
                a.iterations = if v == "infinite" {
                    f64::INFINITY
                } else {
                    v.parse().unwrap_or(1.0f64).max(0.0)
                }
            }),
            "animation-direction" => longhand(&mut list, value, &|a, v| a.direction = v.into()),
            "animation-fill-mode" => longhand(&mut list, value, &|a, v| a.fill = v.into()),
            "animation-timing-function" => longhand(&mut list, value, &|a, v| {
                a.timing = Timing::parse(v).unwrap_or(Timing::EASE)
            }),
            "animation-play-state" => longhand(&mut list, value, &|a, v| a.paused = v == "paused"),
            _ => {}
        }
    }
    list.retain(|a| a.name != "none" && !a.name.is_empty());
    list
}

fn signed_seconds(value: &str) -> Option<f64> {
    let value = value.trim();
    match value.strip_prefix('-') {
        Some(rest) => clock_seconds(rest).map(|s| -s),
        None => clock_seconds(value),
    }
}

fn shorthand(item: &str) -> CssAnimation {
    let mut animation = CssAnimation::default();
    let mut times = 0;
    let mut fill_set = false;
    for token in split_top(item.trim(), ' ') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if let Some(timing) = Timing::parse(&lower) {
            animation.timing = timing;
        } else if (lower.ends_with("ms") || lower.ends_with('s'))
            && let Some(seconds) = signed_seconds(&lower)
        {
            if times == 0 {
                animation.duration = seconds.max(0.0);
            } else {
                animation.delay = seconds;
            }
            times += 1;
        } else if lower == "infinite" {
            animation.iterations = f64::INFINITY;
        } else if let Ok(count) = lower.parse::<f64>() {
            animation.iterations = count.max(0.0);
        } else if matches!(
            lower.as_str(),
            "normal" | "reverse" | "alternate" | "alternate-reverse"
        ) {
            animation.direction = lower;
        } else if matches!(lower.as_str(), "forwards" | "backwards" | "both")
            || (lower == "none" && !fill_set)
        {
            // A first `none` is the fill mode; a second is the name.
            fill_set = true;
            animation.fill = lower;
        } else if matches!(lower.as_str(), "running" | "paused") {
            animation.paused = lower == "paused";
        } else {
            animation.name = token.trim_matches(|c| c == '"' || c == '\'').to_string();
        }
    }
    animation
}

fn keyframe_properties(frames: &[Keyframe]) -> Vec<String> {
    let mut properties: Vec<String> = Vec::new();
    for frame in frames {
        for (property, _) in &frame.declarations {
            if (property == "transform" || ANIMATED.contains(&property.as_str()))
                && !properties.contains(property)
            {
                properties.push(property.clone());
            }
        }
    }
    properties
}

fn interpolate_keyframes(
    frames: &[Keyframe],
    property: &str,
    progress: f64,
    timing: &Timing,
    base: Option<&str>,
) -> Option<String> {
    let mut stops: Vec<(f64, String, Timing)> = frames
        .iter()
        .filter_map(|frame| {
            let value = frame
                .declarations
                .iter()
                .rev()
                .find(|(p, _)| p == property)?
                .1
                .clone();
            let own = frame
                .declarations
                .iter()
                .rev()
                .find(|(p, _)| p == "animation-timing-function")
                .and_then(|(_, v)| Timing::parse(v))
                .unwrap_or_else(|| timing.clone());
            Some((frame.offset, value, own))
        })
        .collect();
    let underlying = base
        .map(str::to_string)
        .unwrap_or_else(|| initial(property).to_string());
    if stops.first().is_none_or(|s| s.0 > 0.0) {
        stops.insert(0, (0.0, underlying.clone(), timing.clone()));
    }
    if stops.last().is_none_or(|s| s.1.is_empty() || s.0 < 1.0) {
        stops.push((1.0, underlying, timing.clone()));
    }
    let after = stops
        .iter()
        .position(|s| s.0 > progress)
        .unwrap_or(stops.len() - 1);
    let before = after.saturating_sub(1);
    let (start, from, easing) = &stops[before];
    let (end, to, _) = &stops[after];
    if before == after || end - start <= f64::EPSILON {
        return Some(to.clone());
    }
    let local = ((progress - start) / (end - start)).clamp(0.0, 1.0);
    Some(mix(property, from, to, easing.apply(local)))
}

fn initial(property: &str) -> &'static str {
    match property {
        "transform" => "none",
        "visibility" => "visible",
        "display" => "inline",
        "fill" => "black",
        "stroke" => "none",
        "stroke-width" => "1",
        "stroke-dashoffset" => "0",
        _ => "1",
    }
}

/// The value `fraction` of the way from `from` to `to`.
fn mix(property: &str, from: &str, to: &str, fraction: f64) -> String {
    if property == "transform" {
        return mix_transforms(from, to, fraction);
    }
    if matches!(property, "visibility" | "display") {
        // Between the ends, a shown value wins over a hidden one, as
        // browsers animate visibility.
        let hidden = |v: &str| matches!(v.trim(), "hidden" | "collapse" | "none");
        let use_to = if fraction <= 0.0 {
            false
        } else if fraction >= 1.0 || (hidden(from) && !hidden(to)) {
            true
        } else if hidden(to) && !hidden(from) {
            false
        } else {
            fraction >= 0.5
        };
        return if use_to {
            to.to_string()
        } else {
            from.to_string()
        };
    }
    if let (Some(a), Some(b)) = (length(from), length(to))
        && a.1 == b.1
    {
        return format!("{}{}", number(a.0 + (b.0 - a.0) * fraction), a.1);
    }
    if let (Ok(a), Ok(b)) = (
        from.trim().parse::<svgtypes::Color>(),
        to.trim().parse::<svgtypes::Color>(),
    ) {
        let channel = |x: u8, y: u8| {
            (f64::from(x) + (f64::from(y) - f64::from(x)) * fraction)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        let alpha =
            (f64::from(a.alpha) + (f64::from(b.alpha) - f64::from(a.alpha)) * fraction) / 255.0;
        return format!(
            "rgba({},{},{},{})",
            channel(a.red, b.red),
            channel(a.green, b.green),
            channel(a.blue, b.blue),
            number(alpha)
        );
    }
    if fraction < 0.5 {
        from.to_string()
    } else {
        to.to_string()
    }
}

/// A number and its unit, such as `12px` or `0.5`.
fn length(value: &str) -> Option<(f64, String)> {
    let value = value.trim();
    let split = value
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
        .unwrap_or(value.len());
    let number = value[..split]
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())?;
    let unit = value[split..].trim();
    if !unit.is_empty() && !unit.chars().all(|c| c.is_ascii_alphabetic() || c == '%') {
        return None;
    }
    Some((number, unit.to_string()))
}

/// Transform functions with their arguments in user units and degrees.
fn transform_list(value: &str) -> Vec<(String, Vec<f64>)> {
    let value = value.trim();
    if value == "none" || value.is_empty() {
        return Vec::new();
    }
    let mut functions = Vec::new();
    let mut rest = value;
    while let Some(open) = rest.find('(') {
        let name = rest[..open]
            .trim()
            .trim_start_matches(',')
            .trim()
            .to_ascii_lowercase();
        let Some(close) = rest[open..].find(')') else {
            break;
        };
        let arguments: Vec<f64> = rest[open + 1..open + close]
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|a| !a.is_empty())
            .filter_map(|a| {
                let (n, unit) = length(a)?;
                Some(match unit.as_str() {
                    "rad" => n.to_degrees(),
                    "turn" => n * 360.0,
                    "grad" => n * 0.9,
                    _ => n,
                })
            })
            .collect();
        functions.push((name, arguments));
        rest = &rest[open + close + 1..];
    }
    functions
}

fn identity(name: &str, count: usize) -> Vec<f64> {
    let one = name.starts_with("scale");
    if name == "matrix" {
        return vec![1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    }
    vec![if one { 1.0 } else { 0.0 }; count.max(1)]
}

fn mix_transforms(from: &str, to: &str, fraction: f64) -> String {
    let mut a = transform_list(from);
    let mut b = transform_list(to);
    if a.is_empty() {
        a = b
            .iter()
            .map(|(n, args)| (n.clone(), identity(n, args.len())))
            .collect();
    }
    if b.is_empty() {
        b = a
            .iter()
            .map(|(n, args)| (n.clone(), identity(n, args.len())))
            .collect();
    }
    let same = a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| x.0 == y.0);
    if !same {
        return if fraction < 0.5 {
            from.to_string()
        } else {
            to.to_string()
        };
    }
    a.iter()
        .zip(&b)
        .map(|((name, x), (_, y))| {
            let count = x.len().max(y.len());
            let fill = |v: &Vec<f64>, i: usize| -> f64 {
                v.get(i).copied().unwrap_or_else(|| {
                    // scale(x) means scale(x, x); translate(x) means (x, 0).
                    if name == "scale" && i == 1 {
                        v.first().copied().unwrap_or(1.0)
                    } else {
                        identity(name, count)[i.min(identity(name, count).len() - 1)]
                    }
                })
            };
            let args: Vec<String> = (0..count)
                .map(|i| number(fill(x, i) + (fill(y, i) - fill(x, i)) * fraction))
                .collect();
            format!("{name}({})", args.join(","))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A CSS transform in SVG attribute syntax: no units, single-axis functions
/// spelled out.
fn svg_transform(value: &str) -> String {
    transform_list(value)
        .into_iter()
        .map(|(name, args)| {
            let a = |i: usize, default: f64| args.get(i).copied().unwrap_or(default);
            match name.as_str() {
                "translatex" => format!("translate({},0)", number(a(0, 0.0))),
                "translatey" => format!("translate(0,{})", number(a(0, 0.0))),
                "translate" => format!("translate({},{})", number(a(0, 0.0)), number(a(1, 0.0))),
                "scalex" => format!("scale({},1)", number(a(0, 1.0))),
                "scaley" => format!("scale(1,{})", number(a(0, 1.0))),
                "scale" => format!("scale({},{})", number(a(0, 1.0)), number(a(1, a(0, 1.0)))),
                "rotate" | "rotatez" => {
                    if args.len() >= 3 {
                        format!(
                            "rotate({},{},{})",
                            number(a(0, 0.0)),
                            number(a(1, 0.0)),
                            number(a(2, 0.0))
                        )
                    } else {
                        format!("rotate({})", number(a(0, 0.0)))
                    }
                }
                "skewx" => format!("skewX({})", number(a(0, 0.0))),
                "skewy" => format!("skewY({})", number(a(0, 0.0))),
                "skew" => format!("skewX({}) skewY({})", number(a(0, 0.0)), number(a(1, 0.0))),
                "matrix" if args.len() == 6 => format!(
                    "matrix({})",
                    args.iter()
                        .map(|v| number(*v))
                        .collect::<Vec<_>>()
                        .join(",")
                ),
                _ => String::new(),
            }
        })
        .filter(|f| !f.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

// -------------------------------------------------------------- SMIL

/// The value a SMIL element gives its target at `seconds`, or `None` when it
/// has no effect then.
fn smil_value(element: &Element, seconds: f64, notes: &mut Vec<String>) -> Option<String> {
    let begin_text = element.get("begin").unwrap_or("0s");
    let begins: Vec<f64> = begin_text.split(';').filter_map(signed_seconds).collect();
    if begins.is_empty() {
        let note = format!(
            "animations that begin on an event ({}) are drawn as not started",
            begin_text.trim()
        );
        if !notes.contains(&note) {
            notes.push(note);
        }
        return None;
    }
    // The latest begin at or before `seconds`.
    let begin = begins
        .iter()
        .copied()
        .filter(|b| *b <= seconds)
        .fold(f64::NEG_INFINITY, f64::max);
    if !begin.is_finite() {
        return None;
    }
    let duration = element
        .get("dur")
        .and_then(|d| {
            (d.trim() != "indefinite")
                .then(|| clock_seconds(d))
                .flatten()
        })
        .filter(|d| *d > 0.0);
    let repeat = match element.get("repeatCount").map(str::trim) {
        Some("indefinite") => f64::INFINITY,
        Some(count) => count
            .parse::<f64>()
            .ok()
            .filter(|c| *c > 0.0)
            .unwrap_or(1.0),
        None => 1.0,
    };
    let mut active = match duration {
        Some(d) => d * repeat,
        None => f64::INFINITY,
    };
    if let Some(repeat_dur) = element.get("repeatDur") {
        if repeat_dur.trim() == "indefinite" {
            if duration.is_some() && element.get("repeatCount").is_none() {
                active = f64::INFINITY;
            }
        } else if let Some(limit) = clock_seconds(repeat_dur) {
            active = if element.get("repeatCount").is_some() {
                active.min(limit)
            } else {
                limit
            };
        }
    }
    if let Some(end) = element.get("end").and_then(|e| {
        e.split(';')
            .filter_map(signed_seconds)
            .find(|e| *e >= begin)
    }) {
        active = active.min(end - begin);
    }
    let local = seconds - begin;
    let freeze = element.get("fill").is_some_and(|f| f.trim() == "freeze");
    let fraction = if local < active {
        match duration {
            Some(d) => (local / d).fract(),
            None => 0.0,
        }
    } else if freeze {
        match duration {
            Some(d) => {
                let position = active / d;
                if position.fract() == 0.0 {
                    1.0
                } else {
                    position.fract()
                }
            }
            None => 1.0,
        }
    } else {
        return None;
    };
    if element.local() == "set" {
        return element.get("to").map(str::to_string);
    }
    let values: Vec<String> = match element.get("values") {
        Some(values) => values
            .split(';')
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect(),
        None => {
            let from = element.get("from").map(str::to_string);
            let to = element.get("to").map(str::to_string);
            let by = element.get("by").map(str::to_string);
            match (from, to, by) {
                (Some(from), Some(to), _) => vec![from, to],
                (from, None, Some(by)) => {
                    let start = from.unwrap_or_else(|| "0".into());
                    let end = add_values(&start, &by);
                    vec![start, end]
                }
                (None, Some(to), _) => vec![to.clone(), to],
                _ => return None,
            }
        }
    };
    if values.is_empty() {
        return None;
    }
    let mode = element.get("calcMode").map(str::trim).unwrap_or("linear");
    let times: Vec<f64> = element
        .get("keyTimes")
        .map(|k| {
            k.split(';')
                .filter_map(|t| t.trim().parse::<f64>().ok())
                .collect()
        })
        .filter(|t: &Vec<f64>| t.len() == values.len())
        .unwrap_or_else(|| {
            let count = values.len();
            if mode == "discrete" {
                (0..count).map(|i| i as f64 / count as f64).collect()
            } else {
                (0..count)
                    .map(|i| i as f64 / (count.max(2) - 1) as f64)
                    .collect()
            }
        });
    if mode == "discrete" || values.len() == 1 {
        let index = times
            .iter()
            .rposition(|t| *t <= fraction + 1e-9)
            .unwrap_or(0);
        return Some(values[index].clone());
    }
    let after = times
        .iter()
        .position(|t| *t > fraction)
        .unwrap_or(values.len() - 1);
    let before = after.saturating_sub(1);
    let span = times[after] - times[before];
    let local = if span > 0.0 {
        ((fraction - times[before]) / span).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let local = if mode == "spline" {
        match key_spline(element, before, values.len()) {
            Some(curve) => curve.apply(local),
            None => {
                let note = "keySplines that do not give one curve of four numbers from 0 to 1 per interval are read as linear".to_string();
                if !notes.contains(&note) {
                    notes.push(note);
                }
                local
            }
        }
    } else {
        local
    };
    let (from, to) = (&values[before], &values[after]);
    if element.local() == "animateTransform" {
        let a: Vec<f64> = numbers(from);
        let b: Vec<f64> = numbers(to);
        let count = a.len().max(b.len());
        let mixed: Vec<String> = (0..count)
            .map(|i| {
                let x = a.get(i).or(a.last()).copied().unwrap_or(0.0);
                let y = b.get(i).or(b.last()).copied().unwrap_or(0.0);
                number(x + (y - x) * local)
            })
            .collect();
        return Some(mixed.join(" "));
    }
    let name = element.get("attributeName").unwrap_or("");
    Some(mix(name, from, to, local))
}

/// The `keySplines` curve of interval `index` of a SMIL animation with
/// `count` values, or `None` when the list is not one curve of four numbers
/// in 0-1 per interval, which SMIL makes an error.
fn key_spline(element: &Element, index: usize, count: usize) -> Option<Timing> {
    let curves: Vec<Vec<f64>> = element
        .get("keySplines")?
        .split(';')
        .map(str::trim)
        .filter(|curve| !curve.is_empty())
        .map(numbers)
        .collect();
    if curves.len() + 1 != count
        || curves
            .iter()
            .any(|c| c.len() != 4 || c.iter().any(|n| !(0.0..=1.0).contains(n)))
    {
        return None;
    }
    let c = curves.get(index)?;
    Some(Timing::Bezier(c[0], c[1], c[2], c[3]))
}

/// How far an eased change has gone at `x` (0-1) along the cubic Bézier
/// `[x1, y1, x2, y2]`, as CSS `cubic-bezier()` and SMIL `keySplines` define
/// it. The same curve is used for frames, so anything else that reads
/// motion with it agrees with them.
pub(crate) fn cubic_bezier(curve: [f64; 4], x: f64) -> f64 {
    Timing::Bezier(
        curve[0].clamp(0.0, 1.0),
        curve[1],
        curve[2].clamp(0.0, 1.0),
        curve[3],
    )
    .apply(x.clamp(0.0, 1.0))
}

fn numbers(text: &str) -> Vec<f64> {
    text.split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|n| n.parse::<f64>().ok())
        .collect()
}

fn add_values(start: &str, by: &str) -> String {
    let a = numbers(start);
    let b = numbers(by);
    let count = a.len().max(b.len());
    (0..count)
        .map(|i| number(a.get(i).copied().unwrap_or(0.0) + b.get(i).copied().unwrap_or(0.0)))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(svg: &str, seconds: f64) -> String {
        Scene::parse(svg).unwrap().frame(seconds).svg
    }

    #[test]
    fn frame_numbers_stay_finite_when_an_interpolation_overflows() {
        assert_eq!(number(0.123_449), "0.1234");
        assert_eq!(number(-0.000_01), "0");
        assert_eq!(number(12.5), "12.5");
        assert_eq!(number(f64::NAN), "0");
        assert_eq!(number(f64::INFINITY), "0");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect width="10" height="10"><animate attributeName="x" from="-1e308" to="1e308" begin="0s" dur="2s"/></rect></svg>"#;
        let shown = frame(svg, 1.0);
        assert!(!shown.contains("NaN") && !shown.contains("inf"), "{shown}");
        // At the first frame the span (infinite) times zero is NaN.
        let shown = frame(svg, 0.0);
        assert!(!shown.contains("NaN") && !shown.contains("inf"), "{shown}");
    }

    #[test]
    fn smil_set_shows_a_caption_for_its_duration() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><text x="1" y="9" opacity="0">Hi<set attributeName="opacity" to="1" begin="1s" dur="2s"/></text></svg>"#;
        let scene = Scene::parse(svg).unwrap();
        assert!(scene.shown(0.5).is_empty());
        assert_eq!(scene.shown(1.5), vec!["Hi".to_string()]);
        assert!(scene.shown(3.5).is_empty());
        assert!(!scene.frame(1.5).svg.contains("<set"));
        let times = scene.text_times(4.0, 0.25);
        assert_eq!(times, vec![("Hi".to_string(), vec![(1.0, 3.0)])]);
    }

    #[test]
    fn css_keyframes_on_a_parent_group_time_a_subtitle() {
        // As in the report: keyframes on the subtitle's group show it from
        // 1.067 to 2.633 s of a 4 s loop.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512"><style>
            @keyframes subtitle { 0%, 26.6% { opacity: 0 } 26.7%, 65.8% { opacity: 1 } 65.9%, 100% { opacity: 0 } }
            .sub { animation: subtitle 4s linear infinite; }
        </style><g class="sub"><text x="256" y="274">Hello there</text></g></svg>"#;
        let scene = Scene::parse(svg).unwrap();
        assert!(scene.shown(0.5).is_empty());
        assert_eq!(scene.shown(1.5), vec!["Hello there".to_string()]);
        assert!(scene.shown(3.0).is_empty());
        assert_eq!(scene.shown(5.5), vec!["Hello there".to_string()]);
    }

    #[test]
    fn css_transform_animation_turns_about_its_origin() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><style>
            @keyframes spin { from { transform: rotate(0deg) } to { transform: rotate(90deg) } }
            #arm { animation: spin 2s linear forwards; transform-origin: 50px 50px; }
        </style><rect id="arm" x="50" y="40" width="40" height="20"/></svg>"#;
        let half = frame(svg, 1.0);
        assert!(
            half.contains(r#"transform="translate(50 50) rotate(45) translate(-50 -50)""#),
            "{half}"
        );
        let end = frame(svg, 5.0);
        assert!(end.contains("rotate(90)"), "{end}");
        assert!(end.contains("transform-origin:0px 0px"));
    }

    #[test]
    fn a_static_css_transform_is_written_as_an_attribute() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>.r { transform: translateX(30px) }</style><rect class="r" width="5" height="5"/></svg>"#;
        assert!(frame(svg, 0.0).contains(r#"transform="translate(30,0)""#));
    }

    #[test]
    fn animate_transform_replaces_or_adds() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><g transform="translate(10 0)"><animateTransform attributeName="transform" type="rotate" from="0 5 5" to="180 5 5" dur="2s"/><rect width="5" height="5"/></g><g id="b" transform="scale(2)"><animateTransform attributeName="transform" type="translate" values="0 0;10 20" dur="1s" additive="sum" fill="freeze"/></g></svg>"#;
        let at = frame(svg, 1.0);
        assert!(at.contains(r#"<g transform="rotate(90 5 5)">"#), "{at}");
        assert!(
            at.contains(r#"transform="scale(2) translate(10 20)""#),
            "{at}"
        );
    }

    #[test]
    fn smil_timing_follows_repeat_fill_and_discrete_values() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1"><animate attributeName="x" values="0;10;20" calcMode="discrete" dur="3s" repeatCount="2"/></rect><circle r="1"><animate attributeName="r" from="1" to="5" begin="1s" dur="2s" fill="freeze"/></circle></svg>"#;
        let scene = Scene::parse(svg).unwrap();
        assert!(scene.frame(1.5).svg.contains(r#"x="10""#));
        assert!(scene.frame(4.5).svg.contains(r#"x="10""#));
        assert!(!scene.frame(7.0).svg.contains(r#"x=""#));
        assert!(scene.frame(2.0).svg.contains(r#"r="3""#));
        assert!(scene.frame(9.0).svg.contains(r#"r="5""#));
        assert!(scene.frame(0.5).svg.contains(r#"r="1""#));
    }

    #[test]
    fn spline_mode_eases_each_interval_by_its_key_spline() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1"><animate attributeName="x" values="0;100;100" keyTimes="0;0.5;1" calcMode="spline" keySplines="0.42 0 1 1;0 0 1 1" dur="2s"/></rect><circle r="1"><animate attributeName="r" values="0;10" calcMode="spline" keySplines="0 0 2 1" dur="1s"/></circle></svg>"#;
        let scene = Scene::parse(svg).unwrap();
        let eased = cubic_bezier([0.42, 0.0, 1.0, 1.0], 0.5) * 100.0;
        assert!(eased < 40.0);
        let frame = scene.frame(0.5);
        assert!(
            frame.svg.contains(&format!(r#"x="{}""#, number(eased))),
            "{}",
            frame.svg
        );
        assert!(scene.frame(1.0).svg.contains(r#"x="100""#));
        // A curve out of range is an error in SMIL: read as linear, and said.
        assert!(frame.svg.contains(r#"r="5""#), "{}", frame.svg);
        assert!(frame.notes.iter().any(|n| n.contains("keySplines")));
    }

    #[test]
    fn steps_timing_and_alternate_direction() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>
            @keyframes pose { 0% { opacity: 0 } 100% { opacity: 1 } }
            #p { animation: pose 2s steps(2, end) infinite; }
            #q { animation: pose 1s linear infinite alternate; }
        </style><g id="p"><text>pose</text></g><g id="q"/></svg>"#;
        let scene = Scene::parse(svg).unwrap();
        assert!(scene.shown(0.5).iter().all(|t| t != "pose"));
        assert_eq!(scene.shown(1.5), vec!["pose".to_string()]);
        let frame = scene.frame(1.25).svg;
        assert!(frame.contains(r#"id="q" style="opacity:0.75""#), "{frame}");
    }

    #[test]
    fn timing_functions_read_as_browsers_do() {
        assert_eq!(Timing::parse("steps(4, end)").unwrap().apply(0.3), 0.25);
        assert_eq!(Timing::parse("steps(4, start)").unwrap().apply(0.3), 0.5);
        let ease = Timing::parse("ease-in-out").unwrap();
        assert!((ease.apply(0.5) - 0.5).abs() < 1e-3);
        assert!(ease.apply(0.1) < 0.1);
        assert!(Timing::parse("cubic-bezier(1, 2)").is_none());
    }

    #[test]
    fn colours_and_lengths_interpolate() {
        assert_eq!(
            mix("fill", "#000000", "#ffffff", 0.5),
            "rgba(128,128,128,1)"
        );
        assert_eq!(mix("stroke-width", "2px", "4px", 0.25), "2.5px");
        assert_eq!(mix("visibility", "hidden", "visible", 0.1), "visible");
    }

    #[test]
    fn unsupported_parts_are_noted_not_guessed() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>rect:hover{fill:red}</style><rect width="1" height="1"><animate attributeName="x" to="5" begin="click" dur="1s"/></rect><path d="M0 0"><animateMotion path="M0 0 L10 10" dur="1s"/></path></svg>"#;
        let frame = Scene::parse(svg).unwrap().frame(0.5);
        assert!(
            frame.notes.iter().any(|n| n.contains("event")),
            "{:?}",
            frame.notes
        );
        assert!(frame.notes.iter().any(|n| n.contains("animateMotion")));
        assert!(frame.notes.iter().any(|n| n.contains("pseudo-classes")));
        assert!(!frame.svg.contains(r#"x="5""#));
    }

    #[test]
    fn frames_keep_everything_else_as_written() {
        let svg = "<?xml version=\"1.0\"?><!-- c --><svg xmlns=\"http://www.w3.org/2000/svg\"><text>a &amp; b<![CDATA[ <c> ]]></text></svg>";
        let out = frame(svg, 0.0);
        assert_eq!(out, svg);
    }

    #[test]
    fn deep_or_huge_files_are_refused() {
        let deep = "<g>".repeat(MAX_DEPTH + 1);
        assert!(matches!(
            Scene::parse(&format!("<svg>{deep}")),
            Err(TimelineError::TooLarge(_))
        ));
    }
}
