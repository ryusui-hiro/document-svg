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
//! take turns at one spot are not reported as drawn on top of each other
//! when the times their own texts are shown do not meet.

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::Serialize;

use crate::layers::{Layers, inspect};
use crate::prompt::{attribute, estimate_width, positioned_text_lines};
use crate::svg::geometry::{Point2D, Transform2D, parse_transform, parse_view_box};
use crate::svg::reader::decompose_svg_path;

mod timing;
mod tree;

/// One problem found in an SVG.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct CheckIssue {
    /// `malformed`, `no-size`, `active-content`, `external-reference`,
    /// `embedded-image`, `embedded-media`, `outside-page`, `text-outside-page`, `text-overflow`, `text-overlap`,
    /// `broken-reference`, `audio-code`, `caption-audio`,
    /// `animation-transform`, `animation-origin` or `animation-conflict`.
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

/// Below this loudness, in dBFS, the decoded sound under a caption counts as
/// silence.
const SILENT_DB: f64 = -45.0;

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
    // The top left corner of the page: the view box's min-x and min-y.
    let mut origin = (0.0, 0.0);
    // Every element, to look up what a <use> refers to.
    let elements = tree::Tree::read(&text);
    let hidden = elements.hidden();
    // Uses that draw nothing because of what they refer to.
    let mut broken: Vec<(usize, tree::Broken)> = Vec::new();
    let mut instances: Option<tree::Instances> = None;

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
            Event::Eof => {
                if !stack.is_empty() {
                    report.issues.push(CheckIssue {
                        kind: "malformed",
                        message: format!(
                            "the file ends with {} element(s) still open: it was cut off, or a closing tag is missing",
                            stack.len()
                        ),
                        subject: None,
                    });
                }
                break;
            }
            _ => continue,
        };
        let name = element.local_name().as_ref().to_vec();
        // The element's number in document order, as the tree counts it.
        let index = report.elements;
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
            let (width, height) = if let Some([x, y, width, height]) =
                attribute(&element, b"viewBox")
                    .as_deref()
                    .and_then(parse_view_box)
            {
                origin = (x, y);
                (width, height)
            } else {
                root_size(&element)
            };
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

        let id = attribute(&element, b"id");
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
        // A part display hides is not drawn, so its place is not checked.
        if hidden.effective.get(index).copied().unwrap_or(false) {
            continue;
        }

        if name == b"use" {
            let page = (report.width, report.height);
            let instances =
                instances.get_or_insert_with(|| tree::Instances::new(&elements, &hidden.own, page));
            match instances.of_use(index, transform) {
                // A use whose size is only partly known is not called off
                // the page from the part that is.
                Ok(extent) if !extent.partial && !extent.bounds.is_empty() => {
                    let page = Bounds {
                        left: origin.0,
                        top: origin.1,
                        right: origin.0 + report.width,
                        bottom: origin.1 + report.height,
                    };
                    if report.width > 0.0 && extent.bounds.intersection(&page).is_empty() {
                        shapes.push((id.clone(), extent.bounds));
                    }
                }
                Ok(_) => {}
                Err(problem) => broken.push((index, problem)),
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
                left: origin.0,
                top: origin.1,
                right: origin.0 + report.width,
                bottom: origin.1 + report.height,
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

    if let Some(instances) = instances {
        broken.extend(instances.nested);
    }
    report_broken_references(&mut report, &elements, broken);

    for mut issue in scan_content(&text, 0) {
        if issue.message.starts_with("<script>") && report.layers.has_audio() {
            issue.message.push_str(
                "; here it is likely the decoder that plays the audio windows, so open the file \
                 on its own or in a sandboxed frame rather than inline (docsvg media decodes it without running it)",
            );
        }
        push_issue(&mut report, issue.kind, issue.message, issue.subject);
    }
    for id in duplicate_ids(&text) {
        push_issue(
            &mut report,
            "duplicate-id",
            format!(
                "the id {id} is used by more than one element, so url(#{id}), href and edits by id reach only one of them"
            ),
            Some(id),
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
    // Captions are held against the decoded sound when it decodes, and
    // against where audio windows start when it does not.
    let decoded = if report.layers.has_audio() && !report.layers.captions.is_empty() {
        let options = crate::codeaudio::DecodeOptions {
            background: false,
            limit_peaks: false,
        };
        match crate::codeaudio::decode(&text, options) {
            Ok(decoded) => Some(decoded),
            Err(
                error @ (crate::codeaudio::DecodeError::Format(_)
                | crate::codeaudio::DecodeError::TooLarge(_)),
            ) => {
                push_issue(
                    &mut report,
                    "audio-code",
                    format!("the audio cannot be decoded: {error}"),
                    None,
                );
                None
            }
            Err(_) => None,
        }
    } else {
        None
    };
    let silent: Vec<_> = match &decoded {
        Some(decoded) => report
            .layers
            .captions
            .iter()
            .filter(|caption| {
                let heard = decoded.sounding(SILENT_DB, 0.15);
                !heard
                    .iter()
                    .any(|(start, end)| *start < caption.end && *end > caption.start - 0.1)
            })
            .map(|caption| {
                (
                    format!(
                        "the caption shown {:.1}-{:.1} s has no sound above {SILENT_DB} dBFS in the decoded audio: if it is dialogue, its sound is missing or out of step",
                        caption.start, caption.end
                    ),
                    caption.text.clone(),
                )
            })
            .collect(),
        None => report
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
            .collect(),
    };
    for (message, text) in silent {
        push_issue(&mut report, "caption-audio", message, Some(text));
    }

    let mut positioned = positioned_text_lines(&text, 2).unwrap_or_default();
    report.text_lines = positioned.len();
    // Text display hides is neither drawn on anything nor off the page.
    positioned.retain(|entry| {
        !hidden
            .effective
            .get(entry.element)
            .copied()
            .unwrap_or(false)
    });
    let lines: Vec<_> = positioned.iter().map(|entry| &entry.line).collect();
    let boxes: Vec<Bounds> = lines
        .iter()
        .map(|line| Bounds {
            left: line.x,
            top: line.y - line.size * 0.8,
            right: line.x + estimate_width(&line.text, line.size),
            bottom: line.y + line.size * 0.2,
        })
        .collect();
    for (entry, bounds) in positioned.iter().zip(&boxes) {
        let line = &entry.line;
        if page_width > 0.0
            && entry.page_corners.iter().any(|corner| {
                corner.x < origin.0 - 0.5
                    || corner.y < origin.1 - 0.5
                    || corner.x > origin.0 + page_width + 0.5
                    || corner.y > origin.1 + page_height + 0.5
            })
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
    // In a file that moves, two lines are on top of each other only if their
    // own texts are shown at the same time: captions take turns. Times are
    // read once, and only when some lines overlap.
    let moves = report.layers.has_motion();
    let mut showing: Option<Option<timing::Showing>> = None;
    // Sweep from left to right, so only boxes that share some width are
    // compared.
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|a, b| boxes[*a].left.total_cmp(&boxes[*b].left));
    let mut pairs = Vec::new();
    for (position, &a) in order.iter().enumerate() {
        for &b in &order[position + 1..] {
            if boxes[b].left > boxes[a].right {
                break;
            }
            pairs.push((a.min(b), a.max(b)));
        }
        if pairs.len() > 200_000 {
            break;
        }
    }
    pairs.sort_unstable();
    for (first, second) in pairs {
        {
            let overlap = boxes[first].intersection(&boxes[second]).area();
            let smaller = boxes[first].area().min(boxes[second].area());
            if smaller > 0.0 && overlap / smaller > 0.3 {
                if moves
                    && showing
                        .get_or_insert_with(|| timing::Showing::read(&text, report.elements))
                        .as_mut()
                        .is_some_and(|showing| {
                            showing.apart(positioned[first].text, positioned[second].text)
                        })
                {
                    continue;
                }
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
    /// Ids whose element, attributes, own text or parts without an id
    /// changed, with what changed: attribute names, `text`, `element` or
    /// `content`. Changes outside every element with an id are charged to
    /// `(document)`.
    pub changed: Vec<(String, Vec<String>)>,
    /// Elements with an id that are exactly as they were.
    pub unchanged: usize,
    /// Ids used by more than one element in the new SVG: only the first is
    /// compared, and links to the id are ambiguous.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub duplicates: Vec<String>,
    /// Why the comparison cannot be trusted: a file that does not parse as
    /// one SVG root, or an id used twice in either file. When set, empty
    /// edit lists are not a pass, and nothing is approved against `allow`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparison_issue: Option<String>,
}

/// The id that stands for everything outside the elements with an id.
pub const DOCUMENT: &str = "(document)";

/// An element with an id: its name, its other attributes, its own text, and
/// the elements without an id inside it, written out.
#[derive(Default)]
struct IdElement {
    element: String,
    attributes: Vec<(String, String)>,
    text: String,
    // Direct text runs paired with offsets into the anonymous markup. This
    // preserves where each run appeared without folding in named children.
    text_runs: Vec<(usize, String)>,
    content: String,
}

fn sorted_attributes(
    element: &quick_xml::events::BytesStart<'_>,
    skip_id: bool,
) -> Vec<(String, String)> {
    let mut attributes: Vec<(String, String)> = element
        .attributes()
        .with_checks(false)
        .flatten()
        .filter(|attr| !skip_id || attr.key.as_ref() != b"id")
        .map(|attr| {
            let raw = String::from_utf8_lossy(&attr.value).into_owned();
            let value = quick_xml::escape::unescape(&raw)
                .map(|v| v.into_owned())
                .unwrap_or(raw);
            (
                String::from_utf8_lossy(attr.key.as_ref()).into_owned(),
                value.trim().to_string(),
            )
        })
        .collect();
    attributes.sort();
    attributes
}

/// Every element with an id, by id, in document order, and the ids used
/// more than once. A file that is not one well-formed SVG root is an error,
/// rather than a comparison of the prefix that happened to parse.
type ElementsById = (Vec<(String, IdElement)>, Vec<String>);

fn elements_by_id(svg: &str) -> std::result::Result<ElementsById, String> {
    let mut reader = Reader::from_str(svg);
    let mut has_root = false;
    let mut found: Vec<(String, IdElement)> = vec![(DOCUMENT.to_string(), IdElement::default())];
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut duplicates = Vec::new();
    // For each open element: the entry its content belongs to, and whether
    // it is that entry's own element.
    let mut open: Vec<(usize, bool, String)> = Vec::new();
    let owner = |open: &Vec<(usize, bool, String)>| open.last().map_or(0, |o| o.0);
    let push_text =
        |found: &mut Vec<(String, IdElement)>, open: &Vec<(usize, bool, String)>, text: &str| {
            let entry = owner(open);
            if open.last().is_some_and(|o| o.1) {
                let element = &mut found[entry].1;
                let offset = element.content.len();
                if let Some((pos, run)) = element.text_runs.last_mut()
                    && *pos == offset
                {
                    run.push_str(text);
                } else {
                    element.text_runs.push((offset, text.to_owned()));
                }
            } else {
                found[entry].1.content.push_str(text.trim());
            }
        };
    loop {
        match reader.read_event() {
            Ok(event @ (Event::Start(_) | Event::Empty(_))) => {
                let (element, empty) = match &event {
                    Event::Start(element) => (element, false),
                    Event::Empty(element) => (element, true),
                    _ => unreachable!(),
                };
                let name = String::from_utf8_lossy(element.local_name().as_ref()).into_owned();
                if open.is_empty() {
                    if has_root || name != "svg" {
                        return Err("expected exactly one SVG root".into());
                    }
                    has_root = true;
                }
                let id = attribute(element, b"id")
                    .map(|id| {
                        quick_xml::escape::unescape(&id)
                            .map(|id| id.into_owned())
                            .unwrap_or(id)
                    })
                    .map(|id| id.trim().to_string())
                    .filter(|id| !id.is_empty());
                match id {
                    Some(id) if !index.contains_key(&id) => {
                        found.push((
                            id.clone(),
                            IdElement {
                                element: name.clone(),
                                attributes: sorted_attributes(element, true),
                                ..IdElement::default()
                            },
                        ));
                        index.insert(id, found.len() - 1);
                        if !empty {
                            open.push((found.len() - 1, true, name));
                        }
                    }
                    other => {
                        if let Some(id) = other
                            && !duplicates.contains(&id)
                        {
                            duplicates.push(id);
                        }
                        let entry = owner(&open);
                        let attributes = sorted_attributes(element, false)
                            .into_iter()
                            .map(|(k, v)| format!(" {k}={v:?}"))
                            .collect::<String>();
                        found[entry]
                            .1
                            .content
                            .push_str(&format!("<{name}{attributes}>"));
                        if empty {
                            found[entry].1.content.push_str(&format!("</{name}>"));
                        } else {
                            open.push((entry, false, name));
                        }
                    }
                }
            }
            Ok(Event::Text(text)) => {
                let raw = String::from_utf8_lossy(&text).into_owned();
                if open.is_empty() && !raw.trim().is_empty() {
                    return Err("non-whitespace text outside the SVG root".into());
                }
                push_text(&mut found, &open, &raw);
            }
            Ok(Event::GeneralRef(name)) => {
                let raw = format!("&{};", String::from_utf8_lossy(&name));
                let resolved = quick_xml::escape::unescape(&raw)
                    .map(|v| v.into_owned())
                    .unwrap_or(raw);
                push_text(&mut found, &open, &resolved);
            }
            Ok(Event::CData(text)) => {
                let raw = String::from_utf8_lossy(&text).into_owned();
                push_text(&mut found, &open, &raw);
            }
            Ok(Event::End(_)) => match open.pop() {
                Some((entry, false, name)) => {
                    found[entry].1.content.push_str(&format!("</{name}>"));
                }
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
    for (_, entry) in &mut found {
        let normalize = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let direct_text: String = entry
            .text_runs
            .iter()
            .map(|(_, text)| text.as_str())
            .collect();
        entry.text = normalize(&direct_text);
        entry.text_runs.retain_mut(|(_, run)| {
            *run = normalize(run);
            !run.is_empty()
        });
    }
    Ok((found, duplicates))
}

/// What changed between `before` and `after`, matched by id. A change to an
/// element without an id is charged to the nearest element around it that
/// has one, or to [`DOCUMENT`]: name the parts a model may change, as
/// Chat2SVG (arXiv:2411.16602) has a model name the ids it edited, so that
/// everything else can be held to "unchanged".
///
/// This is a source comparison, not a rendered guarantee: inherited
/// resources and the paint order of named siblings can still change the
/// picture. A file that does not parse leaves the comparison undone, and an
/// id used twice in either file leaves it ambiguous; both are reported in
/// [`EditReport::comparison_issue`].
pub fn compare_edits(before: &str, after: &str) -> EditReport {
    let parsed = (
        elements_by_id(before).map_err(|error| format!("Before SVG: {error}")),
        elements_by_id(after).map_err(|error| format!("After SVG: {error}")),
    );
    let ((old, old_duplicates), (new, duplicates)) = match parsed {
        (Ok(old), Ok(new)) => (old, new),
        (Err(error), _) | (_, Err(error)) => {
            return EditReport {
                comparison_issue: Some(error),
                ..EditReport::default()
            };
        }
    };
    let comparison_issue = old_duplicates
        .first()
        .map(|id| format!("Before SVG: duplicate ID {id:?}"))
        .or_else(|| {
            duplicates
                .first()
                .map(|id| format!("After SVG: duplicate ID {id:?}"))
        });
    let old_index: std::collections::HashMap<&str, &IdElement> =
        old.iter().map(|(id, e)| (id.as_str(), e)).collect();
    let new_ids: std::collections::HashSet<&str> = new.iter().map(|(id, _)| id.as_str()).collect();
    let mut report = EditReport {
        duplicates,
        comparison_issue,
        ..EditReport::default()
    };
    for (id, element) in &new {
        let Some(previous) = old_index.get(id.as_str()) else {
            report.added.push(id.clone());
            continue;
        };
        let mut what = Vec::new();
        if previous.element != element.element {
            what.push("element".to_string());
        }
        let mut names: Vec<&String> = element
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
            if value(&element.attributes) != value(&previous.attributes) {
                what.push(name.clone());
            }
        }
        if previous.text != element.text {
            what.push("text".to_string());
        }
        if previous.content != element.content
            || (previous.text == element.text && previous.text_runs != element.text_runs)
        {
            what.push("content".to_string());
        }
        if what.is_empty() {
            if id != DOCUMENT {
                report.unchanged += 1;
            }
        } else {
            report.changed.push((id.clone(), what));
        }
    }
    for (id, _) in &old {
        if !new_ids.contains(id.as_str()) {
            report.removed.push(id.clone());
        }
    }
    report
}

/// A `<use>` that names an id not in the file, or that leads back to
/// itself, draws nothing.
fn report_broken_references(
    report: &mut CheckReport,
    elements: &tree::Tree,
    mut broken: Vec<(usize, tree::Broken)>,
) {
    // A use inside others may be reached more than once.
    broken.sort_by_key(|(index, _)| *index);
    broken.dedup_by_key(|(index, _)| *index);
    for (index, problem) in broken {
        let (href, why) = match problem {
            tree::Broken::Missing(href) => (href, "is not in the file"),
            tree::Broken::Circular(href) => (href, "leads back to itself"),
        };
        let message = format!("a <use> refers to {href}, which {why}, so it draws nothing");
        let subject = attribute(&elements.nodes[index].element, b"id").or(Some(href));
        push_issue(report, "broken-reference", message, subject);
    }
}

/// A rectangle on the page in the root's user units (its `viewBox`), the
/// units [`outline`] and [`CheckReport`] measure the page in.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct PageRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl PageRect {
    /// A rectangle with finite numbers and a width and height above 0.
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> std::result::Result<Self, String> {
        let rect = PageRect {
            x,
            y,
            width,
            height,
        };
        match rect.problem() {
            Some(problem) => Err(problem.to_string()),
            None => Ok(rect),
        }
    }

    fn problem(&self) -> Option<&'static str> {
        if ![self.x, self.y, self.width, self.height]
            .iter()
            .all(|value| value.is_finite())
        {
            Some("its numbers must be finite")
        } else if self.width <= 0.0 || self.height <= 0.0 {
            Some("its width and height must be above 0")
        } else {
            None
        }
    }
}

impl std::str::FromStr for PageRect {
    type Err = String;

    /// `x,y,width,height`, such as `40,20,120,90`.
    fn from_str(text: &str) -> std::result::Result<Self, String> {
        let numbers = text
            .split(',')
            .map(|part| part.trim().parse::<f64>())
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| format!("{text:?} is not x,y,width,height"))?;
        let [x, y, width, height] = numbers[..] else {
            return Err(format!("{text:?} is not x,y,width,height"));
        };
        PageRect::new(x, y, width, height).map_err(|problem| format!("{text:?}: {problem}"))
    }
}

/// Most approved regions one protected check takes.
pub const MAX_APPROVED_REGIONS: usize = 64;

/// What [`compare_protected`] is told: where the edit was meant to land.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProtectOptions {
    /// The regions the edit may change, on the page. Everything else is
    /// protected. None protects the whole page.
    pub approved: Vec<PageRect>,
    /// How far, from 0 to 255, a pixel's red, green, blue or opacity
    /// (premultiplied) may move before it counts as changed. 0 by default:
    /// both pictures come from the same renderer at the same size, so an
    /// unchanged pixel is drawn identically.
    pub tolerance: u8,
}

/// The pixels that differ between two drawings in one part of the page.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PixelChange {
    /// Pixels in this part of the page.
    pub pixels: u64,
    /// Of those, the ones that differ by more than the tolerance.
    pub changed_pixels: u64,
    /// The box around the changed pixels, on the page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damage: Option<PageRect>,
    /// The same box in pixels of the drawing: left, top, width, height.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damage_pixels: Option<[u32; 4]>,
}

/// Whether the pixels outside the approved regions were kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Preservation {
    /// Both were drawn and no protected pixel moved past the tolerance.
    Preserved,
    /// Protected pixels changed.
    Changed,
    /// The check could not be made; this is never a pass.
    Unverified,
}

/// What [`compare_protected`] found.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProtectedReport {
    pub status: Preservation,
    /// Why the check could not be made, when `status` is `unverified`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unverified: Option<String>,
    pub approved: Vec<PageRect>,
    pub tolerance: u8,
    /// The page both were drawn as, in user units, and the drawing's size
    /// in pixels. Absent when nothing was drawn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PageRect>,
    pub width: u32,
    pub height: u32,
    /// Outside the approved regions: what had to stay as it was. Absent when
    /// unverified, so an empty count is never read as a pass.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preservation: Option<PixelChange>,
    /// Inside the approved regions: the change that was asked for, as
    /// feedback, separate from the verdict.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_change: Option<PixelChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl ProtectedReport {
    fn unverified(options: &ProtectOptions, reason: String) -> Self {
        Self {
            status: Preservation::Unverified,
            unverified: Some(reason),
            approved: options.approved.clone(),
            tolerance: options.tolerance,
            page: None,
            width: 0,
            height: 0,
            preservation: None,
            requested_change: None,
            notes: Vec::new(),
        }
    }
}

/// The root's `width`, `height`, `viewBox` and `preserveAspectRatio`, which
/// together fix the page and its coordinates, as written.
fn page_attributes(svg: &str) -> Option<Vec<(&'static str, String)>> {
    let mut reader = Reader::from_str(svg);
    loop {
        match reader.read_event() {
            Ok(Event::Start(element) | Event::Empty(element)) => {
                return Some(
                    ["width", "height", "viewBox", "preserveAspectRatio"]
                        .into_iter()
                        .map(|name| {
                            let value = attribute(&element, name.as_bytes())
                                .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
                                .unwrap_or_default();
                            (name, value)
                        })
                        .collect(),
                );
            }
            Ok(Event::Eof) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

/// Draw `before` and `after` with the renderer PNG output uses, at the same
/// page size and scale, and count the pixels that changed outside the
/// approved regions (preservation) and inside them (the requested change).
///
/// A source comparison such as [`compare_edits`] cannot see a shared style,
/// an inherited definition or a change of paint order alter protected
/// pixels; this can. It checks still SVG only: an SVG that moves, plays
/// sound or has a script, two pages of different size or coordinates, a
/// drawing that fails and an approved region that is not a rectangle all
/// leave the check [`Preservation::Unverified`]. A pixel any approved region
/// touches counts as approved, so the anti-aliased edge of a requested change
/// is not charged to the protected part.
pub fn compare_protected(before: &str, after: &str, options: &ProtectOptions) -> ProtectedReport {
    let unverified = |reason: String| ProtectedReport::unverified(options, reason);
    if options.approved.len() > MAX_APPROVED_REGIONS {
        return unverified(format!(
            "at most {MAX_APPROVED_REGIONS} approved regions are checked; {} were given",
            options.approved.len()
        ));
    }
    if let Some((index, problem)) = options
        .approved
        .iter()
        .enumerate()
        .find_map(|(index, rect)| rect.problem().map(|problem| (index, problem)))
    {
        return unverified(format!(
            "approved region {} is invalid: {problem}",
            index + 1
        ));
    }
    for (name, svg) in [("before", before), ("after", after)] {
        let layers = inspect(svg).0;
        if layers.is_media() || layers.scripts > 0 {
            let what = if layers.is_media() {
                layers.summary()
            } else {
                format!("{} script(s)", layers.scripts)
            };
            return unverified(format!(
                "the {name} SVG is not still ({what}); only still SVG is drawn and compared"
            ));
        }
    }
    let (Some(old_page), Some(new_page)) = (page_attributes(before), page_attributes(after)) else {
        return unverified("one of the SVGs has no root element".into());
    };
    if old_page != new_page {
        let differences = old_page
            .iter()
            .zip(&new_page)
            .filter(|(old, new)| old != new)
            .map(|((name, old), (_, new))| format!("{name} {old:?} became {new:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        return unverified(format!(
            "the page size or coordinates differ: {differences}"
        ));
    }
    let old = match crate::reverse::draw_page_for_comparison(before.as_bytes()) {
        Ok(page) => page,
        Err(error) => return unverified(format!("the before SVG could not be drawn: {error}")),
    };
    let new = match crate::reverse::draw_page_for_comparison(after.as_bytes()) {
        Ok(page) => page,
        Err(error) => return unverified(format!("the after SVG could not be drawn: {error}")),
    };
    if (old.width, old.height, old.scale, old.offset)
        != (new.width, new.height, new.scale, new.offset)
    {
        return unverified(format!(
            "the two drawings are not the same size: {} x {} and {} x {} pixels",
            old.width, old.height, new.width, new.height
        ));
    }
    let (width, height) = (new.width, new.height);
    let ((scale_x, scale_y), (offset_x, offset_y)) = (new.scale, new.offset);
    let to_page = |left: f64, top: f64, right: f64, bottom: f64| PageRect {
        x: (left - offset_x) / scale_x,
        y: (top - offset_y) / scale_y,
        width: (right - left) / scale_x,
        height: (bottom - top) / scale_y,
    };
    // Approved regions as pixel spans, widened to every pixel they touch.
    let spans: Vec<[u32; 4]> = options
        .approved
        .iter()
        .map(|rect| {
            let pixel = |value: f64, scale: f64, offset: f64, limit: u32, round: fn(f64) -> f64| {
                round(value * scale + offset).clamp(0.0, f64::from(limit)) as u32
            };
            [
                pixel(rect.x, scale_x, offset_x, width, f64::floor),
                pixel(rect.y, scale_y, offset_y, height, f64::floor),
                pixel(rect.x + rect.width, scale_x, offset_x, width, f64::ceil),
                pixel(rect.y + rect.height, scale_y, offset_y, height, f64::ceil),
            ]
        })
        .collect();
    #[derive(Default)]
    struct Tally {
        pixels: u64,
        changed: u64,
        bounds: Option<[u32; 4]>,
    }
    let (mut outside, mut inside) = (Tally::default(), Tally::default());
    let tolerance = options.tolerance;
    for y in 0..height {
        for x in 0..width {
            let approved = spans.iter().any(|[left, top, right, bottom]| {
                x >= *left && x < *right && y >= *top && y < *bottom
            });
            let tally = if approved { &mut inside } else { &mut outside };
            tally.pixels += 1;
            let at = (y as usize * width as usize + x as usize) * 4;
            let differs = old.pixels[at..at + 4]
                .iter()
                .zip(&new.pixels[at..at + 4])
                .any(|(a, b)| a.abs_diff(*b) > tolerance);
            if differs {
                tally.changed += 1;
                tally.bounds = Some(match tally.bounds {
                    None => [x, y, x + 1, y + 1],
                    Some([left, top, right, bottom]) => {
                        [left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)]
                    }
                });
            }
        }
    }
    let change = |tally: &Tally| PixelChange {
        pixels: tally.pixels,
        changed_pixels: tally.changed,
        damage: tally.bounds.map(|[left, top, right, bottom]| {
            to_page(
                f64::from(left),
                f64::from(top),
                f64::from(right),
                f64::from(bottom),
            )
        }),
        damage_pixels: tally
            .bounds
            .map(|[left, top, right, bottom]| [left, top, right - left, bottom - top]),
    };
    let mut report = ProtectedReport {
        status: if outside.changed == 0 {
            Preservation::Preserved
        } else {
            Preservation::Changed
        },
        unverified: None,
        approved: options.approved.clone(),
        tolerance,
        page: Some(to_page(0.0, 0.0, f64::from(width), f64::from(height))),
        width,
        height,
        preservation: Some(change(&outside)),
        requested_change: Some(change(&inside)),
        notes: Vec::new(),
    };
    if outside.pixels == 0 {
        report.status = Preservation::Unverified;
        report.unverified =
            Some("the approved regions cover the whole page, so nothing is protected".into());
        report.preservation = None;
    }
    if !options.approved.is_empty() && inside.pixels == 0 {
        report
            .notes
            .push("no approved region overlaps the page".into());
    } else if !options.approved.is_empty() && inside.changed == 0 {
        report.notes.push(
            "nothing changed inside the approved regions: the requested change was not drawn"
                .into(),
        );
    }
    if options.approved.is_empty() {
        report
            .notes
            .push("no region was approved: the whole page is protected".into());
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
        b"rect" | b"image" => {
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

/// Largest embedded image, decoded, before it is reported.
const MAX_EMBEDDED_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// Widest or tallest embedded raster image before it is reported.
const MAX_EMBEDDED_IMAGE_SIDE: u32 = 16_384;

/// Attributes that may hold `url(...)` paint or resource references.
const URL_ATTRIBUTES: &[&str] = &[
    "fill",
    "stroke",
    "filter",
    "mask",
    "clip-path",
    "marker-start",
    "marker-mid",
    "marker-end",
    "cursor",
    "style",
];

/// Unsafe and embedded content anywhere in `svg`: what runs code, what loads
/// something from outside the file, and pictures, video and sound carried in
/// it. `depth` counts SVG files nested as data URIs.
/// Ids given to more than one element, in the order they repeat.
fn duplicate_ids(svg: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut repeated = Vec::new();
    let mut reader = Reader::from_str(svg);
    loop {
        let element = match reader.read_event() {
            Ok(Event::Start(element) | Event::Empty(element)) => element,
            Ok(Event::Eof) | Err(_) => break,
            _ => continue,
        };
        for attribute in element.attributes().flatten() {
            if attribute.key.as_ref() == b"id" {
                let id = String::from_utf8_lossy(&attribute.value).trim().to_string();
                if !id.is_empty() && !seen.insert(id.clone()) && !repeated.contains(&id) {
                    repeated.push(id);
                }
            }
        }
    }
    repeated
}

fn scan_content(svg: &str, depth: usize) -> Vec<CheckIssue> {
    let mut issues = Vec::new();
    let mut found = |kind: &'static str, message: String, subject: Option<String>| {
        let issue = CheckIssue {
            kind,
            message,
            subject,
        };
        if !issues.contains(&issue) {
            issues.push(issue);
        }
    };
    let mut reader = Reader::from_str(svg);
    let mut in_style = false;
    let mut in_foreign = 0usize;
    loop {
        let (element, start) = match reader.read_event() {
            Ok(Event::Start(element)) => (element.into_owned(), true),
            Ok(Event::Empty(element)) => (element.into_owned(), false),
            Ok(Event::End(end)) => {
                if end.local_name().as_ref() == b"style" {
                    in_style = false;
                }
                if end.local_name().as_ref() == b"foreignObject" {
                    in_foreign = in_foreign.saturating_sub(1);
                }
                continue;
            }
            Ok(Event::DocType(doctype)) => {
                let text = String::from_utf8_lossy(&doctype);
                if text.contains('[') || text.contains("ENTITY") {
                    found(
                        "active-content",
                        "the DOCTYPE declares entities, which can expand into markup or read files when the SVG is parsed".into(),
                        None,
                    );
                }
                continue;
            }
            Ok(Event::PI(pi)) => {
                let text = String::from_utf8_lossy(&pi).into_owned();
                if text.trim_start().starts_with("xml-stylesheet") {
                    found(
                        "external-reference",
                        format!(
                            "<?{}?> loads a style sheet from outside the file",
                            text.trim()
                        ),
                        None,
                    );
                }
                continue;
            }
            Ok(Event::Text(text)) if in_style => {
                css_references(&String::from_utf8_lossy(&text), None, &mut found);
                continue;
            }
            Ok(Event::CData(text)) if in_style => {
                css_references(&String::from_utf8_lossy(&text), None, &mut found);
                continue;
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => continue,
        };
        let name = String::from_utf8_lossy(element.local_name().as_ref()).into_owned();
        let id = attribute(&element, b"id");
        if name == "style" && start {
            in_style = true;
        }
        if name == "foreignObject" && start {
            in_foreign += 1;
        }
        match name.as_str() {
            "script" | "foreignObject" | "iframe" | "object" | "embed" | "handler" => {
                found(
                    "active-content",
                    format!("<{name}> can run code or load a page when the SVG is opened inline"),
                    id.clone(),
                );
            }
            _ => {}
        }
        let html_audio = name == "audio"
            && (attribute(&element, b"src").is_some() || in_foreign > 0)
            && attribute(&element, b"profile").is_none();
        if matches!(name.as_str(), "video" | "iframe" | "object" | "embed") || html_audio {
            found(
                "embedded-media",
                format!(
                    "<{name}> plays only where a browser shows the SVG inline as HTML; image viewers, PNG, PDF and Office copies leave it out"
                ),
                id.clone(),
            );
        }
        let attribute_name = attribute(&element, b"attributeName").map(|n| n.trim().to_string());
        for attr in element.attributes().with_checks(false).flatten() {
            let qualified = String::from_utf8_lossy(attr.key.as_ref()).to_ascii_lowercase();
            let key = String::from_utf8_lossy(attr.key.local_name().as_ref()).to_ascii_lowercase();
            let raw = String::from_utf8_lossy(&attr.value).into_owned();
            let value = quick_xml::escape::unescape(&raw)
                .map(|v| v.into_owned())
                .unwrap_or(raw)
                .trim()
                .to_string();
            let lower = value.to_ascii_lowercase();
            if key.starts_with("on") {
                found("active-content", format!("event handler {key}"), id.clone());
                continue;
            }
            if qualified == "xml:base" {
                found(
                    "external-reference",
                    format!("xml:base {value:?} sends relative links elsewhere"),
                    id.clone(),
                );
                continue;
            }
            let animated_link = matches!(key.as_str(), "to" | "from" | "values" | "by")
                && attribute_name
                    .as_deref()
                    .is_some_and(|n| n == "href" || n == "xlink:href");
            if key == "href" || key == "src" || key == "data" || animated_link {
                // Only a values list holds more than one link.
                let targets: Vec<&str> = if key == "values" {
                    value
                        .split(';')
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .collect()
                } else {
                    vec![value.as_str()]
                };
                for target in targets {
                    link_finding(&name, target, id.clone(), depth, &mut found);
                }
                continue;
            }
            if URL_ATTRIBUTES.contains(&key.as_str()) && lower.contains("url(") {
                css_references(&value, id.clone(), &mut found);
            }
        }
    }
    issues
}

/// What a link target in an `href`, `src` or animated link says.
fn link_finding(
    element: &str,
    target: &str,
    id: Option<String>,
    depth: usize,
    found: &mut impl FnMut(&'static str, String, Option<String>),
) {
    let lower = target.to_ascii_lowercase();
    let compact: String = lower.chars().filter(|c| !c.is_whitespace()).collect();
    if target.starts_with('#') {
        return;
    }
    if compact.starts_with("javascript:") || compact.starts_with("vbscript:") {
        found(
            "active-content",
            format!("a link runs code: {:?}", truncate(target, 60)),
            id,
        );
        return;
    }
    if let Some(data) = lower.strip_prefix("data:") {
        if element == "image" || data.starts_with("image/") {
            check_data_image(target, id, depth, found);
        } else {
            found(
                "embedded-media",
                format!(
                    "<{element}> carries a {} data URI",
                    data.split([';', ',']).next().unwrap_or("")
                ),
                id,
            );
        }
        return;
    }
    found(
        "external-reference",
        format!(
            "href to {:?} loads something from outside the file",
            truncate(target, 80)
        ),
        id,
    );
}

/// `@import` and `url(...)` that point outside the file.
fn css_references(
    css: &str,
    id: Option<String>,
    found: &mut impl FnMut(&'static str, String, Option<String>),
) {
    let lower = css.to_ascii_lowercase();
    if lower.contains("@import") {
        found(
            "external-reference",
            "a style sheet @imports another from outside the file".into(),
            id.clone(),
        );
    }
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("url(") {
        rest = &rest[at + 4..];
        let end = rest.find(')').unwrap_or(rest.len());
        let target = rest[..end].trim().trim_matches(|c| c == '"' || c == '\'');
        if !target.starts_with('#') && !target.starts_with("data:") {
            found(
                "external-reference",
                format!(
                    "url({}) loads something from outside the file",
                    truncate(target, 80)
                ),
                id.clone(),
            );
        }
    }
    if lower.contains("expression(") || lower.contains("javascript:") {
        found("active-content", "a style runs script".into(), id);
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_string()
    } else {
        format!("{}…", text.chars().take(limit).collect::<String>())
    }
}

/// An image carried in the file as a data URI: that it decodes, that its
/// bytes are the kind its type says, and that it is not enormous. An SVG
/// carried this way is scanned like the file around it.
fn check_data_image(
    uri: &str,
    id: Option<String>,
    depth: usize,
    found: &mut impl FnMut(&'static str, String, Option<String>),
) {
    use base64::Engine as _;
    let Some((header, payload)) = uri.split_once(',') else {
        found(
            "embedded-image",
            "an image data URI has no comma before its data".into(),
            id,
        );
        return;
    };
    let header = header.to_ascii_lowercase();
    let declared = header
        .trim_start_matches("data:")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    let bytes = if header.ends_with(";base64") {
        let clean: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
        if clean.len() / 4 * 3 > MAX_EMBEDDED_IMAGE_BYTES {
            found(
                "embedded-image",
                format!(
                    "an embedded image is about {} MiB, more than renderers and models handle well",
                    clean.len() / 4 * 3 / (1024 * 1024)
                ),
                id,
            );
            return;
        }
        match base64::engine::general_purpose::STANDARD
            .decode(clean.as_bytes())
            .or_else(|_| {
                base64::engine::general_purpose::STANDARD_NO_PAD
                    .decode(clean.trim_end_matches('=').as_bytes())
            }) {
            Ok(bytes) => bytes,
            Err(_) => {
                found(
                    "embedded-image",
                    format!("an embedded {declared} is not valid base64, so it draws as nothing"),
                    id,
                );
                return;
            }
        }
    } else {
        percent_decode(payload)
    };
    let actual = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).contains("<svg") {
        "image/svg+xml"
    } else {
        ""
    };
    if actual.is_empty() {
        found(
            "embedded-image",
            format!(
                "an embedded {declared} is not a PNG, JPEG, GIF, WebP or SVG image, so it draws as nothing"
            ),
            id,
        );
        return;
    }
    let declared_kind = if declared == "image/jpg" {
        "image/jpeg"
    } else {
        declared.as_str()
    };
    if !declared_kind.is_empty() && declared_kind != actual {
        found(
            "embedded-image",
            format!(
                "an embedded image says it is {declared} but is {actual}; some viewers will not draw it"
            ),
            id.clone(),
        );
    }
    if actual == "image/svg+xml" {
        if depth >= 2 {
            found(
                "embedded-image",
                "SVG images nest more than two deep".into(),
                id,
            );
            return;
        }
        for mut issue in scan_content(&String::from_utf8_lossy(&bytes), depth + 1) {
            issue.message = format!("in an embedded SVG image: {}", issue.message);
            if issue.subject.is_none() {
                issue.subject = id.clone();
            }
            found(issue.kind, issue.message, issue.subject);
        }
        return;
    }
    if let Ok((width, height)) = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|_| ())
        .and_then(|reader| reader.into_dimensions().map_err(|_| ()))
        && (width > MAX_EMBEDDED_IMAGE_SIDE || height > MAX_EMBEDDED_IMAGE_SIDE)
    {
        found(
            "embedded-image",
            format!(
                "an embedded image is {width} × {height} pixels; decoding it takes a great deal of memory"
            ),
            id,
        );
    }
}

fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((high * 16 + low) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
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
            [("art".to_string(), vec!["content".to_string()])]
        );
    }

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

    use super::*;

    #[test]
    fn anonymous_inline_markup_keeps_its_place_in_named_text() {
        let before =
            r#"<svg><text id="caption">上&amp;<tspan fill="blue">下</tspan>左</text></svg>"#;
        let equivalent = r#"<svg><text id="caption"><![CDATA[上]]>&#38;<!-- ignored --><tspan fill = "blue">下</tspan>左</text></svg>"#;
        let moved =
            r#"<svg><text id="caption">上&amp;左<tspan fill="blue">下</tspan></text></svg>"#;
        assert!(compare_edits(before, equivalent).changed.is_empty());
        assert_eq!(
            compare_edits(before, moved).changed,
            vec![("caption".into(), vec!["content".into()])]
        );
    }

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

    /// The issues of `kind` that `svg` gets, as (subject, message).
    fn found(svg: &str, kind: &str) -> Vec<(Option<String>, String)> {
        check_svg(svg.as_bytes())
            .issues
            .into_iter()
            .filter(|issue| issue.kind == kind)
            .map(|issue| (issue.subject, issue.message))
            .collect()
    }

    fn page(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 60 50">{body}</svg>"#)
    }

    #[test]
    fn use_is_placed_where_its_referenced_rect_is_drawn() {
        let tile = r#"<defs><rect id="tile" width="20" height="10"/></defs>"#;
        // The use has no size of its own: the rect it draws gives one.
        let lost = page(&format!(
            r##"{tile}<use id="instance" href="#tile" x="80" y="5"/>"##
        ));
        let outside = found(&lost, "outside-page");
        assert_eq!(outside.len(), 1, "{outside:?}");
        assert_eq!(outside[0].0.as_deref(), Some("instance"));
        assert!(outside[0].1.contains("(80, 5)–(100, 15)"), "{outside:?}");
        let shown = page(&format!(
            r##"{tile}<use id="instance" href="#tile" x="10" y="5"/>"##
        ));
        assert!(check_svg(shown.as_bytes()).ok(), "{:?}", kinds(&shown));
        // xlink:href reads the same.
        let xlink = lost.replace("href=", "xlink:href=").replace(
            "<svg ",
            r#"<svg xmlns:xlink="http://www.w3.org/1999/xlink" "#,
        );
        assert_eq!(found(&xlink, "outside-page").len(), 1);
    }

    #[test]
    fn use_adds_its_offset_to_the_referenced_rect_coordinates() {
        // The rect sits at -90; the use moves it by 100, to 10..30. A use's
        // width and height do not size a rect.
        let svg = page(
            r##"<defs><rect id="tile" x="-90" width="20" height="10"/></defs>
            <use id="instance" href="#tile" x="100" y="5" width="20" height="10"/>"##,
        );
        assert!(check_svg(svg.as_bytes()).ok(), "{:?}", kinds(&svg));
        let gone = svg.replace(r#"x="100""#, r#"x="20""#);
        let outside = found(&gone, "outside-page");
        assert_eq!(outside.len(), 1, "{outside:?}");
        assert!(outside[0].1.contains("(-70, 5)–(-50, 15)"), "{outside:?}");
    }

    #[test]
    fn use_follows_its_own_and_its_ancestors_transforms() {
        let tile = r#"<defs><rect id="tile" width="20" height="10"/></defs>"#;
        // translate(100) on the use moves an otherwise visible tile off.
        let moved = page(&format!(
            r##"{tile}<use id="instance" href="#tile" x="10" y="5" transform="translate(100 0)"/>"##
        ));
        assert_eq!(found(&moved, "outside-page").len(), 1);
        // An ancestor's translate(-100) brings a use at 110 back on.
        let back = page(&format!(
            r##"{tile}<g transform="translate(-100 0)"><use id="instance" href="#tile" x="110" y="5"/></g>"##
        ));
        assert!(check_svg(back.as_bytes()).ok(), "{:?}", kinds(&back));
        // The referenced element's own transform applies inside the use.
        let own = page(
            r##"<defs><rect id="tile" width="20" height="10" transform="translate(200 0)"/></defs>
            <use id="instance" href="#tile" x="10" y="5"/>"##,
        );
        assert_eq!(found(&own, "outside-page").len(), 1);
        // A scale on the ancestor scales the offset as well as the shape.
        let scaled = page(&format!(
            r##"{tile}<g transform="scale(0.5)"><use id="instance" href="#tile" x="80" y="5"/></g>"##
        ));
        assert!(check_svg(scaled.as_bytes()).ok(), "{:?}", kinds(&scaled));
    }

    #[test]
    fn use_of_a_group_is_the_union_of_its_children() {
        let pair = r##"<defs><g id="pair" transform="translate(5 0)">
            <rect width="10" height="10"/><circle cx="40" cy="5" r="5"/></g></defs>"##;
        // The pair spans 5..50; at x 20 its circle still reaches the page.
        let partly = page(&format!(
            r##"{pair}<use id="both" href="#pair" x="20" y="5"/>"##
        ));
        assert!(check_svg(partly.as_bytes()).ok(), "{:?}", kinds(&partly));
        let off = page(&format!(
            r##"{pair}<use id="both" href="#pair" x="60" y="5"/>"##
        ));
        let outside = found(&off, "outside-page");
        assert_eq!(outside.len(), 1, "{outside:?}");
        assert!(outside[0].1.contains("(65, 5)–(110, 15)"), "{outside:?}");
        // A use of a use is followed too.
        let twice = page(&format!(
            r##"{pair}<defs><use id="inner" href="#pair" x="30"/></defs><use id="outer" href="#inner" x="30" y="5"/>"##
        ));
        assert_eq!(found(&twice, "outside-page").len(), 1);
        // A group whose text cannot be measured is not called off the page
        // from its shapes alone.
        let labelled = page(
            r##"<defs><g id="tag"><rect x="100" width="10" height="10"/><text x="-90" y="10">Tag</text></g></defs>
            <use href="#tag" x="0" y="5"/>"##,
        );
        assert!(found(&labelled, "outside-page").is_empty());
    }

    #[test]
    fn use_of_a_symbol_fills_the_viewport_the_use_gives() {
        let symbol = r##"<defs><symbol id="mark" viewBox="0 0 10 10"><rect width="10" height="10"/></symbol></defs>"##;
        // The symbol's 10 × 10 view box fills 100 × 100 from -50: on the page.
        let large = page(&format!(
            r##"{symbol}<use id="big" href="#mark" x="-50" y="-50" width="100" height="100"/>"##
        ));
        assert!(check_svg(large.as_bytes()).ok(), "{:?}", kinds(&large));
        // Placed at 70, its 20 × 20 viewport is past the 60 wide page.
        let off = page(&format!(
            r##"{symbol}<use id="small" href="#mark" x="70" y="5" width="20" height="20"/>"##
        ));
        let outside = found(&off, "outside-page");
        assert_eq!(outside.len(), 1, "{outside:?}");
        assert!(outside[0].1.contains("(70, 5)–(90, 25)"), "{outside:?}");
        // Without a size the viewport is the whole page, and the rect fills it.
        let full = page(&format!(r##"{symbol}<use href="#mark" x="5"/>"##));
        assert!(check_svg(full.as_bytes()).ok(), "{:?}", kinds(&full));
        // Content outside the symbol's view box is clipped away, so nothing
        // is drawn, and nothing lies off the page.
        let clipped = page(
            r##"<defs><symbol id="mark" viewBox="0 0 10 10"><rect x="20" width="10" height="10"/></symbol></defs>
            <use href="#mark" x="55" width="10" height="10"/>"##,
        );
        assert!(found(&clipped, "outside-page").is_empty());
        // preserveAspectRatio="xMaxYMid" with a wide viewport puts the
        // square at the right end: 100..110, off the page.
        let aligned = page(
            r##"<defs><symbol id="mark" viewBox="0 0 10 10" preserveAspectRatio="xMaxYMid"><rect width="10" height="10"/></symbol></defs>
            <use href="#mark" x="0" y="0" width="110" height="10"/>"##,
        );
        let outside = found(&aligned, "outside-page");
        assert_eq!(outside.len(), 1, "{outside:?}");
        assert!(outside[0].1.contains("(100, 0)–(110, 10)"), "{outside:?}");
    }

    #[test]
    fn missing_and_circular_references_are_told_apart() {
        let missing = page(r##"<use id="lost" href="#nowhere" x="10" y="5"/>"##);
        let broken = found(&missing, "broken-reference");
        assert_eq!(broken.len(), 1, "{broken:?}");
        assert_eq!(broken[0].0.as_deref(), Some("lost"));
        assert!(broken[0].1.contains("#nowhere"), "{broken:?}");
        assert!(broken[0].1.contains("not in the file"), "{broken:?}");
        assert!(found(&missing, "outside-page").is_empty());

        // A use inside the group it refers to, and two groups that refer to
        // each other, both loop.
        for svg in [
            page(
                r##"<g id="loop"><rect width="5" height="5"/><use id="again" href="#loop" x="80"/></g>"##,
            ),
            page(
                r##"<defs><g id="a"><use href="#b"/></g><g id="b"><use href="#a"/></g></defs>
                <use id="again" href="#a" x="80"/>"##,
            ),
        ] {
            let broken = found(&svg, "broken-reference");
            assert_eq!(broken.len(), 1, "{broken:?}");
            assert_eq!(broken[0].0.as_deref(), Some("again"));
            assert!(broken[0].1.contains("back to itself"), "{broken:?}");
            assert!(!broken[0].1.contains("not in the file"), "{broken:?}");
            assert!(found(&svg, "outside-page").is_empty(), "{svg}");
        }

        // Another file's shapes are not fetched: the link is reported as
        // external, with no guess at where it draws.
        let external = page(r#"<use href="shapes.svg#tile" x="80"/>"#);
        assert_eq!(kinds(&external), ["external-reference"]);

        // Many uses of one deep chain stay within a work limit.
        let mut chain = String::from(r#"<defs><rect id="u0" width="1" height="1"/>"#);
        for level in 1..40 {
            chain.push_str(&format!(
                r##"<g id="u{level}"><use href="#u{}"/><use href="#u{}" x="1"/></g>"##,
                level - 1,
                level - 1
            ));
        }
        chain.push_str(r##"</defs><use href="#u39" x="80"/>"##);
        assert!(found(&page(&chain), "outside-page").is_empty());
    }

    /// The issue's file: a visible line, and a hidden layer holding a line
    /// at the same spot and a shape off the page. `layer` is the group's
    /// opening tag.
    fn layered(layer: &str) -> String {
        page(&format!(
            r#"<text x="10" y="18" font-family="DejaVu Sans" font-size="8">Stay</text>
            {layer}<text x="10" y="18" font-family="DejaVu Sans" font-size="8">Hidden</text>
            <rect id="shape" x="80" y="30" width="10" height="10"/></g>"#
        ))
    }

    #[test]
    fn a_layer_with_display_none_is_not_drawn_and_not_measured() {
        for hidden in [
            r#"<g display="none">"#,
            r#"<g display=" none ">"#,
            r#"<g style="display: none">"#,
            r#"<g style="fill:red; display:none !important">"#,
            // The inline style wins over a style sheet's normal declaration.
            r#"<style>g { display: inline }</style><g style="display:none">"#,
            // A child cannot show itself inside a hidden parent.
            r#"<g display="none"><g display="inline">"#,
        ] {
            let svg = layered(hidden);
            let svg = if hidden.matches("<g").count() == 2 {
                svg.replace("</g>", "</g></g>")
            } else {
                svg
            };
            assert!(
                check_svg(svg.as_bytes()).ok(),
                "{hidden}: {:?}",
                kinds(&svg)
            );
        }
        // Shown again, the lines overlap and the shape is off the page.
        for shown in [
            "<g>",
            r#"<g display="inline">"#,
            r#"<g display="none" style="display:inline">"#,
        ] {
            let found = kinds(&layered(shown));
            assert!(found.contains(&"text-overlap"), "{shown}: {found:?}");
            assert!(found.contains(&"outside-page"), "{shown}: {found:?}");
        }
    }

    #[test]
    fn display_is_not_decided_against_the_css_cascade() {
        for undecided in [
            // A style sheet may show what the attribute hides: its rules come
            // before presentation attributes.
            r#"<style>g { display: inline }</style><g display="none">"#,
            r#"<style>.layer { display: block }</style><g class="layer" display="none">"#,
            // An !important rule beats the inline style.
            r#"<style>g { display: inline !important }</style><g style="display:none">"#,
        ] {
            let found = kinds(&layered(undecided));
            assert!(found.contains(&"text-overlap"), "{undecided}: {found:?}");
            assert!(found.contains(&"outside-page"), "{undecided}: {found:?}");
        }
        // An animation may show it later, by its parent or by an href.
        let animated =
            layered(r#"<g display="none"><set attributeName="display" to="inline" begin="1s"/>"#);
        let targeted = layered(r#"<g id="later" display="none">"#).replace(
            "</svg>",
            r##"<set href="#later" attributeName="display" to="inline" begin="2s"/></svg>"##,
        );
        for svg in [animated, targeted] {
            let found = kinds(&svg);
            assert!(found.contains(&"outside-page"), "{found:?}");
            // Once shown, the line stays on top of the one that never goes.
            assert!(found.contains(&"text-overlap"), "{found:?}");
        }
    }

    #[test]
    fn hidden_layers_are_still_checked_for_safety_and_markup() {
        let svg = page(
            r##"<g display="none"><script>alert(1)</script>
            <image id="pic" href="https://example.com/a.png" x="80" width="5" height="5"/>
            <rect id="twice" x="90" width="5" height="5"/><rect id="twice" width="5" height="5"/></g>"##,
        );
        let found = kinds(&svg);
        for kind in ["active-content", "external-reference", "duplicate-id"] {
            assert!(found.contains(&kind), "{kind} missing from {found:?}");
        }
        assert!(!found.contains(&"outside-page"), "{found:?}");
        assert!(kinds(&page(r#"<g display="none"><rect></g>"#)).contains(&"malformed"));
    }

    #[test]
    fn hidden_boxes_hold_no_text_and_hidden_text_runs_nowhere() {
        let label = r#"<text x="12" y="25" font-size="6">Long label</text>"#;
        let boxed = |group: &str| {
            page(&format!(
                r#"{group}<rect x="10" y="15" width="12" height="15"/></g>{label}"#
            ))
        };
        assert!(kinds(&boxed("<g>")).contains(&"text-overflow"));
        assert!(check_svg(boxed(r#"<g display="none">"#).as_bytes()).ok());
        let off = |group: &str| {
            page(&format!(
                r#"{group}<text x="50" y="25" font-size="8">Off the edge</text></g>"#
            ))
        };
        assert!(kinds(&off("<g>")).contains(&"text-outside-page"));
        assert!(check_svg(off(r#"<g display="none">"#).as_bytes()).ok());
    }

    #[test]
    fn a_use_of_a_hidden_element_draws_nothing() {
        // The referenced element's own display hides every use of it.
        let own = page(
            r##"<defs><rect id="tile" display="none" width="20" height="10"/></defs>
            <use id="instance" href="#tile" x="80" y="5"/>"##,
        );
        assert!(check_svg(own.as_bytes()).ok(), "{:?}", kinds(&own));
        // A hidden group around the use hides it.
        let around = page(
            r##"<defs><rect id="tile" width="20" height="10"/></defs>
            <g display="none"><use id="instance" href="#tile" x="80" y="5"/></g>"##,
        );
        assert!(check_svg(around.as_bytes()).ok(), "{:?}", kinds(&around));
        // A hidden group around the referenced element does not: the use
        // draws a copy of the element, not of its parent.
        let parent = page(
            r##"<g display="none"><rect id="tile" width="20" height="10"/></g>
            <use id="instance" href="#tile" x="80" y="5"/>"##,
        );
        assert_eq!(found(&parent, "outside-page").len(), 1);
    }

    /// Two captions at one spot, each with the timing markup given, in a
    /// file where a circle moves for ever.
    fn captions(first: &str, second: &str) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512">
            <circle cx="20" cy="30" r="4">
              <animate attributeName="cx" from="20" to="60" dur="1s" repeatCount="indefinite"/>
            </circle>
            <text x="100" y="150">待って{first}</text>
            <text x="100" y="150">行こう{second}</text>
            </svg>"#
        )
    }

    /// Shown only while a `<set>` of opacity runs: the later `<set>` wins
    /// while both run.
    fn during(begin: &str, dur: &str) -> String {
        format!(
            r#"<set attributeName="opacity" to="0" begin="0s" dur="indefinite"/><set attributeName="opacity" to="1" begin="{begin}" dur="{dur}"/>"#
        )
    }

    fn overlaps(svg: &str) -> bool {
        kinds(svg).contains(&"text-overlap")
    }

    #[test]
    fn unrelated_motion_does_not_excuse_static_captions() {
        // The issue's file: the circle moves, the two captions never do.
        let moving = captions("", "");
        assert!(overlaps(&moving), "{:?}", kinds(&moving));
        // Without the animation they overlap too.
        let still = moving.replace(
            r#"<animate attributeName="cx" from="20" to="60" dur="1s" repeatCount="indefinite"/>"#,
            "",
        );
        assert!(overlaps(&still));
    }

    #[test]
    fn captions_take_turns_only_when_their_own_times_do_not_meet() {
        // Adjacent: one ends as the other begins.
        let adjacent = captions(&during("0s", "2.5s"), &during("2.5s", "3.5s"));
        assert!(!overlaps(&adjacent), "{:?}", kinds(&adjacent));
        // Apart, with a gap between.
        let apart = captions(&during("0s", "1s"), &during("2s", "1s"));
        assert!(!overlaps(&apart), "{:?}", kinds(&apart));
        // Intersecting: both are shown from 2 s to 3 s.
        let intersecting = captions(&during("0s", "3s"), &during("2s", "3s"));
        assert!(overlaps(&intersecting), "{:?}", kinds(&intersecting));
        // Only one is timed; the other is shown the whole time.
        let one = captions(&during("0s", "1s"), "");
        assert!(overlaps(&one), "{:?}", kinds(&one));
        // A caption that stays once shown meets the next one.
        let frozen = captions(
            r#"<set attributeName="opacity" to="0" begin="0s" dur="indefinite"/><set attributeName="opacity" to="1" begin="0s" dur="1s" fill="freeze"/>"#,
            &during("2s", "1s"),
        );
        assert!(overlaps(&frozen), "{:?}", kinds(&frozen));
    }

    #[test]
    fn caption_times_belong_to_each_text_not_to_its_words() {
        // The same words twice: one timed, one shown throughout. Matching
        // by words would merge them into one caption.
        let svg = captions(&during("0s", "1s"), "").replace("行こう", "待って");
        assert!(overlaps(&svg), "{:?}", kinds(&svg));
        // The same words, taking turns, are not on top of each other.
        let turns = captions(&during("0s", "1s"), &during("1s", "1s")).replace("行こう", "待って");
        assert!(!overlaps(&turns), "{:?}", kinds(&turns));
    }

    #[test]
    fn caption_times_set_on_a_parent_group_count() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100">
            <style>
              @keyframes first { 0%, 45% { opacity: 1 } 50%, 100% { opacity: 0 } }
              @keyframes second { 0%, 50% { opacity: 0 } 55%, 100% { opacity: 1 } }
              #one { animation: first 4s linear 1 forwards; }
              #two { animation: second 4s linear 1 forwards; }
            </style>
            <g id="one"><text x="20" y="50">First line</text></g>
            <g id="two"><text x="20" y="50">Second line</text></g>
            </svg>"#;
        assert!(!overlaps(svg), "{:?}", kinds(svg));
        let meeting = svg.replace("50%, 100% { opacity: 0 }", "60%, 100% { opacity: 0 }");
        assert!(overlaps(&meeting), "{:?}", kinds(&meeting));
    }

    #[test]
    fn captions_whose_timing_is_not_followed_are_held_to_overlap() {
        for (first, second) in [
            // Shown on a click, or when another animation ends.
            (during("click", "1s"), during("2s", "1s")),
            (during("0s", "1s"), during("other.end", "1s")),
            (
                during("0s", "1s"),
                during("2s", "1s").replace("<set ", r#"<set end="click" "#),
            ),
            // Timing with splines or min/max is not followed exactly.
            (
                during("0s", "1s"),
                during("2s", "1s").replace("<set ", r#"<set min="5s" "#),
            ),
        ] {
            let svg = captions(&first, &second);
            assert!(overlaps(&svg), "{first} / {second}: {:?}", kinds(&svg));
        }
        // A style sheet with a selector that is not applied may time them.
        let svg = captions(&during("0s", "1s"), &during("2s", "1s")).replace(
            "<circle",
            "<style>text:first-child { opacity: 1 }</style><circle",
        );
        assert!(overlaps(&svg), "{:?}", kinds(&svg));
        // A script is never run to find out.
        let scripted = captions(&during("0s", "1s"), &during("2s", "1s")).replace(
            "<circle",
            "<script>document.querySelector('text').remove()</script><circle",
        );
        assert!(!overlaps(&scripted), "{:?}", kinds(&scripted));
    }

    #[test]
    fn looping_captions_that_alternate_take_turns() {
        let flip = |values: &str| {
            format!(
                r#"<animate attributeName="opacity" values="{values}" keyTimes="0;0.5" calcMode="discrete" dur="2s" repeatCount="indefinite"/>"#
            )
        };
        let svg = captions(&flip("1;0"), &flip("0;1"));
        assert!(!overlaps(&svg), "{:?}", kinds(&svg));
        let together = captions(&flip("1;0"), &flip("1;0"));
        assert!(overlaps(&together), "{:?}", kinds(&together));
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

#[cfg(test)]
mod protected_tests {
    use super::*;

    /// A 512 × 512 page drawn at one pixel per unit: a balloon in the
    /// approved region, an 8 × 8 prop and a ground strip sharing one style,
    /// and a sun and a cloud that overlap, all outside it.
    struct Scene {
        balloon_radius: u32,
        prop_x: u32,
        ink: &'static str,
        cloud_under_sun: bool,
        extra_root: &'static str,
        extra_content: &'static str,
    }

    impl Default for Scene {
        fn default() -> Self {
            Self {
                balloon_radius: 40,
                prop_x: 400,
                ink: "#333333",
                cloud_under_sun: false,
                extra_root: "",
                extra_content: "",
            }
        }
    }

    impl Scene {
        fn svg(&self) -> String {
            let sun = r##"<rect id="sun" x="300" y="40" width="80" height="80" fill="#ffcc00"/>"##;
            let cloud =
                r##"<rect id="cloud" x="340" y="80" width="120" height="60" fill="#8899aa"/>"##;
            let (first, second) = if self.cloud_under_sun {
                (cloud, sun)
            } else {
                (sun, cloud)
            };
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512"{extra_root}>
<style>.ink {{ fill: {ink} }}</style>
<rect id="ground" class="ink" x="0" y="480" width="512" height="32"/>
<circle id="balloon" cx="150" cy="150" r="{radius}" fill="#e63946"/>
<rect id="prop" class="ink" x="{prop_x}" y="400" width="8" height="8"/>
{first}{second}{extra_content}
</svg>"##,
                extra_root = self.extra_root,
                ink = self.ink,
                radius = self.balloon_radius,
                prop_x = self.prop_x,
                extra_content = self.extra_content,
            )
        }
    }

    /// Around the balloon, with room for it to grow.
    const BALLOON: PageRect = PageRect {
        x: 90.0,
        y: 90.0,
        width: 120.0,
        height: 120.0,
    };

    fn approve(regions: &[PageRect]) -> ProtectOptions {
        ProtectOptions {
            approved: regions.to_vec(),
            tolerance: 0,
        }
    }

    fn protected(before: &Scene, after: &Scene, options: &ProtectOptions) -> ProtectedReport {
        compare_protected(&before.svg(), &after.svg(), options)
    }

    #[test]
    fn zero_changes_are_preserved_and_say_the_request_drew_nothing() {
        let report = protected(&Scene::default(), &Scene::default(), &approve(&[BALLOON]));
        assert_eq!(report.status, Preservation::Preserved, "{report:?}");
        assert_eq!((report.width, report.height), (512, 512));
        assert_eq!(
            report.page,
            Some(PageRect {
                x: 0.0,
                y: 0.0,
                width: 512.0,
                height: 512.0
            })
        );
        let kept = report.preservation.as_ref().unwrap();
        assert_eq!(kept.changed_pixels, 0);
        assert_eq!(kept.damage, None);
        assert_eq!(
            kept.pixels + report.requested_change.as_ref().unwrap().pixels,
            512 * 512
        );
        assert_eq!(report.requested_change.as_ref().unwrap().changed_pixels, 0);
        assert!(report.notes.iter().any(|note| note.contains("not drawn")));
    }

    #[test]
    fn a_balloon_resize_inside_the_approved_region_is_preserved() {
        let after = Scene {
            balloon_radius: 48,
            ..Scene::default()
        };
        let report = protected(&Scene::default(), &after, &approve(&[BALLOON]));
        assert_eq!(report.status, Preservation::Preserved, "{report:?}");
        assert_eq!(report.preservation.as_ref().unwrap().changed_pixels, 0);
        let requested = report.requested_change.as_ref().unwrap();
        assert!(requested.changed_pixels > 0);
        let damage = requested.damage.unwrap();
        assert!(damage.x >= BALLOON.x && damage.x + damage.width <= BALLOON.x + BALLOON.width);
        assert!(damage.y >= BALLOON.y && damage.y + damage.height <= BALLOON.y + BALLOON.height);
        assert!(report.notes.is_empty(), "{:?}", report.notes);
    }

    #[test]
    fn the_same_edit_plus_a_moved_8x8_prop_reports_the_prop() {
        let after = Scene {
            balloon_radius: 48,
            prop_x: 412,
            ..Scene::default()
        };
        let report = protected(&Scene::default(), &after, &approve(&[BALLOON]));
        assert_eq!(report.status, Preservation::Changed, "{report:?}");
        let kept = report.preservation.as_ref().unwrap();
        // 64 pixels where the prop was and 64 where it is now: under 0.05 % of
        // the page, which a whole-page score would round away.
        assert_eq!(kept.changed_pixels, 128);
        assert_eq!(
            kept.damage,
            Some(PageRect {
                x: 400.0,
                y: 400.0,
                width: 20.0,
                height: 8.0
            })
        );
        assert_eq!(kept.damage_pixels, Some([400, 400, 20, 8]));
        assert!(report.requested_change.as_ref().unwrap().changed_pixels > 0);
    }

    #[test]
    fn a_shared_style_change_is_caught_where_the_source_diff_names_no_part() {
        let after = Scene {
            ink: "#2a9d8f",
            ..Scene::default()
        };
        let (old, new) = (Scene::default().svg(), after.svg());
        let edits = compare_edits(&old, &new);
        assert_eq!(edits.changed.len(), 1);
        assert_eq!(edits.changed[0].0, DOCUMENT);
        let report = compare_protected(&old, &new, &approve(&[BALLOON]));
        assert_eq!(report.status, Preservation::Changed);
        let kept = report.preservation.as_ref().unwrap();
        // The ground strip and the prop share the style.
        assert_eq!(kept.changed_pixels, 512 * 32 + 64);
        assert_eq!(kept.damage_pixels, Some([0, 400, 512, 112]));
        assert_eq!(report.requested_change.as_ref().unwrap().changed_pixels, 0);
    }

    #[test]
    fn tolerance_absorbs_small_colour_moves_only() {
        let after = Scene {
            ink: "#343434",
            ..Scene::default()
        };
        let strict = protected(&Scene::default(), &after, &approve(&[BALLOON]));
        assert_eq!(strict.status, Preservation::Changed);
        let loose = protected(
            &Scene::default(),
            &after,
            &ProtectOptions {
                approved: vec![BALLOON],
                tolerance: 1,
            },
        );
        assert_eq!(loose.status, Preservation::Preserved);
        assert_eq!(loose.tolerance, 1);
    }

    #[test]
    fn reordered_overlapping_shapes_change_only_the_overlap() {
        let after = Scene {
            cloud_under_sun: true,
            ..Scene::default()
        };
        let (old, new) = (Scene::default().svg(), after.svg());
        let edits = compare_edits(&old, &new);
        assert!(edits.changed.is_empty(), "{:?}", edits.changed);
        let report = compare_protected(&old, &new, &approve(&[BALLOON]));
        assert_eq!(report.status, Preservation::Changed);
        let kept = report.preservation.as_ref().unwrap();
        assert_eq!(kept.changed_pixels, 40 * 40);
        assert_eq!(kept.damage_pixels, Some([340, 80, 40, 40]));
        // Approving the overlap as well makes the same edit a requested one.
        let overlap = PageRect {
            x: 340.0,
            y: 80.0,
            width: 40.0,
            height: 40.0,
        };
        let report = compare_protected(&old, &new, &approve(&[BALLOON, overlap]));
        assert_eq!(report.status, Preservation::Preserved);
        assert_eq!(
            report.requested_change.as_ref().unwrap().changed_pixels,
            40 * 40
        );
    }

    #[test]
    fn a_different_page_motion_and_a_failed_drawing_are_unverified() {
        let unverified = |after: Scene, expected: &str| {
            let report = protected(&Scene::default(), &after, &approve(&[BALLOON]));
            assert_eq!(report.status, Preservation::Unverified, "{report:?}");
            assert!(
                report.unverified.as_deref().unwrap().contains(expected),
                "{:?}",
                report.unverified
            );
            assert_eq!(report.preservation, None);
            assert_eq!(report.requested_change, None);
        };
        let resized = Scene::default().svg().replace(
            r#"width="512" height="512""#,
            r#"width="1024" height="1024""#,
        );
        let report = compare_protected(&Scene::default().svg(), &resized, &approve(&[BALLOON]));
        assert_eq!(report.status, Preservation::Unverified);
        assert!(
            report
                .unverified
                .unwrap()
                .contains("width \"512\" became \"1024\"")
        );
        unverified(
            Scene {
                extra_content: r#"<style>@keyframes spin { to { transform: rotate(1turn) } } #prop { animation: spin 2s infinite }</style>"#,
                ..Scene::default()
            },
            "not still",
        );
        unverified(
            Scene {
                extra_content: r##"<animate href="#prop" attributeName="x" to="300" dur="1s"/>"##,
                ..Scene::default()
            },
            "not still",
        );
        unverified(
            Scene {
                extra_content: r#"<script>void 0</script>"#,
                ..Scene::default()
            },
            "not still",
        );
        unverified(
            Scene {
                extra_content: r#"<image href="https://example.com/a.png" width="5" height="5"/>"#,
                ..Scene::default()
            },
            "after SVG could not be drawn",
        );
        let report = compare_protected(
            &Scene::default().svg(),
            "<svg><g></svg>",
            &approve(&[BALLOON]),
        );
        assert_eq!(report.status, Preservation::Unverified);
    }

    #[test]
    fn approved_regions_are_rectangles_and_cannot_cover_everything() {
        assert_eq!(
            "10, 20,30,40".parse::<PageRect>().unwrap(),
            PageRect {
                x: 10.0,
                y: 20.0,
                width: 30.0,
                height: 40.0
            }
        );
        assert!("10,20,30".parse::<PageRect>().is_err());
        assert!("10,20,0,40".parse::<PageRect>().is_err());
        assert!("10,20,NaN,40".parse::<PageRect>().is_err());
        let bad = PageRect {
            x: 0.0,
            y: 0.0,
            width: -1.0,
            height: 5.0,
        };
        let report = protected(&Scene::default(), &Scene::default(), &approve(&[bad]));
        assert_eq!(report.status, Preservation::Unverified);
        let everything = PageRect {
            x: -10.0,
            y: -10.0,
            width: 600.0,
            height: 600.0,
        };
        let report = protected(
            &Scene::default(),
            &Scene::default(),
            &approve(&[everything]),
        );
        assert_eq!(report.status, Preservation::Unverified);
        assert_eq!(report.preservation, None);
    }

    #[test]
    fn regions_are_in_view_box_units_whatever_the_drawing_scale() {
        // A 256-unit viewBox drawn on a 512-pixel page: two pixels per unit.
        let small = |prop_x: u32| {
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 256 256">
<circle cx="75" cy="75" r="20" fill="#e63946"/><rect x="{prop_x}" y="200" width="4" height="4" fill="#333"/></svg>"##
            )
        };
        let around_prop = PageRect {
            x: 196.0,
            y: 196.0,
            width: 20.0,
            height: 12.0,
        };
        let report = compare_protected(&small(200), &small(206), &approve(&[around_prop]));
        assert_eq!(report.status, Preservation::Preserved, "{report:?}");
        let requested = report.requested_change.unwrap();
        assert_eq!(requested.changed_pixels, 2 * 8 * 8);
        assert_eq!(
            requested.damage,
            Some(PageRect {
                x: 200.0,
                y: 200.0,
                width: 10.0,
                height: 4.0
            })
        );
        let around_circle = PageRect {
            x: 50.0,
            y: 50.0,
            width: 50.0,
            height: 50.0,
        };
        let report = compare_protected(&small(200), &small(206), &approve(&[around_circle]));
        assert_eq!(report.status, Preservation::Changed);
        // A square viewBox centred on a wide page, as preserveAspectRatio
        // places it: 2.56 pixels per unit, 128 pixels of margin either side.
        let wide = |x: u32| {
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="256" viewBox="0 0 100 100"><rect x="{x}" y="50" width="25" height="25" fill="#333"/></svg>"##
            )
        };
        let report = compare_protected(&wide(0), &wide(25), &approve(&[]));
        assert_eq!(report.status, Preservation::Changed);
        assert_eq!(
            report.page,
            Some(PageRect {
                x: -50.0,
                y: 0.0,
                width: 200.0,
                height: 100.0
            })
        );
        assert_eq!(
            report.preservation.unwrap().damage,
            Some(PageRect {
                x: 0.0,
                y: 50.0,
                width: 50.0,
                height: 25.0
            })
        );
        assert!(
            report
                .notes
                .iter()
                .any(|note| note.contains("whole page is protected"))
        );
    }
}
