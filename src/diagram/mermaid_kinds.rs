//! Mermaid diagram types beyond flowcharts and sequence diagrams.
//!
//! A Mermaid file names its diagram type on the first meaningful line, after
//! optional YAML front matter (`---` … `---`) and `%%` comments. This module
//! finds that keyword, draws pie charts, turns class, state and ER diagrams
//! into the shared node-and-edge graph, and rejects the types docsvg cannot
//! draw instead of laying them out as a meaningless flowchart.

use std::collections::HashMap;

use crate::error::{Error, Result};
use crate::ir::{IDENTITY, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun};

use super::{DiagramEdge, DiagramGraph, DiagramNode, NodeShape};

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

/// Class diagram relationship arrows, longest first so `<|--` wins over `--`.
const CLASS_ARROWS: &[&str] = &[
    "<|--", "--|>", "<|..", "..|>", "*--", "--*", "o--", "--o", "<--", "-->", "<..", "..>", "--",
    "..",
];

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

/// Removes quoted cardinality labels such as `"1"` or `"many"` around a class name.
fn strip_cardinality(token: &str) -> String {
    let mut out = String::new();
    let mut in_quote = false;
    for c in token.chars() {
        if c == '"' {
            in_quote = !in_quote;
        } else if !in_quote {
            out.push(c);
        }
    }
    out.trim().to_string()
}

