//! `/ActualText` on marked content (ISO 32000-1, 14.9.4): the text a whole
//! marked sequence stands for, such as the letters of a ligature or the
//! minus sign drawn with a hyphen. It is recorded on the nodes the sequence
//! drew, for text extraction; the drawing stays as the file has it.

use lopdf::Dictionary;

use crate::ir::Node;
use crate::pdf::{ActualTextSequence, Interpreter, MAX_PDF_PAGE_TEXT_BYTES};

impl Interpreter<'_, '_> {
    /// The `/ActualText` of a sequence's properties, or why it cannot be
    /// used. `None` without one, and inside another such sequence, whose
    /// text already stands for all of it.
    pub(super) fn read_actual_text(
        &self,
        properties: &Dictionary,
    ) -> Option<Result<String, String>> {
        if self.actual_text.is_some() || !properties.has(b"ActualText") {
            return None;
        }
        let unreadable = || {
            "PDF marked-content /ActualText could not be read; extracted text may differ from the intended replacement"
                .to_string()
        };
        let Some(raw) = properties
            .get_deref(b"ActualText", self.document)
            .ok()
            .and_then(|object| object.as_str().ok())
        else {
            return Some(Err(unreadable()));
        };
        let bytes = &self.budget.actual_text_bytes;
        let used = bytes.get().saturating_add(raw.len());
        if used > MAX_PDF_PAGE_TEXT_BYTES {
            return Some(Err(format!(
                "PDF page has more than {MAX_PDF_PAGE_TEXT_BYTES} bytes of /ActualText; the rest was not applied, so extracted text may differ from the intended replacement"
            )));
        }
        bytes.set(used);
        Some(decode(raw).ok_or_else(unreadable))
    }

    /// Opens a sequence, before its `BDC` is pushed on the stack.
    pub(super) fn begin_actual_text(&mut self, text: Result<String, String>) {
        match text {
            Ok(text) => {
                self.actual_text = Some(ActualTextSequence {
                    text,
                    depth: self.marked_content_stack.len(),
                    first_node: self.page.nodes.len(),
                });
            }
            Err(warning) => self.page.warn(warning),
        }
    }

    /// Called after `EMC` has popped the stack: closes the sequence that
    /// `EMC` ended, if it is the open one.
    pub(super) fn end_actual_text(&mut self) {
        let depth = self.marked_content_stack.len();
        let Some(sequence) = self.actual_text.take_if(|sequence| sequence.depth >= depth) else {
            return;
        };
        let nodes = self
            .page
            .nodes
            .get_mut(sequence.first_node..)
            .unwrap_or_default();
        let on_text = any_node(nodes, &|node| matches!(node, Node::Text { .. }));
        if !on_text && !any_node(nodes, &is_outlined_text) {
            if !sequence.text.trim().is_empty() {
                self.page.warn(
                    "PDF marked-content /ActualText stands for a drawing without text; its replacement is not in the extracted text",
                );
            }
            return;
        }
        assign(nodes, on_text, &mut Some(sequence.text));
    }

    /// Drops a sequence that the content stream it began in did not close:
    /// where its text ends is not known.
    pub(super) fn abandon_actual_text(&mut self) {
        if self.actual_text.take().is_some() {
            self.page.warn(
                "PDF marked content with /ActualText is not closed; its replacement is not applied, so extracted text may differ from it",
            );
        }
    }
}

/// A PDF text string, without the control characters XML cannot hold.
fn decode(raw: &[u8]) -> Option<String> {
    let text = match raw.strip_prefix(b"\xef\xbb\xbf") {
        Some(utf8) => std::str::from_utf8(utf8).ok()?.to_owned(),
        None => lopdf::decode_text_string(&lopdf::Object::string_literal(raw)).ok()?,
    };
    Some(
        text.chars()
            .filter_map(|character| match character {
                '\t' | '\n' | '\r' => Some(' '),
                character if character.is_control() => None,
                '\u{fffe}' | '\u{ffff}' => None,
                character => Some(character),
            })
            .collect(),
    )
}

fn is_outlined_text(node: &Node) -> bool {
    matches!(node, Node::Path { meta, .. } if meta.kind == "text-outline")
}

fn any_node(nodes: &[Node], test: &impl Fn(&Node) -> bool) -> bool {
    nodes.iter().any(|node| match node {
        Node::Group { nodes, .. } => any_node(nodes, test),
        node => test(node),
    })
}

/// Gives the first text node the replacement and the others nothing, so the
/// sequence is extracted once. `on_text` keeps the replacement for a
/// `Node::Text` when there is one, as some readers skip outlines.
fn assign(nodes: &mut [Node], on_text: bool, replacement: &mut Option<String>) {
    for node in nodes {
        let outlined = is_outlined_text(node);
        let (meta, carries) = match node {
            Node::Group { nodes, .. } => {
                assign(nodes, on_text, replacement);
                continue;
            }
            Node::Text { meta, .. } => (meta, true),
            Node::Path { meta, .. } if outlined => (meta, !on_text),
            _ => continue,
        };
        let text = if carries {
            replacement.take().unwrap_or_default()
        } else {
            String::new()
        };
        meta.alt_text.clone_from(&text);
        meta.actual_text = Some(text);
    }
}
