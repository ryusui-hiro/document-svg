//! Checks for SVG that a person or a model wrote.
//!
//! A model that writes SVG makes the same few mistakes again and again: text
//! that runs out of its box or off the page, labels drawn on top of each
//! other, shapes placed outside the page, and markup that does not parse.
//! [`check_svg`] finds those, and SVG that is unsafe to show (scripts, event
//! handlers, external references), so a loop of "write, check, fix" can run
//! without a person looking at every attempt. Positions of text are estimated
//! from the font size, so a finding is a reason to look, not proof.
//!
//! An SVG that moves or plays sound as code, as Qwen-SVG writes it, is
//! counted by [`crate::layers::inspect`] into [`CheckReport::layers`]; its
//! audio windows are checked against the published layout, and subtitles that
//! take turns at one spot are not reported as drawn on top of each other.

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::Serialize;

use crate::layers::{Layers, inspect};
use crate::prompt::{attribute, estimate_width, text_lines};
use crate::svg::geometry::{Point2D, Transform2D, parse_transform};
use crate::svg::reader::decompose_svg_path;

/// One problem found in an SVG.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct CheckIssue {
    /// `malformed`, `no-size`, `active-content`, `external-reference`,
    /// `outside-page`, `text-outside-page`, `text-overflow`, `text-overlap`,
    /// `audio-code`, `caption-audio`, `animation-transform`,
    /// `animation-origin` or `animation-conflict`.
    pub kind: &'static str,
    pub message: String,
    /// The element's id, or the text it concerns, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

/// What [`check_svg`] found.
#[derive(Clone, Debug, Serialize)]
pub struct CheckReport {
    pub width: f64,
    pub height: f64,
    pub elements: usize,
    pub text_lines: usize,
    /// What the SVG draws, moves, writes and plays.
    pub layers: Layers,
    pub issues: Vec<CheckIssue>,
}

impl CheckReport {
    pub fn ok(&self) -> bool {
        self.issues.is_empty()
    }
}

/// Most issues of one kind reported; the rest are counted in one line.
const MAX_ISSUES_PER_KIND: usize = 20;

#[derive(Clone, Copy, Debug)]
struct Bounds {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Bounds {
    fn empty() -> Self {
        Self {
            left: f64::INFINITY,
            top: f64::INFINITY,
            right: f64::NEG_INFINITY,
            bottom: f64::NEG_INFINITY,
        }
    }

    fn add(&mut self, point: Point2D) {
        if point.x.is_finite() && point.y.is_finite() {
            self.left = self.left.min(point.x);
            self.top = self.top.min(point.y);
            self.right = self.right.max(point.x);
            self.bottom = self.bottom.max(point.y);
        }
    }

    fn is_empty(&self) -> bool {
        self.left > self.right || self.top > self.bottom
    }

    fn area(&self) -> f64 {
        if self.is_empty() {
            0.0
        } else {
            (self.right - self.left) * (self.bottom - self.top)
        }
    }

