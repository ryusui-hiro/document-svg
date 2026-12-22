//! Mermaid diagram types beyond flowcharts and sequence diagrams.
//!
//! A Mermaid file names its diagram type on the first meaningful line, after
//! optional YAML front matter (`---` … `---`) and `%%` comments. This module
//! finds that keyword, draws pie charts, reads class and ER diagrams, splits
//! the start and end of state diagrams, and rejects the types docsvg cannot
//! draw instead of laying them out as a meaningless flowchart.

use std::collections::HashMap;

use crate::error::{Error, Result};
use crate::ir::{IDENTITY, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun};

use super::class_diagram::{ClassGraph, End, MemberBox, Relation};
use super::{DiagramGraph, DiagramNode, NodeShape, shorten_label, shortened_labels_warning};

/// The diagram keyword and the parts of the file around it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MermaidHeader {
    /// The diagram keyword, such as `flowchart`, `pie` or `stateDiagram-v2`.
    /// Empty when the file has no recognisable keyword.
    pub kind: String,
    /// The rest of the keyword line, such as `TD` or `showData`.
    pub kind_arguments: String,
    /// `title:` from the front matter, if any.
    pub title: Option<String>,
}

/// Diagram types Mermaid defines that docsvg does not draw.
const UNSUPPORTED_KINDS: &[&str] = &[
    "gantt",
    "journey",
    "gitGraph",
    "mindmap",
    "timeline",
    "quadrantChart",
    "requirementDiagram",
    "C4Context",
    "C4Container",
    "C4Component",
    "C4Dynamic",
    "C4Deployment",
    "sankey-beta",
    "sankey",
    "xychart-beta",
    "xychart",
    "block-beta",
    "block",
    "packet-beta",
    "packet",
    "kanban",
    "architecture-beta",
    "architecture",
    "radar-beta",
    "treemap-beta",
    "zenuml",
];

/// Every keyword that starts a Mermaid diagram, supported or not.
const KNOWN_KINDS: &[&str] = &[
    "graph",
    "flowchart",
    "flowchart-elk",
    "sequenceDiagram",
    "classDiagram",
    "classDiagram-v2",
    "stateDiagram",
    "stateDiagram-v2",
    "erDiagram",
    "pie",
];

/// Reads the front matter and the diagram keyword.
pub(crate) fn read_header(source: &str) -> MermaidHeader {
    let mut header = MermaidHeader::default();
    let mut lines = source.lines().peekable();

    // Skip blank lines before the front matter.
    while lines.peek().is_some_and(|line| line.trim().is_empty()) {
        lines.next();
    }
    if lines.peek().is_some_and(|line| line.trim() == "---") {
        lines.next();
        for line in lines.by_ref() {
            let trimmed = line.trim();
            if trimmed == "---" {
                break;
            }
            if let Some(value) = trimmed.strip_prefix("title:") {
                let value = value.trim().trim_matches('"').trim_matches('\'').trim();
                if !value.is_empty() {
                    header.title = Some(value.to_string());
                }
            }
        }
    }

    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("%%") {
            continue;
        }
        let (keyword, rest) = trimmed
            .split_once(|c: char| c.is_whitespace() || c == ';')
            .unwrap_or((trimmed, ""));
        header.kind = keyword.to_string();
        header.kind_arguments = rest.trim().to_string();
        break;
    }
    header
}

/// The source without its YAML front matter, for parsers that read every
/// line. The full source is still what gets embedded in the page.
pub(crate) fn without_front_matter(source: &str) -> &str {
    let rest = source.trim_start_matches(['\n', '\r', ' ', '\t']);
    let Some(after_open) = rest.strip_prefix("---") else {
        return source;
    };
    let mut offset = source.len() - after_open.len();
    let mut lines = after_open.split_inclusive('\n');
    // The opening fence must stand alone on its line.
    match lines.next() {
        Some(first) if first.trim().is_empty() => offset += first.len(),
        _ => return source,
    }
    for line in lines {
        offset += line.len();
        if line.trim() == "---" {
            return &source[offset..];
        }
    }
    source
}

/// True when `kind` is a Mermaid diagram keyword.
pub(crate) fn is_mermaid_kind(kind: &str) -> bool {
    KNOWN_KINDS.contains(&kind) || UNSUPPORTED_KINDS.contains(&kind)
}