/// A diagram turned into the shared graph, with notes on what was left out.
pub(crate) struct ParsedGraph {
    pub graph: DiagramGraph,
    pub warnings: Vec<String>,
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

fn finish_graph(
    raw_source: &str,
    title: Option<String>,
    order: Vec<String>,
    labels: HashMap<String, (String, NodeShape)>,
    edges: Vec<DiagramEdge>,
) -> DiagramGraph {
    let nodes = order
        .iter()
        .map(|id| {
            let (label, shape) = labels
                .get(id)
                .cloned()
                .unwrap_or_else(|| (id.clone(), NodeShape::Box));
            graph_node(id, &label, shape)
        })
        .collect();
    DiagramGraph {
        title,
        is_directed: true,
        nodes,
        edges,
        raw_source: raw_source.to_string(),
    }
}

fn remember(
    order: &mut Vec<String>,
    labels: &mut HashMap<String, (String, NodeShape)>,
    id: &str,
    shape: NodeShape,
) {
    if id.is_empty() {
        return;
    }
    if !labels.contains_key(id) {
        order.push(id.to_string());
        labels.insert(id.to_string(), (id.to_string(), shape));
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

/// Parses a `classDiagram` into classes and relationships.
pub(crate) fn parse_class_diagram(source: &str, header: &MermaidHeader) -> ParsedGraph {
    let mut order = Vec::new();
    let mut labels: HashMap<String, (String, NodeShape)> = HashMap::new();
    let mut edges = Vec::new();
    let mut members = 0usize;
    let mut notes = 0usize;
    let mut in_body = 0usize;

    for line in body_lines(source) {
        if in_body > 0 {
            if line.contains('}') {
                in_body -= 1;
            } else {
                members += 1;
            }
            continue;
        }
        if line.starts_with("direction ")
            || line.starts_with("style ")
            || line.starts_with("classDef ")
            || line.starts_with("cssClass ")
            || line.starts_with("click ")
            || line.starts_with("link ")
            || line.starts_with("callback ")
        {
            continue;
        }
        if line.starts_with("note") {
            notes += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix("class ") {
            let rest = rest.trim();
            let (name_part, opens_body) = match rest.find('{') {
                Some(pos) => (&rest[..pos], !rest[pos..].contains('}')),
                None => (rest, false),
            };
            let name_part = name_part.trim();
            let (id, label) = match name_part.find('[') {
                Some(open) => {
                    let id = clean_name(&name_part[..open]);
                    let label = name_part[open + 1..]
                        .trim_end_matches(']')
                        .trim()
                        .trim_matches('"')
                        .to_string();
                    (id, label)
                }
                None => {
                    let id = clean_name(name_part.split_whitespace().next().unwrap_or(""));
                    (id.clone(), id)
                }
            };
            remember(&mut order, &mut labels, &id, NodeShape::Box);
            if let Some(entry) = labels.get_mut(&id) {
                entry.0 = label;
            }
            if opens_body {
                in_body += 1;
            }
            continue;
        }

        // `ClassName : +member` adds a member to an existing class.
        let relationship = CLASS_ARROWS
            .iter()
            .filter_map(|arrow| line.find(arrow).map(|pos| (pos, *arrow)))
            .min_by_key(|(pos, arrow)| (*pos, std::cmp::Reverse(arrow.len())));
        let Some((pos, arrow)) = relationship else {
            if let Some((name, _)) = line.split_once(':') {
                let id = clean_name(name);
                if !id.contains(char::is_whitespace) {
                    remember(&mut order, &mut labels, &id, NodeShape::Box);
                    members += 1;
                }
            } else if !line.contains(char::is_whitespace) && line != "}" {
                remember(&mut order, &mut labels, &clean_name(line), NodeShape::Box);
            }
            continue;
        };

        let left = &line[..pos];
        let after = &line[pos + arrow.len()..];
        let (right, label) = match after.split_once(':') {
            Some((right, label)) => (
                right,
                Some(label.trim().to_string()).filter(|l| !l.is_empty()),
            ),
            None => (after, None),
        };
        let left_id = clean_name(&strip_cardinality(left));
        let right_id = clean_name(&strip_cardinality(right));
        if left_id.is_empty() || right_id.is_empty() {
            continue;
        }
        remember(&mut order, &mut labels, &left_id, NodeShape::Box);
        remember(&mut order, &mut labels, &right_id, NodeShape::Box);
        // Draw the arrow from the specialised class to the general one, as
        // UML does: `Animal <|-- Duck` points from Duck to Animal.
        let points_left =
            arrow.starts_with('<') || arrow.starts_with('*') || arrow.starts_with('o');
        let (from, to) = if points_left {
            (right_id, left_id)
        } else {
            (left_id, right_id)
        };
        edges.push(DiagramEdge { from, to, label });
    }

    let mut warnings = Vec::new();
    if members > 0 {
        warnings.push(format!(
            "{members} class member line(s) are not drawn; classes are shown by name with their relationships"
        ));
    }
    if notes > 0 {
        warnings.push(format!("{notes} class diagram note(s) are not drawn"));
    }
    warnings.push(
        "class diagram relationship kinds (inheritance, composition, aggregation, dependency) are all drawn as plain arrows"
            .to_string(),
    );
    ParsedGraph {
        graph: finish_graph(source, header.title.clone(), order, labels, edges),
        warnings,
    }
}

/// Parses an `erDiagram` into entities and relationships.
pub(crate) fn parse_er_diagram(source: &str, header: &MermaidHeader) -> ParsedGraph {
    let mut order = Vec::new();
    let mut labels: HashMap<String, (String, NodeShape)> = HashMap::new();
    let mut edges = Vec::new();
    let mut attributes = 0usize;
    let mut in_body = false;

    for line in body_lines(source) {
        if in_body {
            if line.contains('}') {
                in_body = false;
            } else {
                attributes += 1;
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
            let left = clean_name(&line[..start]);
            let after = &line[end..];
            let (right, label) = match after.split_once(':') {
                Some((right, label)) => (
                    right,
                    Some(label.trim().trim_matches('"').to_string()).filter(|l| !l.is_empty()),
                ),
                None => (after, None),
            };
            let right = clean_name(right);
            if left.is_empty() || right.is_empty() {
                continue;
            }
            remember(&mut order, &mut labels, &left, NodeShape::Box);
            remember(&mut order, &mut labels, &right, NodeShape::Box);
            let cardinality = line[start..end].to_string();
            let label = Some(match label {
                Some(label) => format!("{label} ({cardinality})"),
                None => cardinality,
            });
            edges.push(DiagramEdge {
                from: left,
                to: right,
                label,
            });
            continue;
        }
        if let Some(pos) = line.find('{') {
            let name = line[..pos].trim();
            let (id, label) = match name.find('[') {
                Some(open) => (
                    clean_name(&name[..open]),
                    name[open + 1..]
                        .trim_end_matches(']')
                        .trim()
                        .trim_matches('"')
                        .to_string(),
                ),
                None => (clean_name(name), clean_name(name)),
            };
            remember(&mut order, &mut labels, &id, NodeShape::Box);
            if let Some(entry) = labels.get_mut(&id) {
                entry.0 = label;
            }
            in_body = !line[pos..].contains('}');
            continue;
        }
        if !line.contains(char::is_whitespace) {
            remember(&mut order, &mut labels, &clean_name(line), NodeShape::Box);
        }
    }

    let mut warnings = Vec::new();
    if attributes > 0 {
        warnings.push(format!(
            "{attributes} entity attribute line(s) are not drawn; entities are shown by name"
        ));
    }
    warnings.push(
        "ER cardinality is written on each relationship label instead of crow's-foot markers"
            .to_string(),
    );
    ParsedGraph {
        graph: finish_graph(source, header.title.clone(), order, labels, edges),
        warnings,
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
        let source = "classDiagram\n  Animal <|-- Duck\n  Animal \"1\" *-- \"many\" Leg : has\n  class Duck {\n    +swim()\n    +quack()\n  }\n  Animal : +int age\n  note for Duck \"can fly\"\n";
        let parsed = parse_class_diagram(source, &read_header(source));
        let ids: Vec<_> = parsed.graph.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["Animal", "Duck", "Leg"]);
        assert_eq!(parsed.graph.edges.len(), 2);
        assert_eq!(parsed.graph.edges[0].from, "Duck");
        assert_eq!(parsed.graph.edges[0].to, "Animal");
        assert_eq!(parsed.graph.edges[1].label.as_deref(), Some("has"));
        assert!(
            parsed
                .warnings
                .iter()
                .any(|w| w.starts_with("3 class member")),
            "{:?}",
            parsed.warnings
        );
        assert!(parsed.warnings.iter().any(|w| w.contains("note")));
    }

    #[test]
    fn er_diagram_relationships_and_attributes() {
        let source = "erDiagram\n  CUSTOMER ||--o{ ORDER : places\n  ORDER ||--|{ LINE-ITEM : contains\n  CUSTOMER {\n    string name\n    string email\n  }\n";
        let parsed = parse_er_diagram(source, &read_header(source));
        let ids: Vec<_> = parsed.graph.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["CUSTOMER", "ORDER", "LINE-ITEM"]);
        assert_eq!(
            parsed.graph.edges[0].label.as_deref(),
            Some("places (||--o{)")
        );
        assert!(
            parsed
                .warnings
                .iter()
                .any(|w| w.starts_with("2 entity attribute"))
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
