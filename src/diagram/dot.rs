//! Graphviz DOT parser.
//!
//! Reads the DOT language as Graphviz documents it: `graph` and `digraph`
//! (optionally `strict`), node, edge and attribute statements, nested and
//! anonymous subgraphs, subgraphs as edge ends, ports, `ID = ID` statements,
//! quoted IDs with escapes and `+` concatenation, HTML IDs, and `//`, `/* */`
//! and `#` comments. Layout attributes are not drawn; only what a
//! [`DiagramGraph`] holds (labels, shapes, edges) is kept.

use std::collections::HashMap;

use super::{DiagramEdge, DiagramGraph, DiagramNode, NodeShape};
use crate::error::Result;

/// Subgraphs nested deeper than this are read into the subgraph that holds
/// them, so a hostile file of opening braces cannot exhaust the stack.
const MAX_SUBGRAPH_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq)]
enum Token {
    /// An ID. `quoted` is true for quoted and HTML IDs, which are never
    /// keywords.
    Id {
        text: String,
        quoted: bool,
    },
    Punct(char),
    /// `->` or `--`.
    EdgeOp,
}

fn is_punct(c: char) -> bool {
    matches!(c, '{' | '}' | '[' | ']' | ';' | ',' | '=' | ':')
}

fn tokenize(source: &str) -> Vec<Token> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut at_line_start = true;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            at_line_start = true;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let line_start = std::mem::replace(&mut at_line_start, false);
        // A line that starts with `#` is C preprocessor output and is skipped.
        if c == '#' && line_start {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        if c == '-' && matches!(chars.get(i + 1), Some('>') | Some('-')) {
            tokens.push(Token::EdgeOp);
            i += 2;
            continue;
        }
        if is_punct(c) {
            tokens.push(Token::Punct(c));
            i += 1;
            continue;
        }
        if c == '"' {
            i += 1;
            let mut text = String::new();
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    match chars[i + 1] {
                        '"' => text.push('"'),
                        // A backslash before a line break continues the line.
                        '\n' => {}
                        '\r' if chars.get(i + 2) == Some(&'\n') => i += 1,
                        // Other escapes (`\n`, `\l`, `\N`, ...) are kept for
                        // the label to read.
                        other => {
                            text.push('\\');
                            text.push(other);
                        }
                    }
                    i += 2;
                    continue;
                }
                text.push(chars[i]);
                i += 1;
            }
            i += 1;
            // `"a" + "b"` is one ID.
            if let Some(Token::Id {
                text: previous,
                quoted: true,
            }) = concatenation_target(&mut tokens)
            {
                previous.push_str(&text);
            } else {
                tokens.push(Token::Id { text, quoted: true });
            }
            continue;
        }
        if c == '<' {
            i += 1;
            let mut depth = 1;
            let mut text = String::new();
            while i < chars.len() {
                match chars[i] {
                    '<' => depth += 1,
                    '>' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                text.push(chars[i]);
                i += 1;
            }
            i += 1;
            tokens.push(Token::Id {
                text: html_text(&text),
                quoted: true,
            });
            continue;
        }
        // An unquoted ID. Anything that is not whitespace, punctuation, a
        // quote or the start of an edge operator or comment belongs to it,
        // so malformed names such as `a/b` still read as one node.
        let mut text = String::new();
        while i < chars.len() {
            let ch = chars[i];
            if ch.is_whitespace() || is_punct(ch) || ch == '"' || ch == '<' {
                break;
            }
            if ch == '-' && matches!(chars.get(i + 1), Some('>') | Some('-')) {
                break;
            }
            if ch == '/' && matches!(chars.get(i + 1), Some('/') | Some('*')) {
                break;
            }
            text.push(ch);
            i += 1;
        }
        if text.is_empty() {
            // A lone character that starts nothing else (such as `>`).
            text.push(c);
            i += 1;
        }
        tokens.push(Token::Id {
            text,
            quoted: false,
        });
    }
    tokens
}