/// Fails with a clear message for Mermaid diagram types docsvg does not draw.
pub(crate) fn reject_unsupported(kind: &str) -> Result<()> {
    if UNSUPPORTED_KINDS.contains(&kind) {
        return Err(Error::Unsupported(format!(
            "Mermaid '{kind}' diagrams are not drawn; docsvg draws flowcharts, sequence, \
             class, state and ER diagrams and pie charts"
        )));
    }
    Ok(())
}

/// The lines of the diagram body: everything after the keyword line, with
/// front matter, comments and blank lines removed.
fn body_lines(source: &str) -> Vec<&str> {
    let mut lines = source.lines().peekable();
    while lines.peek().is_some_and(|line| line.trim().is_empty()) {
        lines.next();
    }
    if lines.peek().is_some_and(|line| line.trim() == "---") {
        lines.next();
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
        }
    }
    let mut seen_keyword = false;
    let mut body = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("%%") {
            continue;
        }
        if !seen_keyword {
            seen_keyword = true;
            continue;
        }
        body.push(trimmed);
    }
    body
}

/// One slice of a pie chart.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PieSlice {
    pub label: String,
    pub value: f64,
}

/// A parsed `pie` diagram.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PieChart {
    pub title: Option<String>,
    pub show_data: bool,
    pub slices: Vec<PieSlice>,
    pub warnings: Vec<String>,
}

/// Parses a Mermaid `pie` diagram.
pub(crate) fn parse_pie(source: &str, header: &MermaidHeader) -> Result<PieChart> {
    // `pie showData title Pets adopted` may carry both options on the keyword line.
    let arguments = header.kind_arguments.as_str();
    let (options, inline_title) = match arguments.find("title") {
        Some(pos) if pos == 0 || arguments[..pos].ends_with(char::is_whitespace) => (
            &arguments[..pos],
            Some(arguments[pos + "title".len()..].trim()),
        ),
        _ => (arguments, None),
    };
    let mut chart = PieChart {
        title: inline_title
            .filter(|title| !title.is_empty())
            .map(str::to_string)
            .or_else(|| header.title.clone()),
        show_data: options.split_whitespace().any(|word| word == "showData"),
        ..PieChart::default()
    };
    let mut skipped = 0usize;
    for line in body_lines(source) {
        if line == "showData" {
            chart.show_data = true;
            continue;
        }
        if let Some(title) = line.strip_prefix("title")
            && (title.is_empty() || title.starts_with(char::is_whitespace))
        {
            let title = title.trim();
            if !title.is_empty() {
                chart.title = Some(title.to_string());
            }
            continue;
        }
        if line.starts_with("accTitle") || line.starts_with("accDescr") {
            continue;
        }
        let Some((label, value)) = line.rsplit_once(':') else {
            skipped += 1;
            continue;
        };
        let label = label.trim().trim_matches('"').trim().to_string();
        match value.trim().parse::<f64>() {
            Ok(value) if value.is_finite() && value > 0.0 => {
                chart.slices.push(PieSlice { label, value });
            }
            Ok(value) if value.is_finite() && value == 0.0 => {}
            _ => skipped += 1,
        }
    }
    if skipped > 0 {
        chart.warnings.push(format!(
            "{skipped} pie line(s) were not a \"label\" : positive number pair and were left out"
        ));
    }
    if chart.slices.is_empty() {
        return Err(Error::InvalidInput(
            "Mermaid pie chart has no slices with a positive value".to_string(),
        ));
    }
    Ok(chart)
}

/// Mermaid's default pie palette order, as plain hex colours.
const PIE_COLOURS: &[&str] = &[
    "#4e79a7", "#f28e2b", "#e15759", "#76b7b2", "#59a14f", "#edc948", "#b07aa1", "#ff9da7",
    "#9c755f", "#bab0ac", "#1f77b4", "#2ca02c",
];

fn text_node(x: f64, y: f64, text: String, size: f64, bold: bool, anchor: TextAnchor) -> Node {
    Node::Text {
        id: String::new(),
        x,
        y,
        runs: vec![TextRun {
            text,
            font_size: size,
            font_family: "Helvetica, Arial, sans-serif".to_string(),
            fill: Paint::solid("#1f2937"),
            bold,
            ..Default::default()
        }],
        anchor,
        transform: IDENTITY,
        opacity: 1.0,
        stroke: Stroke::default(),
        clip_id: None,
        meta: SourceMeta::default(),
    }
}

