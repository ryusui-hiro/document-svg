//! Reads HTML as it comes: tags left open, attributes without quotes.

use crate::document::html::decode_html_entities;

/// Elements in elements, past which the inner ones are laid flat.
const MAX_DEPTH: usize = 100;

#[derive(Clone, Debug, Default)]
pub(super) struct Node {
    /// In lower case.
    pub(super) element: String,
    attributes: Vec<(String, String)>,
    pub(super) children: Vec<Child>,
}

#[derive(Clone, Debug)]
pub(super) enum Child {
    Text(String),
    Node(Node),
}

impl Node {
    pub(super) fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(own, _)| own == name)
            .map(|(_, value)| value.as_str())
    }

    pub(super) fn nodes(&self) -> impl Iterator<Item = &Self> {
        self.children.iter().filter_map(|child| match child {
            Child::Node(node) => Some(node),
            Child::Text(_) => None,
        })
    }

    /// All the text in an element, as it stands.
    pub(super) fn text(&self) -> String {
        self.children
            .iter()
            .map(|child| match child {
                Child::Text(text) => text.clone(),
                Child::Node(node) => node.text(),
            })
            .collect()
    }
}

/// Reads at most `limit` elements and texts.
pub(super) fn parse(html: &str, limit: usize) -> Node {
    let mut open = vec![Node::default()];
    let mut rest = html;
    for _ in 0..limit {
        let Some(start) = rest.find('<') else {
            break;
        };
        push_text(&mut open, &rest[..start]);
        rest = &rest[start..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.split_once("-->").map_or("", |(_, after)| after);
            continue;
        }
        let Some(second) = rest[1..].chars().next() else {
            break;
        };
        if matches!(second, '!' | '?') {
            rest = rest.split_once('>').map_or("", |(_, after)| after);
            continue;
        }
        if second != '/' && !second.is_ascii_alphabetic() {
            push_text(&mut open, "<");
            rest = &rest[1..];
            continue;
        }
        let end = tag_end(rest);
        let tag = &rest[1..end];
        rest = rest.get(end + 1..).unwrap_or_default();
        if let Some(name) = tag.strip_prefix('/') {
            close(&mut open, &name.trim().to_ascii_lowercase());
            continue;
        }
        let (node, is_closed) = read_tag(tag);
        let name = node.element.clone();
        make_room(&mut open, &name);
        if matches!(name.as_str(), "script" | "style" | "title" | "xml") {
            let end = if is_closed { 0 } else { raw_end(rest, &name) };
            if name == "style" {
                let mut node = node;
                node.children.push(Child::Text(rest[..end].to_owned()));
                add(&mut open, node);
            }
            rest = &rest[end..];
            continue;
        }
        if is_closed || is_void(&name) || open.len() >= MAX_DEPTH {
            add(&mut open, node);
        } else {
            open.push(node);
        }
    }
    push_text(&mut open, rest);
    while open.len() > 1 {
        close_last(&mut open);
    }
    open.pop().unwrap_or_default()
}

/// Where the text of an element that holds no others ends.
fn raw_end(text: &str, name: &str) -> usize {
    text.match_indices("</")
        .map(|(at, _)| at)
        .find(|at| {
            text.as_bytes()
                .get(at + 2..at + 2 + name.len())
                .is_some_and(|own| own.eq_ignore_ascii_case(name.as_bytes()))
        })
        .unwrap_or(text.len())
}

fn add(open: &mut [Node], node: Node) {
    if let Some(parent) = open.last_mut() {
        parent.children.push(Child::Node(node));
    }
}

fn push_text(open: &mut [Node], text: &str) {
    if let Some(parent) = open.last_mut()
        && !text.is_empty()
    {
        parent
            .children
            .push(Child::Text(decode_html_entities(text)));
    }
}

fn close_last(open: &mut Vec<Node>) {
    if let Some(node) = open.pop() {
        add(open, node);
    }
}

/// Closes the innermost element of that name, and what is open in it, unless
/// it stands outside the cell.
fn close(open: &mut Vec<Node>, name: &str) {
    let in_cell = !matches!(
        name,
        "table" | "tr" | "td" | "th" | "tbody" | "thead" | "tfoot" | "body" | "html"
    );
    let found = open
        .iter()
        .skip(1)
        .rev()
        .take_while(|node| !(in_cell && matches!(node.element.as_str(), "td" | "th")))
        .position(|node| node.element == name);
    if let Some(above) = found {
        for _ in 0..=above {
            close_last(open);
        }
    }
}