/// When the last two tokens are a quoted ID and a bare `+`, drops the `+` and
/// returns the quoted ID so that the next quoted string joins it.
fn concatenation_target(tokens: &mut Vec<Token>) -> Option<&mut Token> {
    let n = tokens.len();
    if n >= 2
        && matches!(&tokens[n - 1], Token::Id { text, quoted: false } if text == "+")
        && matches!(&tokens[n - 2], Token::Id { quoted: true, .. })
    {
        tokens.pop();
        return tokens.last_mut();
    }
    None
}

/// The text of an HTML-like label: tags dropped, `<br/>` read as a space and
/// the predefined entities decoded.
fn html_text(html: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let name = tag.trim_start_matches('/').trim().to_ascii_lowercase();
                if name.starts_with("br") && !text.ends_with(' ') {
                    text.push(' ');
                }
            }
            _ if in_tag => tag.push(ch),
            _ => text.push(ch),
        }
    }
    let text = text
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

type Attributes = HashMap<String, String>;

#[derive(Default)]
struct NodeEntry {
    attributes: Attributes,
}

struct Parser {
    tokens: Vec<Token>,
    position: usize,
    graph_name: String,
    nodes: HashMap<String, NodeEntry>,
    node_order: Vec<String>,
    edges: Vec<DiagramEdge>,
    /// Braces opened past [`MAX_SUBGRAPH_DEPTH`] that are still to close.
    flattened_braces: usize,
}