fn format_value(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        let text = format!("{value:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Draws a pie chart: slices clockwise from twelve o'clock, percentages on
/// slices large enough to hold them, and a legend on the right.
pub(crate) fn render_pie(chart: &PieChart, raw_source: &str) -> Page {
    let radius = 150.0;
    let margin = 32.0;
    let title_height = if chart.title.is_some() { 40.0 } else { 0.0 };
    let legend_row = 22.0;
    let legend_label_width = chart
        .slices
        .iter()
        .map(|slice| {
            let mut text = slice.label.chars().count();
            if chart.show_data {
                text += format_value(slice.value).len() + 3;
            }
            text as f64 * 7.0
        })
        .fold(0.0, f64::max);
    let legend_width = 28.0 + legend_label_width.max(60.0);
    let legend_height = chart.slices.len() as f64 * legend_row;

    let width = margin * 3.0 + radius * 2.0 + legend_width;
    let height = margin * 2.0 + title_height + (radius * 2.0).max(legend_height);
    let cx = margin + radius;
    let cy = margin + title_height + (height - margin * 2.0 - title_height) / 2.0;

    let mut page = Page::new(1, width, height, "diagram");
    page.title = chart.title.clone().unwrap_or_default();
    page.embedded_source = Some(raw_source.to_string());
    page.warnings.extend(chart.warnings.iter().cloned());

    if let Some(title) = &chart.title {
        page.nodes.push(text_node(
            width / 2.0,
            margin + 18.0,
            title.clone(),
            18.0,
            true,
            TextAnchor::Middle,
        ));
    }

    let total: f64 = chart.slices.iter().map(|slice| slice.value).sum();
    let mut start = -std::f64::consts::FRAC_PI_2;
    for (index, slice) in chart.slices.iter().enumerate() {
        let colour = PIE_COLOURS[index % PIE_COLOURS.len()];
        let share = slice.value / total;
        let sweep = share * std::f64::consts::TAU;
        let end = start + sweep;
        let d = if chart.slices.len() == 1 || share >= 0.999_999 {
            format!(
                "M {:.2},{:.2} a {radius} {radius} 0 1 0 0 {:.2} a {radius} {radius} 0 1 0 0 {:.2} Z",
                cx,
                cy - radius,
                radius * 2.0,
                -radius * 2.0
            )
        } else {
            let (x0, y0) = (cx + radius * start.cos(), cy + radius * start.sin());
            let (x1, y1) = (cx + radius * end.cos(), cy + radius * end.sin());
            let large = i32::from(sweep > std::f64::consts::PI);
            format!(
                "M {cx:.2},{cy:.2} L {x0:.2},{y0:.2} A {radius} {radius} 0 {large} 1 {x1:.2},{y1:.2} Z"
            )
        };
        page.nodes.push(Node::Path {
            id: String::new(),
            d,
            fill_rule: String::new(),
            fill: Paint::solid(colour),
            stroke: Stroke {
                paint: Paint::solid("#ffffff"),
                width: 1.5,
                ..Default::default()
            },
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta::default(),
        });

        if share >= 0.04 {
            let middle = start + sweep / 2.0;
            let label_radius = radius * 0.65;
            page.nodes.push(text_node(
                cx + label_radius * middle.cos(),
                cy + label_radius * middle.sin() + 4.0,
                format!("{:.0}%", share * 100.0),
                12.0,
                true,
                TextAnchor::Middle,
            ));
        }
        start = end;
    }

    let legend_x = margin * 2.0 + radius * 2.0;
    let legend_y = cy - legend_height / 2.0;
    for (index, slice) in chart.slices.iter().enumerate() {
        let colour = PIE_COLOURS[index % PIE_COLOURS.len()];
        let row_y = legend_y + index as f64 * legend_row;
        page.nodes.push(Node::Path {
            id: String::new(),
            d: format!("M {legend_x:.2},{row_y:.2} h 14 v 14 h -14 Z"),
            fill_rule: String::new(),
            fill: Paint::solid(colour),
            stroke: Stroke::default(),
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta::default(),
        });
        let label = if chart.show_data {
            format!("{} [{}]", slice.label, format_value(slice.value))
        } else {
            slice.label.clone()
        };
        page.nodes.push(text_node(
            legend_x + 22.0,
            row_y + 12.0,
            label,
            13.0,
            false,
            TextAnchor::Start,
        ));
    }
    page
}

/// A class diagram relationship found in a line: where it starts and ends,
/// what its ends are, and whether the line is dashed.
struct ClassArrow {
    start: usize,
    end: usize,
    left: End,
    right: End,
    dashed: bool,
}

/// Finds `<|--`, `*--`, `..>`, `--` and the like, with a marker on either
/// side. Quoted multiplicities such as `"0..*"` are not looked into.
fn find_class_arrow(line: &str) -> Option<ClassArrow> {
    let masked = mask_quoted(line);
    let bytes = masked.as_bytes();
    let core = masked
        .find("--")
        .into_iter()
        .chain(masked.find(".."))
        .min()?;
    let before = &masked[..core];
    let after = &masked[core + 2..];
    // `o` is also a letter: it is a marker only when it stands apart from
    // the class name.
    let apart = |byte: Option<&u8>| byte.is_none_or(|b| b.is_ascii_whitespace() || *b == b'"');
    let (left, left_length) = if before.ends_with("<|") {
        (End::Triangle, 2)
    } else if before.ends_with("()") {
        (End::Circle, 2)
    } else if before.ends_with('*') {
        (End::Diamond, 1)
    } else if before.ends_with('<') {
        (End::Arrow, 1)
    } else if before.ends_with('o') && apart(before.as_bytes().iter().rev().nth(1)) {
        (End::HollowDiamond, 1)
    } else {
        (End::None, 0)
    };
    let (right, right_length) = if after.starts_with("|>") {
        (End::Triangle, 2)
    } else if after.starts_with("()") {
        (End::Circle, 2)
    } else if after.starts_with('*') {
        (End::Diamond, 1)
    } else if after.starts_with('>') {
        (End::Arrow, 1)
    } else if after.starts_with('o') && apart(after.as_bytes().get(1)) {
        (End::HollowDiamond, 1)
    } else {
        (End::None, 0)
    };
    Some(ClassArrow {
        start: core - left_length,
        end: core + 2 + right_length,
        left,
        right,
        dashed: bytes[core] == b'.',
    })
}

/// `line` with everything between double quotes replaced by spaces, byte for
/// byte, so that positions stay the same.
fn mask_quoted(line: &str) -> String {
    let mut quoted = false;
    let masked = line
        .bytes()
        .map(|byte| {
            if byte == b'"' {
                quoted = !quoted;
                byte
            } else if quoted {
                b' '
            } else {
                byte
            }
        })
        .collect::<Vec<_>>();
    String::from_utf8(masked).unwrap_or_else(|_| line.to_owned())
}

/// ER diagram relationship cores; cardinality markers sit on both sides.
fn find_er_relationship(line: &str) -> Option<(usize, usize)> {
    for core in ["--", ".."] {
        if let Some(pos) = line.find(core) {
            let bytes = line.as_bytes();
            let mut start = pos;
            while start > 0 && b"|o}{".contains(&bytes[start - 1]) {
                start -= 1;
            }
            let mut end = pos + core.len();
            while end < bytes.len() && b"|o}{".contains(&bytes[end]) {
                end += 1;
            }
            if start < pos && end > pos + core.len() {
                return Some((start, end));
            }
        }
    }
    None
}

/// Splits a class name from the quoted multiplicity beside it, such as
/// `"1"` or `"0..*"`.
fn split_multiplicity(token: &str) -> (String, Option<String>) {
    let mut name = String::new();
    let mut note = String::new();
    let mut in_quote = false;
    for c in token.chars() {
        if c == '"' {
            in_quote = !in_quote;
        } else if in_quote {
            note.push(c);
        } else {
            name.push(c);
        }
    }
    let note = decode_entities(note.trim());
    (
        clean_name(&name),
        Some(note).filter(|note| !note.is_empty()),
    )
}

/// Replaces the character codes Mermaid takes in text: `#58;` and `#quot;`,
/// and HTML's `&#58;` and `&quot;`, which browsers also read without the
/// semicolon when they are numbers.
fn decode_entities(text: &str) -> String {
    if !text.contains(['#', '&']) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find(['#', '&']) {
        out.push_str(&rest[..position]);
        rest = &rest[position..];
        let code = rest.trim_start_matches('&');
        let html = code.len() < rest.len();
        let code = code.strip_prefix('#').unwrap_or(code);
        let length = code
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(code.len());
        let (name, tail) = code.split_at(length);
        let closed = tail.starts_with(';');
        let digits = name.bytes().take_while(u8::is_ascii_digit).count();
        let (decoded, tail) = if digits > 0 && (closed && digits == length || html) {
            let decoded = name[..digits].parse().ok().and_then(char::from_u32);
            let tail = &code[digits..];
            (decoded, tail.strip_prefix(';').unwrap_or(tail))
        } else {
            let decoded = match name {
                "quot" => Some('"'),
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "nbsp" => Some(' '),
                "colon" => Some(':'),
                _ => None,
            };
            (
                decoded.filter(|_| closed),
                tail.strip_prefix(';').unwrap_or(tail),
            )
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = tail;
            }
            None => {
                let mut chars = rest.chars();
                out.extend(chars.next());
                rest = chars.as_str();
            }
        }
    }
    out.push_str(rest);
    out
}

/// A class or ER diagram with what was left out of it.
pub(crate) struct ParsedClassGraph {
    graph: ClassGraph,
    title: Option<String>,
    source: String,
    warnings: Vec<String>,
}

impl ParsedClassGraph {
    pub(crate) fn render(self) -> Page {
        let mut page = super::class_diagram::render(&self.graph, &self.source);
        if let Some(title) = self.title {
            page.title = title;
        }
        page.warnings = self.warnings;
        page
    }
}

/// The boxes of a class or ER diagram, in the order they first appear.
#[derive(Default)]
struct BoxList {
    boxes: Vec<MemberBox>,
    index: HashMap<String, usize>,
    shortened: usize,
}

impl BoxList {
    fn get(&mut self, id: &str) -> &mut MemberBox {
        let next = self.boxes.len();
        let position = *self.index.entry(id.to_owned()).or_insert(next);
        if position == next {
            let mut name = id.to_owned();
            self.shortened += usize::from(shorten_label(&mut name));
            self.boxes.push(MemberBox {
                id: id.to_owned(),
                name,
                ..MemberBox::default()
            });
        }
        &mut self.boxes[position]
    }

    fn rename(&mut self, id: &str, name: &str) {
        let mut name = decode_entities(name);
        self.shortened += usize::from(shorten_label(&mut name));
        self.get(id).name = name;
    }

    /// Adds a line from the body of a class: a stereotype, a method when it
    /// has brackets, an attribute otherwise.
    fn add_member(&mut self, id: &str, line: &str) {
        if let Some(stereotype) = stereotype(line) {
            self.get(id).stereotype = Some(stereotype.to_owned());
            return;
        }
        let mut member = decode_entities(&clean_name(line));
        self.shortened += usize::from(shorten_label(&mut member));
        let member_box = self.get(id);
        if member.contains('(') {
            member_box.methods.push(member);
        } else {
            member_box.attributes.push(member);
        }
    }

    fn finish(
        mut self,
        mut relations: Vec<Relation>,
        source: &str,
        header: &MermaidHeader,
        mut warnings: Vec<String>,
    ) -> ParsedClassGraph {
        for label in relations
            .iter_mut()
            .flat_map(|relation| {
                [
                    &mut relation.label,
                    &mut relation.left_note,
                    &mut relation.right_note,
                ]
            })
            .flatten()
        {
            self.shortened += usize::from(shorten_label(label));
        }
        if self.shortened > 0 {
            warnings.push(shortened_labels_warning(self.shortened));
        }
        ParsedClassGraph {
            graph: ClassGraph {
                boxes: self.boxes,
                relations,
            },
            title: header.title.clone(),
            source: source.to_owned(),
            warnings,
        }
    }
}

/// The word in `<<interface>>`, when that is all the line holds.
fn stereotype(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix("<<")?
        .strip_suffix(">>")
        .map(str::trim)
}

/// Splits `Name["Shown name"]` into the id and the shown name.
fn split_shown_name(token: &str) -> (String, Option<String>) {
    match token.split_once('[') {
        Some((id, shown)) => (
            clean_name(id),
            Some(
                shown
                    .trim_end()
                    .trim_end_matches(']')
                    .trim()
                    .trim_matches('"')
                    .to_owned(),
            ),
        ),
        None => (clean_name(token), None),
    }
}

fn graph_node(id: &str, label: &str, shape: NodeShape) -> DiagramNode {
    DiagramNode {
        id: id.to_string(),
        label: label.to_string(),
        shape,
        x: 0.0,
        y: 0.0,
        width: 120.0,
        height: 44.0,
    }
}

fn clean_name(raw: &str) -> String {
    let name = raw.trim().trim_matches('`').trim();
    // Generic parameters, `List~int~`, are written with tildes.
    let mut out = String::with_capacity(name.len());
    let mut open = false;
    for c in name.chars() {
        if c == '~' {
            out.push(if open { '>' } else { '<' });
            open = !open;
        } else {
            out.push(c);
        }
    }
    out
}

/// Parses a `classDiagram` into classes, their members and relationships.
pub(crate) fn parse_class_diagram(source: &str, header: &MermaidHeader) -> ParsedClassGraph {
    let mut classes = BoxList::default();
    let mut relations = Vec::new();
    let mut notes = 0usize;
    let mut body_of = None::<String>;

    for line in body_lines(source) {
        if let Some(id) = &body_of {
            if let Some(last) = line.strip_suffix('}') {
                if !last.trim().is_empty() {
                    classes.add_member(id, last);
                }
                body_of = None;
            } else {
                classes.add_member(id, line);
            }
            continue;
        }
        if line == "}"
            || line.starts_with("namespace ")
            || line.starts_with("direction ")
            || line.starts_with("style ")
            || line.starts_with("classDef ")
            || line.starts_with("cssClass ")
            || line.starts_with("click ")
            || line.starts_with("link ")
            || line.starts_with("callback ")
        {
            continue;
        }
        if line.starts_with("note ") {
            notes += 1;
            continue;
        }
        if line.starts_with("<<")
            && let Some((kind, name)) = line[2..].split_once(">>")
            && !name.trim().is_empty()
        {
            classes.get(&clean_name(name)).stereotype = Some(kind.trim().to_owned());
            continue;
        }
        if let Some(rest) = line.strip_prefix("class ") {
            let (name, body) = match mask_quoted(rest).find('{') {
                Some(open) => (&rest[..open], Some(&rest[open + 1..])),
                None => (rest, None),
            };
            // `Name:::style` names a style, which is not drawn.
            let name = name.split(":::").next().unwrap_or(name);
            let (id, shown) = split_shown_name(name);
            if id.is_empty() {
                continue;
            }
            classes.get(&id);
            if let Some(shown) = shown {
                classes.rename(&id, &shown);
            }
            if let Some(body) = body {
                match body.split_once('}') {
                    Some((member, _)) if !member.trim().is_empty() => {
                        classes.add_member(&id, member);
                    }
                    Some(_) => {}
                    None => body_of = Some(id),
                }
            }
            continue;
        }
        let Some(arrow) = find_class_arrow(line) else {
            // `ClassName : +member` adds a member to a class.
            if let Some((name, member)) = line.split_once(':') {
                let id = clean_name(name);
                if !id.is_empty() && !id.contains(char::is_whitespace) {
                    classes.add_member(&id, member);
                }
            } else if !line.contains(char::is_whitespace) {
                classes.get(&clean_name(line));
            }
            continue;
        };
        let after = &line[arrow.end..];
        let (right, label) = match mask_quoted(after).find(':') {
            Some(colon) => (&after[..colon], after[colon + 1..].trim()),
            None => (after, ""),
        };
        let (left_id, left_note) = split_multiplicity(&line[..arrow.start]);
        let (right_id, right_note) = split_multiplicity(right);
        if left_id.is_empty() || right_id.is_empty() {
            continue;
        }
        classes.get(&left_id);
        classes.get(&right_id);
        relations.push(Relation {
            left: left_id,
            right: right_id,
            left_end: arrow.left,
            right_end: arrow.right,
            dashed: arrow.dashed,
            label: Some(decode_entities(label)).filter(|label| !label.is_empty()),
            left_note,
            right_note,
        });
    }

    let mut warnings = Vec::new();
    if notes > 0 {
        warnings.push(format!("{notes} class diagram note(s) are not drawn"));
    }
    classes.finish(relations, source, header, warnings)
}

/// Parses an `erDiagram` into entities, their attributes and relationships.
pub(crate) fn parse_er_diagram(source: &str, header: &MermaidHeader) -> ParsedClassGraph {
    let mut entities = BoxList::default();
    let mut relations = Vec::new();
    let mut body_of = None::<String>;

    for line in body_lines(source) {
        if let Some(id) = &body_of {
            let attribute = line.trim_end_matches('}').trim();
            if !attribute.is_empty() {
                let mut attribute = decode_entities(attribute);
                entities.shortened += usize::from(shorten_label(&mut attribute));
                entities.get(id).attributes.push(attribute);
            }
            if line.ends_with('}') {
                body_of = None;
            }
            continue;
        }
        if line.starts_with("direction ")
            || line.starts_with("style ")
            || line.starts_with("classDef ")
        {
            continue;
        }
        if let Some((start, end)) = find_er_relationship(line) {
            let (right, label) = match line[end..].split_once(':') {
                Some((right, label)) => (right, label.trim().trim_matches('"')),
                None => (&line[end..], ""),
            };
            let (left, right) = (clean_name(&line[..start]), clean_name(right));
            if left.is_empty() || right.is_empty() {
                continue;
            }
            entities.get(&left);
            entities.get(&right);
            let marks = &line[start..end];
            let core = marks.find("--").or(marks.find("..")).unwrap_or(0);
            relations.push(Relation {
                left,
                right,
                left_end: crow_end(&marks[..core]),
                right_end: crow_end(&marks[core + 2..]),
                dashed: marks.contains(".."),
                label: Some(decode_entities(label)).filter(|label| !label.is_empty()),
                ..Relation::default()
            });
            continue;
        }
        let (name, opens) = match mask_quoted(line).find('{') {
            Some(open) => (&line[..open], !line[open..].contains('}')),
            None if line.contains(char::is_whitespace) && !line.contains('[') => continue,
            None => (line, false),
        };
        let (id, shown) = split_shown_name(name);
        if id.is_empty() {
            continue;
        }
        entities.get(&id);
        if let Some(shown) = shown {
            entities.rename(&id, &shown);
        }
        if opens {
            body_of = Some(id);
        }
    }
    entities.finish(relations, source, header, Vec::new())
}

/// The end `||`, `|o`, `}|` or `}o` stands for, whichever way round.
fn crow_end(marks: &str) -> End {
    End::Crow {
        at_least_one: !marks.contains('o'),
        many: marks.contains(['{', '}']),
    }
}

/// Splits `[*]` in a state diagram into separate start and end nodes, so the
/// layout does not loop back through one shared circle.
pub(crate) fn split_state_terminals(graph: &mut DiagramGraph) {
    let has_terminal = graph.nodes.iter().any(|node| node.id == "[*]");
    if !has_terminal {
        return;
    }
    let mut uses_start = false;
    let mut uses_end = false;
    for edge in &mut graph.edges {
        if edge.from == "[*]" {
            edge.from = "[*]start".to_string();
            uses_start = true;
        }
        if edge.to == "[*]" {
            edge.to = "[*]end".to_string();
            uses_end = true;
        }
    }
    graph.nodes.retain(|node| node.id != "[*]");
    if uses_start {
        let mut node = graph_node("[*]start", "●", NodeShape::Circle);
        node.width = 44.0;
        graph.nodes.insert(0, node);
    }
    if uses_end {
        let mut node = graph_node("[*]end", "◉", NodeShape::Circle);
        node.width = 44.0;
        graph.nodes.push(node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_skips_front_matter_and_comments() {
        let source = "\n---\ntitle: \"Pets\"\nconfig:\n  theme: dark\n---\n%% a comment\npie showData\n  \"Dogs\" : 3\n";
        let header = read_header(source);
        assert_eq!(header.kind, "pie");
        assert_eq!(header.kind_arguments, "showData");
        assert_eq!(header.title.as_deref(), Some("Pets"));
    }

    #[test]
    fn pie_reads_slices_title_and_bad_lines() {
        let source =
            "pie title Pets adopted\n  \"Dogs\" : 386\n  \"Cats\" : 85.5\n  \"Rats\" : 0\n  oops\n";
        let header = read_header(source);
        let chart = parse_pie(source, &header).unwrap();
        assert_eq!(chart.title.as_deref(), Some("Pets adopted"));
        assert_eq!(chart.slices.len(), 2);
        assert_eq!(chart.slices[1].value, 85.5);
        assert_eq!(chart.warnings.len(), 1);
        let page = render_pie(&chart, source);
        let paths = page
            .nodes
            .iter()
            .filter(|n| matches!(n, Node::Path { .. }))
            .count();
        assert_eq!(paths, 4, "two slices and two legend swatches");
    }

    #[test]
    fn front_matter_is_removed_for_parsers() {
        let source = "---\ntitle: Flow\n---\nflowchart TD\n  A --> B\n";
        assert_eq!(without_front_matter(source), "flowchart TD\n  A --> B\n");
        assert_eq!(without_front_matter("flowchart TD\n"), "flowchart TD\n");
        assert_eq!(
            without_front_matter("---\nunterminated\n"),
            "---\nunterminated\n"
        );
    }

    #[test]
    fn pie_without_slices_is_an_error() {
        let source = "pie\n  \"Nothing\" : 0\n";
        assert!(parse_pie(source, &read_header(source)).is_err());
    }

    #[test]
    fn single_slice_pie_is_a_full_circle() {
        let source = "pie\n  \"All\" : 1\n";
        let chart = parse_pie(source, &read_header(source)).unwrap();
        let page = render_pie(&chart, source);
        let Node::Path { d, .. } = &page.nodes[0] else {
            panic!("first node is the slice");
        };
        assert!(d.contains(" a "), "{d}");
    }

    #[test]
    fn unsupported_kinds_are_rejected_by_name() {
        let error = reject_unsupported("gantt").unwrap_err().to_string();
        assert!(error.contains("'gantt'"), "{error}");
        assert!(reject_unsupported("pie").is_ok());
    }

    #[test]
    fn class_diagram_relationships_and_members() {
        let source = "classDiagram\n  Animal <|-- Duck\n  Animal \"1\" *-- \"0..*\" Leg : has\n  class Duck[\"A #quot;duck#quot;\"] {\n    <<bird>>\n    +swim()\n    +quack()\n  }\n  Animal : +List~int~ ages\n  note for Duck \"can fly\"\n  Foo--Bar\n  Foo ..|> Animal : 名&#58称\n";
        let parsed = parse_class_diagram(source, &read_header(source));
        let ids: Vec<_> = parsed.graph.boxes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["Animal", "Duck", "Leg", "Foo", "Bar"]);
        let duck = &parsed.graph.boxes[1];
        assert_eq!(duck.name, "A \"duck\"");
        assert_eq!(duck.stereotype.as_deref(), Some("bird"));
        assert_eq!(duck.methods, ["+swim()", "+quack()"]);
        assert_eq!(parsed.graph.boxes[0].attributes, ["+List<int> ages"]);
        let relations = &parsed.graph.relations;
        assert_eq!(relations[0].left_end, End::Triangle);
        assert_eq!(relations[0].right_end, End::None);
        assert_eq!(relations[1].left_end, End::Diamond);
        assert_eq!(relations[1].left_note.as_deref(), Some("1"));
        assert_eq!(relations[1].right_note.as_deref(), Some("0..*"));
        assert_eq!(relations[1].label.as_deref(), Some("has"));
        // The `o` of `Foo` is not an aggregation mark.
        assert_eq!(relations[2].left, "Foo");
        assert_eq!(relations[2].left_end, End::None);
        assert!(relations[3].dashed);
        assert_eq!(relations[3].right_end, End::Triangle);
        assert_eq!(relations[3].label.as_deref(), Some("名:称"));
        assert_eq!(parsed.warnings, ["1 class diagram note(s) are not drawn"]);
    }

    #[test]
    fn er_diagram_relationships_and_attributes() {
        let source = "erDiagram\n  CUSTOMER ||--o{ ORDER : places\n  ORDER ||..|{ LINE-ITEM : contains\n  CUSTOMER {\n    string name PK\n    string email\n  }\n";
        let parsed = parse_er_diagram(source, &read_header(source));
        let ids: Vec<_> = parsed.graph.boxes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["CUSTOMER", "ORDER", "LINE-ITEM"]);
        assert_eq!(
            parsed.graph.boxes[0].attributes,
            ["string name PK", "string email"]
        );
        let first = &parsed.graph.relations[0];
        assert_eq!(first.label.as_deref(), Some("places"));
        assert_eq!(
            first.left_end,
            End::Crow {
                at_least_one: true,
                many: false
            }
        );
        assert_eq!(
            first.right_end,
            End::Crow {
                at_least_one: false,
                many: true
            }
        );
        assert!(parsed.graph.relations[1].dashed);
        assert!(parsed.warnings.is_empty());
    }

    #[test]
    fn a_cycle_of_classes_is_laid_out() {
        let source = "classDiagram\n  A --> B\n  B --> C\n  C --> A\n  A --> A : self\n  class D\n";
        let page = parse_class_diagram(source, &read_header(source)).render();
        assert!(page.width > 0.0 && page.height > 200.0);
        assert!(
            page.nodes
                .iter()
                .any(|node| matches!(node, Node::Text { runs, .. } if runs[0].text == "self"))
        );
    }

    #[test]
    fn state_terminals_become_start_and_end() {
        let source = "stateDiagram-v2\n  [*] --> Still\n  Still --> Moving\n  Moving --> [*]\n";
        let mut graph = super::super::parse_mermaid(source).unwrap();
        split_state_terminals(&mut graph);
        let ids: Vec<_> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
        assert!(
            ids.contains(&"[*]start") && ids.contains(&"[*]end"),
            "{ids:?}"
        );
        assert!(!ids.contains(&"[*]"));
    }
}