    fn intersection(&self, other: &Bounds) -> Bounds {
        Bounds {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }
}

/// A filled or outlined box a label could sit in.
struct Container {
    bounds: Bounds,
}

/// Check an SVG document.
pub fn check_svg(svg: &[u8]) -> CheckReport {
    let text = String::from_utf8_lossy(svg);
    let mut report = CheckReport {
        width: 0.0,
        height: 0.0,
        elements: 0,
        text_lines: 0,
        layers: Layers::default(),
        issues: Vec::new(),
    };
    let (layers, audio_problems) = inspect(&text);
    report.layers = layers;
    let mut reader = Reader::from_str(&text);
    let mut stack: Vec<Transform2D> = Vec::new();
    let mut skip = 0usize;
    let mut root_seen = false;
    let mut shapes: Vec<(Option<String>, Bounds)> = Vec::new();
    let mut containers: Vec<Container> = Vec::new();

    loop {
        let event = match reader.read_event() {
            Ok(event) => event,
            Err(error) => {
                report.issues.push(CheckIssue {
                    kind: "malformed",
                    message: format!(
                        "not well-formed XML at byte {}: {error}",
                        reader.error_position()
                    ),
                    subject: None,
                });
                return report;
            }
        };
        let (element, empty) = match &event {
            Event::Start(element) => (element.clone(), false),
            Event::Empty(element) => (element.clone(), true),
            Event::End(_) => {
                stack.pop();
                skip = skip.saturating_sub(1);
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        let name = element.local_name().as_ref().to_vec();
        report.elements += 1;
        let parent = stack.last().copied().unwrap_or(Transform2D::identity());
        let transform = attribute(&element, b"transform")
            .map_or(parent, |value| parent.multiply(&parse_transform(&value)));
        if !empty {
            stack.push(transform);
        }

        if !root_seen {
            root_seen = true;
            if name != b"svg" {
                report.issues.push(CheckIssue {
                    kind: "malformed",
                    message: format!(
                        "the root element is <{}>, not <svg>",
                        String::from_utf8_lossy(&name)
                    ),
                    subject: None,
                });
                return report;
            }
            let (width, height) = root_size(&element);
            report.width = width;
            report.height = height;
            if width <= 0.0 || height <= 0.0 {
                report.issues.push(CheckIssue {
                    kind: "no-size",
                    message: "the <svg> has no viewBox and no width and height".into(),
                    subject: None,
                });
            }
        }

        // Unsafe content is reported wherever it is, definitions included.
        let id = attribute(&element, b"id");
        if matches!(name.as_slice(), b"script" | b"foreignObject" | b"iframe") {
            let mut message = format!(
                "<{}> can run code or load a page when the SVG is opened inline",
                String::from_utf8_lossy(&name)
            );
            if name == b"script" && report.layers.has_audio() {
                message.push_str(
                    "; here it is likely the decoder that plays the audio windows, so open the file \
                     on its own or in a sandboxed frame rather than inline",
                );
            }
            push_issue(&mut report, "active-content", message, id.clone());
        }
        for attr in element.attributes().flatten() {
            let key = String::from_utf8_lossy(attr.key.local_name().as_ref()).to_ascii_lowercase();
            let value = String::from_utf8_lossy(&attr.value).trim().to_string();
            if key.starts_with("on") {
                push_issue(
                    &mut report,
                    "active-content",
                    format!("event handler {key}"),
                    id.clone(),
                );
            } else if key == "href"
                && !value.starts_with('#')
                && !value.to_ascii_lowercase().starts_with("data:image/")
            {
                push_issue(
                    &mut report,
                    "external-reference",
                    format!("href to {value:?} loads something from outside the file"),
                    id.clone(),
                );
            }
        }

        if skip > 0
            || matches!(
                name.as_slice(),
                b"defs" | b"clipPath" | b"mask" | b"pattern" | b"marker" | b"symbol" | b"metadata"
            )
        {
            if !empty {
                skip += 1;
            }
            continue;
        }

        if let Some(bounds) = shape_bounds(&name, &element, transform)
            && !bounds.is_empty()
        {
            // A box is a closed shape that is filled or outlined; an open
            // path is a line, however it is painted.
            let closed = name != b"path"
                || attribute(&element, b"d").is_some_and(|d| d.contains(['z', 'Z']));
            let filled = closed
                && (attribute(&element, b"fill").is_none_or(|fill| fill != "none")
                    || attribute(&element, b"stroke").is_some_and(|stroke| stroke != "none"));
            let page = Bounds {
                left: 0.0,
                top: 0.0,
                right: report.width,
                bottom: report.height,
            };
            if report.width > 0.0 && bounds.intersection(&page).is_empty() {
                shapes.push((id.clone(), bounds));
            }
            if filled
                && matches!(
                    name.as_slice(),
                    b"rect" | b"ellipse" | b"circle" | b"polygon" | b"path"
                )
                && bounds.area() < report.width * report.height * 0.9
            {
                containers.push(Container { bounds });
            }
        }
    }

    let (page_width, page_height) = (report.width, report.height);
    for (id, bounds) in shapes {
        push_issue(
            &mut report,
            "outside-page",
            format!(
                "a shape at ({:.0}, {:.0})–({:.0}, {:.0}) lies entirely outside the {:.0} × {:.0} page",
                bounds.left, bounds.top, bounds.right, bounds.bottom, page_width, page_height
            ),
            id,
        );
    }

    for problem in audio_problems {
        push_issue(&mut report, "audio-code", problem.message, problem.subject);
    }
    if report.layers.keyframes > 0 {
        for problem in crate::layers::motion_problems(&text) {
            push_issue(
                &mut report,
                problem.kind,
                problem.message,
                Some(problem.subject),
            );
        }
    }
    let silent: Vec<_> = report
        .layers
        .silent_captions(0.1)
        .into_iter()
        .map(|caption| {
            (
                format!(
                    "the caption shown {:.1}-{:.1} s has no audio window in that time: if it is dialogue, its sound is missing or out of step",
                    caption.start, caption.end
                ),
                caption.text.clone(),
            )
        })
        .collect();
    for (message, text) in silent {
        push_issue(&mut report, "caption-audio", message, Some(text));
    }

    let lines = text_lines(&text, 2).unwrap_or_default();
    report.text_lines = lines.len();
    let boxes: Vec<Bounds> = lines
        .iter()
        .map(|line| Bounds {
            left: line.x,
            top: line.y - line.size * 0.8,
            right: line.x + estimate_width(&line.text, line.size),
            bottom: line.y + line.size * 0.2,
        })
        .collect();
    for (line, bounds) in lines.iter().zip(&boxes) {
        if page_width > 0.0
            && (bounds.left < -0.5
                || bounds.top < -0.5
                || bounds.right > page_width + 0.5
                || bounds.bottom > page_height + 0.5)
        {
            push_issue(
                &mut report,
                "text-outside-page",
                format!(
                    "text at ({:.0}, {:.0}) runs past the edge of the {:.0} × {:.0} page",
                    line.x, line.y, page_width, page_height
                ),
                Some(line.text.clone()),
            );
        }
        // The smallest box around the point the text is anchored at, tall
        // enough to hold the line, is the one it belongs to.
        let owner = containers
            .iter()
            .filter(|container| {
                let b = container.bounds;
                b.right - b.left >= line.size * 2.0
                    && line.anchor_x >= b.left - 0.5
                    && line.anchor_x <= b.right + 0.5
                    && b.top <= bounds.top + line.size * 0.25
                    && b.bottom >= bounds.bottom - line.size * 0.25
            })
            .min_by(|a, b| a.bounds.area().total_cmp(&b.bounds.area()));
        if let Some(owner) = owner {
            let overflow = (bounds.right - owner.bounds.right).max(owner.bounds.left - bounds.left);
            if overflow > line.size * 0.5 {
                push_issue(
                    &mut report,
                    "text-overflow",
                    format!(
                        "text at ({:.0}, {:.0}) runs about {:.0} units past the edge of its box",
                        line.x, line.y, overflow
                    ),
                    Some(line.text.clone()),
                );
            }
        }
    }
    // In a file that moves, lines anchored at the same point are taken to be
    // subtitles or captions shown one after another.
    let moves = report.layers.has_motion();
    let takes_turns = |a: &crate::prompt::TextLine, b: &crate::prompt::TextLine| {
        moves && (a.anchor_x - b.anchor_x).abs() < 0.5 && (a.y - b.y).abs() < 0.5
    };
    for first in 0..boxes.len() {
        for second in first + 1..boxes.len() {
            if takes_turns(&lines[first], &lines[second]) {
                continue;
            }
            let overlap = boxes[first].intersection(&boxes[second]).area();
            let smaller = boxes[first].area().min(boxes[second].area());
            if smaller > 0.0 && overlap / smaller > 0.3 {
                push_issue(
                    &mut report,
                    "text-overlap",
                    format!(
                        "{:?} and {:?} are drawn on top of each other",
                        lines[first].text, lines[second].text
                    ),
                    Some(lines[first].text.clone()),
                );
            }
        }
    }
    summarise_overflowing_kinds(&mut report);
    report
}

/// One element of an [`outline`]: a part a person or a model can name.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OutlineItem {
    /// How many listed elements it is inside.
    pub depth: usize,
    pub element: String,
    pub id: String,
    /// Left, top, right and bottom on the page, around every shape inside,
    /// transforms applied. `None` when it holds no shape, such as text alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f64; 4]>,
    /// Shapes and `<text>` elements inside it, itself included.
    pub shapes: usize,
    pub texts: usize,
}

/// Most elements an [`outline`] lists.
pub const MAX_OUTLINE_ITEMS: usize = 400;

/// The parts of an SVG that have an id, nested as they are in the file, each
/// with the box on the page around what it draws. Groups named by part, as
/// Qwen-SVG writes them and docsvg's converters write shapes, make this a map
/// a model can edit by: "move `kite-tail` left" names one element and says
/// where it is, for a fraction of the SVG's tokens. Definitions, styles,
/// scripts, animation and audio elements are left out. The second value says
/// whether the list stopped at [`MAX_OUTLINE_ITEMS`].
pub fn outline(svg: &str) -> (Vec<OutlineItem>, bool) {
    let mut reader = Reader::from_str(svg);
    let mut items: Vec<OutlineItem> = Vec::new();
    // For each open element: its transform, whether it is listed, and
    // whether it starts a part that is not drawn.
    let mut stack: Vec<(Transform2D, Option<usize>, bool)> = Vec::new();
    let mut skip = 0usize;
    let mut truncated = false;
    let mut root_seen = false;
    loop {
        let (element, empty) = match reader.read_event() {
            Ok(Event::Start(element)) => (element, false),
            Ok(Event::Empty(element)) => (element, true),
            Ok(Event::End(_)) => {
                if let Some((_, _, skipped)) = stack.pop()
                    && skipped
                {
                    skip = skip.saturating_sub(1);
                }
                continue;
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => continue,
        };
        let name = element.local_name().as_ref().to_vec();
        let parent = stack
            .last()
            .map(|(transform, _, _)| *transform)
            .unwrap_or_default();
        let transform = attribute(&element, b"transform")
            .map_or(parent, |value| parent.multiply(&parse_transform(&value)));
        let hidden = skip > 0
            || matches!(
                name.as_slice(),
                b"defs"
                    | b"clipPath"
                    | b"mask"
                    | b"pattern"
                    | b"marker"
                    | b"symbol"
                    | b"metadata"
                    | b"style"
                    | b"script"
                    | b"title"
                    | b"desc"
                    | b"animate"
                    | b"animateTransform"
                    | b"animateMotion"
                    | b"set"
                    | b"cosine"
                    | b"band"
                    | b"linearGradient"
                    | b"radialGradient"
                    | b"filter"
            );
        let starts_skip = hidden && skip == 0;
        let mut listed = None;
        if !hidden && root_seen {
            if let Some(id) = attribute(&element, b"id").filter(|id| !id.trim().is_empty()) {
                if items.len() < MAX_OUTLINE_ITEMS {
                    let depth = stack.iter().filter(|(_, index, _)| index.is_some()).count();
                    items.push(OutlineItem {
                        depth,
                        element: String::from_utf8_lossy(&name).into_owned(),
                        id: id.trim().to_string(),
                        bounds: None,
                        shapes: 0,
                        texts: 0,
                    });
                    listed = Some(items.len() - 1);
                } else {
                    truncated = true;
                }
            }
            let is_text = name == b"text";
            // Text is placed by the point it starts from: the box holds that
            // point, which is enough to find it on the page.
            let bounds = if is_text {
                let mut point = Bounds::empty();
                point.add(
                    transform.apply(Point2D::new(number(&element, b"x"), number(&element, b"y"))),
                );
                Some(point)
            } else {
                shape_bounds(&name, &element, transform)
            }
            .filter(|b| !b.is_empty());
            let owners: Vec<usize> = stack
                .iter()
                .filter_map(|(_, index, _)| *index)
                .chain(listed)
                .collect();
            for owner in owners {
                let item = &mut items[owner];
                if is_text {
                    item.texts += 1;
                }
                if let Some(bounds) = bounds {
                    if !is_text {
                        item.shapes += 1;
                    }
                    let [left, top, right, bottom] = item.bounds.unwrap_or([
                        f64::INFINITY,
                        f64::INFINITY,
                        f64::NEG_INFINITY,
                        f64::NEG_INFINITY,
                    ]);
                    item.bounds = Some([
                        left.min(bounds.left),
                        top.min(bounds.top),
                        right.max(bounds.right),
                        bottom.max(bounds.bottom),
                    ]);
                }
            }
        }
        root_seen = true;
        if !empty {
            if starts_skip {
                skip += 1;
            }
            stack.push((transform, listed, starts_skip));
        }
    }
    (items, truncated)
}

/// What an edit changed, element by element, matched by id.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct EditReport {
    /// Ids in the new SVG that were not in the old one.
    pub added: Vec<String>,
    /// Ids in the old SVG that are gone.
    pub removed: Vec<String>,
    /// IDs whose element, attributes, text or anonymous content changed.
    /// Change labels include `text`, `element` and `unnamed-descendants`.
    pub changed: Vec<(String, Vec<String>)>,
    /// Elements with an id that are exactly as they were.
    pub unchanged: usize,
    /// When set, no comparison was performed. Empty edit lists are not a pass.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparison_issue: Option<String>,
}

// Anonymous descendants belong to their nearest named ancestor. A named
// descendant starts its own scope, so allowing a group does not allow edits
// to a separately named child.
#[derive(PartialEq)]
enum UnnamedPart {
    Start(String, Vec<(String, String)>),
    End,
    Text(String),
    Cdata(String),
    Reference(String),
}

struct IdElement {
    id: String,
    name: String,
    attributes: Vec<(String, String)>,
    text: String,
    unnamed: Vec<UnnamedPart>,
}

fn edit_attributes(element: &quick_xml::events::BytesStart<'_>) -> Vec<(String, String)> {
    let mut attributes: Vec<_> = element
        .attributes()
        .flatten()
        .filter(|attr| attr.key.as_ref() != b"id")
        .map(|attr| {
            (
                String::from_utf8_lossy(attr.key.as_ref()).into_owned(),
                String::from_utf8_lossy(&attr.value).trim().to_string(),
            )
        })
        .collect();
    attributes.sort();
    attributes
}

fn elements_by_id(svg: &str) -> std::result::Result<Vec<IdElement>, String> {
    let mut reader = Reader::from_str(svg);
    let mut found: Vec<IdElement> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut has_root = false;
    // Stack of (nearest named owner, whether this element introduced it).
    let mut open: Vec<(Option<usize>, bool)> = Vec::new();
    loop {
        match reader.read_event() {
            Ok(event @ (Event::Start(_) | Event::Empty(_))) => {
                let (element, empty) = match &event {
                    Event::Start(element) => (element, false),
                    Event::Empty(element) => (element, true),
                    _ => unreachable!(),
                };
                if open.is_empty() {
                    if has_root || element.local_name().as_ref() != b"svg" {
                        return Err("expected exactly one SVG root".into());
                    }
                    has_root = true;
                }
                // Reject broken attribute lists instead of comparing the prefix
                // that happened to parse.
                let mut id = None;
                for attr in element.attributes() {
                    let attr = attr.map_err(|error| error.to_string())?;
                    if attr.key.as_ref() == b"id" {
                        let raw = String::from_utf8_lossy(&attr.value);
                        let value = quick_xml::escape::unescape(&raw)
                            .map_err(|error| format!("invalid ID: {error}"))?;
                        if !value.trim().is_empty() {
                            id = Some(value.trim().to_owned());
                        }
                    }
                }
                let named = id.is_some();
                let owner = if let Some(id) = id {
                    if !seen.insert(id.clone()) {
                        return Err(format!("duplicate ID {id:?}"));
                    }
                    let index = found.len();
                    found.push(IdElement {
                        id,
                        name: String::from_utf8_lossy(element.local_name().as_ref()).into_owned(),
                        attributes: edit_attributes(element),
                        text: String::new(),
                        unnamed: Vec::new(),
                    });
                    Some(index)
                } else {
                    let owner = open.last().and_then(|(owner, _)| *owner);
                    if let Some(index) = owner {
                        let scope = &mut found[index].unnamed;
                        scope.push(UnnamedPart::Start(
                            String::from_utf8_lossy(element.name().as_ref()).into_owned(),
                            edit_attributes(element),
                        ));
                        if empty {
                            scope.push(UnnamedPart::End);
                        }
                    }
                    owner
                };
                if !empty {
                    open.push((owner, named));
                }
            }
            Ok(Event::Text(text)) => {
                if open.is_empty() && !String::from_utf8_lossy(&text).trim().is_empty() {
                    return Err("non-whitespace text outside the SVG root".into());
                }
                if let Some((Some(index), named)) = open.last().copied() {
                    let text = String::from_utf8_lossy(&text);
                    if named {
                        found[index].text.push_str(&text);
                    } else if !text.trim().is_empty() {
                        found[index]
                            .unnamed
                            .push(UnnamedPart::Text(text.into_owned()));
                    }
                }
            }
            Ok(Event::CData(text)) => {
                if let Some((Some(index), named)) = open.last().copied() {
                    let text = String::from_utf8_lossy(&text);
                    if named {
                        found[index].text.push_str(&text);
                    } else {
                        found[index]
                            .unnamed
                            .push(UnnamedPart::Cdata(text.into_owned()));
                    }
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if let Some((Some(index), named)) = open.last().copied() {
                    let reference = String::from_utf8_lossy(&reference);
                    if named {
                        found[index].text.push('&');
                        found[index].text.push_str(&reference);
                        found[index].text.push(';');
                    } else {
                        found[index]
                            .unnamed
                            .push(UnnamedPart::Reference(reference.into_owned()));
                    }
                }
            }
            Ok(Event::End(_)) => match open.pop() {
                Some((Some(index), false)) => found[index].unnamed.push(UnnamedPart::End),
                Some(_) => {}
                None => return Err("unmatched closing tag".into()),
            },
            Ok(Event::Eof) => break,
            Err(error) => return Err(error.to_string()),
            Ok(_) => {}
        }
    }
    if !has_root || !open.is_empty() {
        return Err("missing or unclosed SVG root".into());
    }
    for entry in &mut found {
        entry.text = entry.text.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    Ok(found)
}

/// Compare named scopes, including anonymous descendants owned by each scope.
/// This is a source comparison, not a rendered guarantee: anonymous content
/// outside named scopes and the paint order of named siblings are not covered.
pub fn compare_edits(before: &str, after: &str) -> EditReport {
    let old = elements_by_id(before).map_err(|error| format!("Before SVG: {error}"));
    let new = elements_by_id(after).map_err(|error| format!("After SVG: {error}"));
    let mut report = EditReport::default();
    let (old, new) = match (old, new) {
        (Ok(old), Ok(new)) => (old, new),
        (Err(error), _) | (_, Err(error)) => {
            report.comparison_issue = Some(error);
            return report;
        }
    };
    for current in &new {
        match old.iter().find(|entry| entry.id == current.id) {
            None => report.added.push(current.id.clone()),
            Some(previous) => {
                let mut what = Vec::new();
                if previous.name != current.name {
                    what.push("element".to_string());
                }
                let mut names: Vec<&String> = current
                    .attributes
                    .iter()
                    .chain(&previous.attributes)
                    .map(|(name, _)| name)
                    .collect();
                names.sort();
                names.dedup();
                for name in names {
                    let value = |list: &Vec<(String, String)>| {
                        list.iter()
                            .find(|(other, _)| other == name)
                            .map(|(_, value)| value.clone())
                    };
                    if value(&current.attributes) != value(&previous.attributes) {
                        what.push(name.clone());
                    }
                }
                if previous.text != current.text {
                    what.push("text".to_string());
                }
                if previous.unnamed != current.unnamed {
                    what.push("unnamed-descendants".to_string());
                }
                if what.is_empty() {
                    report.unchanged += 1;
                } else {
                    report.changed.push((current.id.clone(), what));
                }
            }
        }
    }
    for previous in &old {
        if !new.iter().any(|entry| entry.id == previous.id) {
            report.removed.push(previous.id.clone());
        }
    }
    report
}

fn push_issue(
    report: &mut CheckReport,
    kind: &'static str,
    message: String,
    subject: Option<String>,
) {
    report.issues.push(CheckIssue {
        kind,
        message,
        subject,
    });
}

/// Keep at most [`MAX_ISSUES_PER_KIND`] of each kind, and say how many more.
fn summarise_overflowing_kinds(report: &mut CheckReport) {
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    let mut kept = Vec::new();
    for issue in report.issues.drain(..) {
        let count = match counts.iter_mut().find(|(kind, _)| *kind == issue.kind) {
            Some((_, count)) => {
                *count += 1;
                *count
            }
            None => {
                counts.push((issue.kind, 1));
                1
            }
        };
        if count <= MAX_ISSUES_PER_KIND {
            kept.push(issue);
        }
    }
    for (kind, count) in counts {
        if count > MAX_ISSUES_PER_KIND {
            kept.push(CheckIssue {
                kind,
                message: format!(
                    "{} more {kind} issue(s) not listed",
                    count - MAX_ISSUES_PER_KIND
                ),
                subject: None,
            });
        }
    }
    report.issues = kept;
}

fn root_size(element: &quick_xml::events::BytesStart<'_>) -> (f64, f64) {
    if let Some(view_box) = attribute(element, b"viewBox") {
        let values: Vec<f64> = view_box
            .split([' ', ','])
            .filter_map(|value| value.parse().ok())
            .collect();
        if values.len() == 4 && values[2] > 0.0 && values[3] > 0.0 {
            return (values[2], values[3]);
        }
    }
    let length = |name: &[u8]| {
        attribute(element, name)
            .filter(|value| !value.ends_with('%'))
            .and_then(|value| {
                value
                    .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                    .parse::<f64>()
                    .ok()
            })
            .unwrap_or(0.0)
    };
    (length(b"width"), length(b"height"))
}

fn number(element: &quick_xml::events::BytesStart<'_>, name: &[u8]) -> f64 {
    attribute(element, name)
        .and_then(|value| {
            value
                .trim()
                .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                .parse()
                .ok()
        })
        .unwrap_or(0.0)
}

fn shape_bounds(
    name: &[u8],
    element: &quick_xml::events::BytesStart<'_>,
    transform: Transform2D,
) -> Option<Bounds> {
    let mut bounds = Bounds::empty();
    let mut add = |x: f64, y: f64| bounds.add(transform.apply(Point2D::new(x, y)));
    match name {
        b"rect" | b"image" | b"use" => {
            let (x, y) = (number(element, b"x"), number(element, b"y"));
            let (w, h) = (number(element, b"width"), number(element, b"height"));
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            add(x, y);
            add(x + w, y);
            add(x, y + h);
            add(x + w, y + h);
        }
        b"circle" | b"ellipse" => {
            let (cx, cy) = (number(element, b"cx"), number(element, b"cy"));
            let (rx, ry) = if name == b"circle" {
                let r = number(element, b"r");
                (r, r)
            } else {
                (number(element, b"rx"), number(element, b"ry"))
            };
            add(cx - rx, cy - ry);
            add(cx + rx, cy - ry);
            add(cx - rx, cy + ry);
            add(cx + rx, cy + ry);
        }
        b"line" => {
            add(number(element, b"x1"), number(element, b"y1"));
            add(number(element, b"x2"), number(element, b"y2"));
        }
        b"polygon" | b"polyline" => {
            let values: Vec<f64> = attribute(element, b"points")?
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter_map(|value| value.parse().ok())
                .collect();
            for pair in values.chunks_exact(2) {
                add(pair[0], pair[1]);
            }
        }
        b"path" => {
            let d = attribute(element, b"d")?;
            if d.len() > 1_000_000 {
                return None;
            }
            for (points, _) in decompose_svg_path(&d) {
                for point in points {
                    add(point.x, point.y);
                }
            }
        }
        _ => return None,
    }
    Some(bounds)
}

#[cfg(test)]
mod tests {
    #[test]
    fn edits_are_matched_by_id() {
        let before = r#"<svg xmlns="http://www.w3.org/2000/svg"><g id="kite"><path id="sail" d="M0 0L5 5Z" fill="red"/><path id="tail" d="M5 5L9 9"/></g><text id="title">Kite</text><rect id="sky" width="9" height="9"/></svg>"#;
        let after = r#"<svg xmlns="http://www.w3.org/2000/svg"><g id="kite"><path id="sail" fill="blue" d="M0 0L5 5Z"/><path id="tail" d="M5 5L9 9"/><circle id="sun" r="1"/></g><text id="title">Kite flying</text></svg>"#;
        let report = compare_edits(before, after);
        assert_eq!(report.added, ["sun"]);
        assert_eq!(report.removed, ["sky"]);
        assert_eq!(
            report.changed,
            [
                ("sail".to_string(), vec!["fill".to_string()]),
                ("title".to_string(), vec!["text".to_string()]),
            ]
        );
        assert_eq!(report.unchanged, 2);
    }

    #[test]
    fn named_children_remain_separate_and_markup_formatting_is_ignored() {
        let before = r#"<svg><g id="art"><g><path id="line" d="M1 2"/><rect x="8" y="9"/></g><text><tspan>雨</tspan></text></g></svg>"#;
        let after = r#"<svg><g id="art"><g>
            <path id="line" d="M3 4"/>
            <rect y="9" x="8"></rect>
        </g><text><tspan>雨</tspan></text></g></svg>"#;
        assert_eq!(
            compare_edits(before, after).changed,
            [("line".to_string(), vec!["d".to_string()])]
        );
        let text_edit = before.replace("雨", "晴れ");
        assert_eq!(
            compare_edits(before, &text_edit).changed,
            [("art".to_string(), vec!["unnamed-descendants".to_string()])]
        );
    }

    use super::*;

    fn kinds(svg: &str) -> Vec<&'static str> {
        check_svg(svg.as_bytes())
            .issues
            .into_iter()
            .map(|issue| issue.kind)
            .collect()
    }

    #[test]
    fn a_tidy_diagram_passes() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 100">
            <rect x="10" y="10" width="120" height="40" fill="#DBEAFE"/>
            <text x="20" y="35" font-size="12">Validate order</text>
            <path d="M130 30H170" stroke="#333"/>
            <rect x="170" y="10" width="120" height="40" fill="#DBEAFE"/>
            <text x="230" y="35" font-size="12" text-anchor="middle">Ship</text>
        </svg>"##;
        let report = check_svg(svg.as_bytes());
        assert!(report.ok(), "{:?}", report.issues);
        assert_eq!(report.text_lines, 2);
        assert_eq!((report.width, report.height), (300.0, 100.0));
    }

    #[test]
    fn finds_what_models_get_wrong() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100">
            <rect x="10" y="10" width="60" height="30" fill="#eee"/>
            <text x="15" y="30" font-size="12">A label far too long for its box</text>
            <text x="20" y="80" font-size="12">Overlap one</text>
            <text x="22" y="81" font-size="12">Overlap two</text>
            <rect id="lost" x="400" y="10" width="20" height="20" fill="red"/>
            <text x="150" y="95" font-size="12">Off the edge</text>
        </svg>"##;
        let found = kinds(svg);
        for kind in [
            "text-overflow",
            "text-overlap",
            "outside-page",
            "text-outside-page",
        ] {
            assert!(found.contains(&kind), "{kind} missing from {found:?}");
        }
    }

    #[test]
    fn unsafe_content_and_bad_markup() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" onload="x()">
            <script>alert(1)</script><image href="https://example.com/a.png" width="5" height="5"/>
        </svg>"#;
        let found = kinds(svg);
        assert!(found.contains(&"active-content"));
        assert!(found.contains(&"external-reference"));
        assert!(kinds("<svg><g></svg>").contains(&"malformed"));
        assert_eq!(kinds("<html/>"), ["malformed"]);
        assert!(kinds(r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#).contains(&"no-size"));
    }

    #[test]
    fn many_issues_are_summarised() {
        let mut svg =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">"#);
        for _ in 0..30 {
            svg.push_str(r#"<rect x="50" y="50" width="1" height="1"/>"#);
        }
        svg.push_str("</svg>");
        let report = check_svg(svg.as_bytes());
        assert_eq!(report.issues.len(), MAX_ISSUES_PER_KIND + 1);
        assert!(report.issues.last().unwrap().message.starts_with("10 more"));
    }
}