/// Defaults set by `node [...]` and `edge [...]`, which a subgraph inherits
/// and may change for itself.
#[derive(Clone, Default)]
struct Scope {
    node_defaults: Attributes,
    edge_defaults: Attributes,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    fn peek_at(&self, offset: usize) -> Option<&Token> {
        self.tokens.get(self.position + offset)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.position).cloned();
        if token.is_some() {
            self.position += 1;
        }
        token
    }

    fn at_punct(&self, c: char) -> bool {
        self.peek() == Some(&Token::Punct(c))
    }

    fn at_keyword(&self, keyword: &str) -> bool {
        is_keyword(self.peek(), keyword)
    }

    /// Reads the statements of a graph or subgraph body up to its closing
    /// brace (or the end of the file) and returns the nodes it names.
    fn statements(&mut self, scope: &mut Scope, depth: usize) -> Vec<String> {
        let mut named = Vec::new();
        while let Some(token) = self.peek() {
            match token {
                Token::Punct('}') => {
                    self.position += 1;
                    if self.flattened_braces > 0 {
                        self.flattened_braces -= 1;
                        continue;
                    }
                    break;
                }
                Token::Punct(';') | Token::Punct(',') => self.position += 1,
                _ => {
                    let before = self.position;
                    self.statement(scope, depth, &mut named);
                    if self.position == before {
                        // A token no statement starts with (a stray `]` or
                        // `=`): skip it so the scan always moves on.
                        self.position += 1;
                    }
                }
            }
        }
        named
    }

    fn statement(&mut self, scope: &mut Scope, depth: usize, named: &mut Vec<String>) {
        // `graph [...]`, `node [...]`, `edge [...]`
        for keyword in ["graph", "node", "edge"] {
            if self.at_keyword(keyword) && self.peek_at(1) == Some(&Token::Punct('[')) {
                self.position += 1;
                let attributes = self.attribute_lists();
                match keyword {
                    "node" => scope.node_defaults.extend(attributes),
                    "edge" => scope.edge_defaults.extend(attributes),
                    _ => {}
                }
                return;
            }
        }
        // `ID = ID` sets a graph attribute.
        if matches!(self.peek(), Some(Token::Id { .. }))
            && self.peek_at(1) == Some(&Token::Punct('='))
        {
            self.position += 2;
            if matches!(self.peek(), Some(Token::Id { .. })) {
                self.position += 1;
            }
            return;
        }

        let Some(first) = self.edge_end(scope, depth, named) else {
            return;
        };
        if self.peek() != Some(&Token::EdgeOp) {
            // A node statement (or a subgraph on its own).
            if let EdgeEnd::Node(id) = &first {
                let attributes = self.attribute_lists();
                self.declare_node(id, scope, named);
                if let Some(entry) = self.nodes.get_mut(id) {
                    entry.attributes.extend(attributes);
                }
            }
            return;
        }

        let mut ends = vec![first];
        while self.peek() == Some(&Token::EdgeOp) {
            self.position += 1;
            match self.edge_end(scope, depth, named) {
                Some(end) => ends.push(end),
                None => break,
            }
        }
        let mut attributes = scope.edge_defaults.clone();
        attributes.extend(self.attribute_lists());
        let label = attributes
            .get("label")
            .map(|label| self.label_text(label, None));
        for pair in ends.windows(2) {
            for from in pair[0].nodes() {
                for to in pair[1].nodes() {
                    self.edges.push(DiagramEdge {
                        from: from.clone(),
                        to: to.clone(),
                        label: label.clone(),
                    });
                }
            }
        }
    }

    /// Reads a node ID (with any port) or a subgraph.
    fn edge_end(
        &mut self,
        scope: &Scope,
        depth: usize,
        named: &mut Vec<String>,
    ) -> Option<EdgeEnd> {
        if self.at_keyword("subgraph") || self.at_punct('{') {
            if self.at_keyword("subgraph") {
                self.position += 1;
                if matches!(self.peek(), Some(Token::Id { .. })) {
                    self.position += 1;
                }
            }
            if !self.at_punct('{') {
                // `subgraph name` with no body names no nodes.
                return Some(EdgeEnd::Subgraph(Vec::new()));
            }
            self.position += 1;
            if depth >= MAX_SUBGRAPH_DEPTH {
                // Read the body as part of the enclosing one.
                self.flattened_braces += 1;
                return Some(EdgeEnd::Subgraph(Vec::new()));
            }
            let mut inner_scope = scope.clone();
            let inner = self.statements(&mut inner_scope, depth + 1);
            for id in &inner {
                if !named.contains(id) {
                    named.push(id.clone());
                }
            }
            return Some(EdgeEnd::Subgraph(inner));
        }
        let Some(Token::Id { text, .. }) = self.peek().cloned() else {
            return None;
        };
        self.position += 1;
        // `node:port` and `node:port:compass` name the node.
        while self.at_punct(':') {
            self.position += 1;
            if matches!(self.peek(), Some(Token::Id { .. })) {
                self.position += 1;
            }
        }
        self.declare_node(&text, scope, named);
        Some(EdgeEnd::Node(text))
    }

    fn declare_node(&mut self, id: &str, scope: &Scope, named: &mut Vec<String>) {
        if !self.nodes.contains_key(id) {
            self.nodes.insert(
                id.to_string(),
                NodeEntry {
                    attributes: scope.node_defaults.clone(),
                },
            );
            self.node_order.push(id.to_string());
        }
        if !named.iter().any(|name| name == id) {
            named.push(id.to_string());
        }
    }

    /// Reads `[a=b, c=d][e=f]`. A key without a value reads as `true`.
    fn attribute_lists(&mut self) -> Attributes {
        let mut attributes = Attributes::new();
        while self.at_punct('[') {
            self.position += 1;
            loop {
                match self.next() {
                    None | Some(Token::Punct(']')) => break,
                    Some(Token::Id { text: key, .. }) => {
                        if self.at_punct('=') {
                            self.position += 1;
                            if let Some(Token::Id { text: value, .. }) = self.peek().cloned() {
                                self.position += 1;
                                attributes.insert(key, value);
                            }
                        } else {
                            attributes.insert(key, "true".to_string());
                        }
                    }
                    Some(_) => {}
                }
            }
        }
        attributes
    }

    /// A label as it is drawn: `\N` is the node's name, `\G` the graph's, and
    /// the line-break escapes `\n`, `\l` and `\r` become spaces because labels
    /// are drawn on one line.
    fn label_text(&self, label: &str, node: Option<&str>) -> String {
        let mut text = String::new();
        let mut chars = label.chars();
        while let Some(ch) = chars.next() {
            if ch != '\\' {
                text.push(ch);
                continue;
            }
            match chars.next() {
                Some('n' | 'l' | 'r') => text.push(' '),
                Some('N') => text.push_str(node.unwrap_or_default()),
                Some('G') => text.push_str(&self.graph_name),
                Some('E' | 'H' | 'T') => {}
                Some('\\') => text.push('\\'),
                Some(other) => {
                    text.push('\\');
                    text.push(other);
                }
                None => text.push('\\'),
            }
        }
        text.trim().to_string()
    }
}