/// Closes what the start of an element ends without a tag of its own.
fn make_room(open: &mut Vec<Node>, name: &str) {
    let (ends, within): (&[&str], &[&str]) = match name {
        "li" => (&["li"], &["ul", "ol", "table"]),
        "dt" | "dd" => (&["dt", "dd"], &["dl", "table"]),
        "td" | "th" => (&["td", "th"], &["tr", "table"]),
        "tr" => (&["tr"], &["table"]),
        "tbody" | "thead" | "tfoot" => (&["tbody", "thead", "tfoot"], &["table"]),
        "option" => (&["option"], &["select"]),
        "p" | "div" | "table" | "ul" | "ol" | "dl" | "pre" | "hr" | "blockquote" | "h1" | "h2"
        | "h3" | "h4" | "h5" | "h6" | "form" | "center" | "address" | "section" | "article"
        | "header" | "footer" => (&["p"], &["td", "th", "table", "li", "div"]),
        _ => return,
    };
    let found = open
        .iter()
        .skip(1)
        .rev()
        .take_while(|node| !within.contains(&node.element.as_str()))
        .position(|node| ends.contains(&node.element.as_str()));
    if let Some(above) = found {
        for _ in 0..=above {
            close_last(open);
        }
    }
}

fn is_void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "basefont"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Where the tag at the start of `text` ends: a `>` outside quotes.
fn tag_end(text: &str) -> usize {
    let mut quote = None;
    let mut after_equals = false;
    for (at, character) in text.char_indices() {
        match (quote, character) {
            (Some(open), _) if open == character => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') if after_equals => quote = Some(character),
            (None, '>') => return at,
            _ => {}
        }
        after_equals = character == '=' || (after_equals && character.is_whitespace());
    }
    text.len()
}

/// The name and the attributes of a tag, and whether it ends itself.
fn read_tag(tag: &str) -> (Node, bool) {
    let (tag, is_closed) = match tag.trim_end().strip_suffix('/') {
        Some(tag) => (tag, true),
        None => (tag, false),
    };
    let end = tag.find(char::is_whitespace).unwrap_or(tag.len());
    let mut node = Node {
        element: tag[..end].to_ascii_lowercase(),
        ..Node::default()
    };
    let mut rest = tag[end..].trim_start();
    while !rest.is_empty() {
        let end = rest
            .find(|character: char| character == '=' || character.is_whitespace())
            .unwrap_or(rest.len());
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after
                .chars()
                .next()
                .filter(|first| matches!(first, '"' | '\''));
            (value, rest) = match quote {
                Some(quote) => after[1..].split_once(quote).unwrap_or((&after[1..], "")),
                None => after.split_at(after.find(char::is_whitespace).unwrap_or(after.len())),
            };
            rest = rest.trim_start();
        } else if name.is_empty() {
            break;
        }
        if !name.is_empty() && node.attribute(&name).is_none() {
            node.attributes.push((name, decode_html_entities(value)));
        }
    }
    (node, is_closed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(node: &Node) -> String {
        let inner: String = node
            .children
            .iter()
            .map(|child| match child {
                Child::Text(text) => text.trim().to_owned(),
                Child::Node(node) => outline(node),
            })
            .collect();
        format!("{}({inner})", node.element)
    }

    #[test]
    fn closes_what_the_page_leaves_open() {
        let tree = parse(
            "<table><tr><td>a<td><p>b<tr><td>c</table><ul><li>1<li>2<ul><li>3</ul></ul><p>x<p>y",
            1_000,
        );
        assert_eq!(
            outline(&tree),
            "(table(tr(td(a)td(p(b)))tr(td(c)))ul(li(1)li(2ul(li(3))))p(x)p(y))"
        );
    }

    #[test]
    fn reads_attributes_entities_and_raw_text() {
        let tree = parse(
            "<!-- <b> --><style>a > b { }</style><IMG SRC=x.png alt='a > b' hidden>1 < 2 &amp; 3<br/>",
            1_000,
        );
        let image = tree.nodes().nth(1).unwrap();
        assert_eq!(image.attribute("src"), Some("x.png"));
        assert_eq!(image.attribute("alt"), Some("a > b"));
        assert_eq!(image.attribute("hidden"), Some(""));
        assert_eq!(tree.nodes().next().unwrap().text(), "a > b { }");
        assert!(tree.text().ends_with("1 < 2 & 3"));
        assert_eq!(tree.nodes().last().unwrap().element, "br");
    }
}
