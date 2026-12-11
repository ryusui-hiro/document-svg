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
    /// `outside-page`, `text-outside-page`, `text-overflow`, `text-overlap`
    /// or `audio-code`.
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