enum EdgeEnd {
    Node(String),
    Subgraph(Vec<String>),
}

impl EdgeEnd {
    fn nodes(&self) -> &[String] {
        match self {
            EdgeEnd::Node(id) => std::slice::from_ref(id),
            EdgeEnd::Subgraph(ids) => ids,
        }
    }
}

fn is_keyword(token: Option<&Token>, keyword: &str) -> bool {
    matches!(token, Some(Token::Id { text, quoted: false }) if text.eq_ignore_ascii_case(keyword))
}

/// Whether the text opens like a DOT graph: optional comments, then
/// `[strict] (graph|digraph) [ID] {`. Mermaid's `graph TD` never has a brace
/// straight after the direction.
pub(crate) fn looks_like_dot(source: &str) -> bool {
    let tokens = tokenize(source.get(..source.len().min(4096)).unwrap_or(source));
    let mut index = 0;
    if is_keyword(tokens.get(index), "strict") {
        index += 1;
    }
    if !(is_keyword(tokens.get(index), "graph") || is_keyword(tokens.get(index), "digraph")) {
        return false;
    }
    index += 1;
    if matches!(tokens.get(index), Some(Token::Id { .. })) {
        index += 1;
    }
    tokens.get(index) == Some(&Token::Punct('{'))
}

/// Parses the first graph in a DOT file.
pub fn parse_dot(source: &str) -> Result<DiagramGraph> {
    let tokens = tokenize(source);
    let mut position = 0;
    // Skip anything before the graph header.
    while position < tokens.len()
        && !is_keyword(tokens.get(position), "graph")
        && !is_keyword(tokens.get(position), "digraph")
    {
        position += 1;
    }
    let mut graph = DiagramGraph {
        is_directed: true,
        raw_source: source.to_string(),
        ..Default::default()
    };
    if position >= tokens.len() {
        return Ok(graph);
    }
    graph.is_directed = is_keyword(tokens.get(position), "digraph");
    position += 1;
    let mut graph_name = String::new();
    if let Some(Token::Id { text, .. }) = tokens.get(position) {
        graph_name.clone_from(text);
        graph.title = Some(text.clone());
        position += 1;
    }
    if tokens.get(position) == Some(&Token::Punct('{')) {
        position += 1;
    }

    let mut parser = Parser {
        tokens,
        position,
        graph_name,
        nodes: HashMap::new(),
        node_order: Vec::new(),
        edges: Vec::new(),
        flattened_braces: 0,
    };
    let mut scope = Scope::default();
    parser.statements(&mut scope, 0);

    for id in &parser.node_order {
        let attributes = &parser.nodes[id].attributes;
        let label = attributes
            .get("label")
            .map(|label| parser.label_text(label, Some(id)))
            .unwrap_or_else(|| id.clone());
        let shape = match attributes
            .get("shape")
            .map(|shape| shape.to_ascii_lowercase())
        {
            None => NodeShape::Rounded,
            Some(shape) => match shape.as_str() {
                "circle" | "ellipse" | "oval" | "doublecircle" | "point" => NodeShape::Circle,
                "diamond" | "mdiamond" => NodeShape::Diamond,
                "cylinder" => NodeShape::Cylinder,
                "rounded" => NodeShape::Rounded,
                _ => NodeShape::Box,
            },
        };
        graph.nodes.push(DiagramNode {
            id: id.clone(),
            label,
            shape,
            x: 0.0,
            y: 0.0,
            width: 120.0,
            height: 44.0,
        });
    }
    graph.nodes.sort_by(|a, b| a.id.cmp(&b.id));
    graph.edges = parser.edges;
    Ok(graph)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(graph: &DiagramGraph) -> Vec<&str> {
        graph.nodes.iter().map(|node| node.id.as_str()).collect()
    }

    fn edges(graph: &DiagramGraph) -> Vec<(&str, &str)> {
        graph
            .edges
            .iter()
            .map(|edge| (edge.from.as_str(), edge.to.as_str()))
            .collect()
    }

    #[test]
    fn reads_undirected_graphs() {
        let graph = parse_dot("graph G { a -- b; b -- c }").unwrap();
        assert!(!graph.is_directed);
        assert_eq!(ids(&graph), ["a", "b", "c"]);
        assert_eq!(edges(&graph), [("a", "b"), ("b", "c")]);
        assert!(looks_like_dot("graph G { a -- b }"));
        assert!(looks_like_dot("/* c */\n# 1 \"x\"\nstrict graph {\n a }"));
        assert!(!looks_like_dot("graph TD\n  A{Decision} --> B"));
        assert!(!looks_like_dot("graph LR; A-->B"));
    }

    #[test]
    fn attribute_statements_make_no_nodes() {
        let graph = parse_dot(
            "digraph G {\n rankdir=LR;\n graph [splines=ortho];\n node [shape=box];\n edge [color=red];\n a -> b;\n}",
        )
        .unwrap();
        assert_eq!(ids(&graph), ["a", "b"]);
        assert!(graph.nodes.iter().all(|node| node.shape == NodeShape::Box));
    }

    #[test]
    fn reads_statements_after_a_subgraph() {
        let graph = parse_dot(
            "digraph { subgraph cluster_x { label=\"X\"; a -> b } b -> c; { rank=same; d e } }",
        )
        .unwrap();
        assert_eq!(ids(&graph), ["a", "b", "c", "d", "e"]);
        assert_eq!(edges(&graph), [("a", "b"), ("b", "c")]);
    }

    #[test]
    fn subgraphs_as_edge_ends_join_every_node() {
        let graph = parse_dot("digraph { a -> {b c}; {d e} -> f }").unwrap();
        assert_eq!(
            edges(&graph),
            [("a", "b"), ("a", "c"), ("d", "f"), ("e", "f")]
        );
    }

    #[test]
    fn reads_comments_quotes_ports_and_html_labels() {
        let source = r#"
            // line comment
            # preprocessor line
            /* block
               comment */
            digraph "my graph" {
              "say \"hi\"" -> b:p1:n [label="x" + "y"];
              b [label=<<b>Bold</b> &amp; plain>];
              c [label="\N\nnext"];
              d [label=line\lnext]
            }
        "#;
        let graph = parse_dot(source).unwrap();
        assert_eq!(graph.title.as_deref(), Some("my graph"));
        assert_eq!(ids(&graph), ["b", "c", "d", "say \"hi\""]);
        assert_eq!(edges(&graph), [("say \"hi\"", "b")]);
        assert_eq!(graph.edges[0].label.as_deref(), Some("xy"));
        let label = |id: &str| {
            graph
                .nodes
                .iter()
                .find(|n| n.id == id)
                .unwrap()
                .label
                .clone()
        };
        assert_eq!(label("b"), "Bold & plain");
        assert_eq!(label("c"), "c next");
    }

    #[test]
    fn node_defaults_belong_to_their_subgraph() {
        let graph =
            parse_dot("digraph { node [shape=box]; a; subgraph s { node [shape=circle]; b } c }")
                .unwrap();
        let shape = |id: &str| graph.nodes.iter().find(|n| n.id == id).unwrap().shape;
        assert_eq!(shape("a"), NodeShape::Box);
        assert_eq!(shape("b"), NodeShape::Circle);
        assert_eq!(shape("c"), NodeShape::Box);
    }

    #[test]
    fn keywords_are_case_insensitive_and_malformed_input_still_parses() {
        let graph =
            parse_dot("DiGraph G { Node [shape=diamond]; a/b -> c; x [width=-1] }").unwrap();
        assert_eq!(ids(&graph), ["a/b", "c", "x"]);
        assert!(
            graph
                .nodes
                .iter()
                .all(|node| node.shape == NodeShape::Diamond)
        );
        let deep = format!("digraph {{ {} a }}", "{".repeat(10_000));
        assert_eq!(ids(&parse_dot(&deep).unwrap()), ["a"]);
    }
}
