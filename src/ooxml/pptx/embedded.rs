//! Shapes of a Word document (`wps:wsp`, `wpg:wgp`, `wpc:wpc`), drawn as a
//! slide's are. Their text is Word's own, `w:txbxContent`: the Word reader
//! takes it out, leaves an empty element in its place and lays it out where
//! [`text_box_place`] says the shape has room for it.

use std::collections::HashMap;
use std::io::{Read, Seek};

use quick_xml::events::BytesStart;
use serde::{Deserialize, Serialize};

use super::{PresentationTextStyles, Shape, parse_slide};
use crate::error::Result;
use crate::ir::{Matrix, Node, Page, Paint, SourceMeta};
use crate::ooxml::pptx::theme::Theme;
use crate::ooxml::{Relationships, ZipPackage, attribute};

/// Stands in a shape for the text the Word reader took out of it.
pub(crate) const TEXT_BOX_ELEMENT: &str = "docsvgTextBox";

const PLACE_KIND: &str = "docsvg-text-box-place";

/// A Word shape is read under the name of a slide's.
pub(super) fn element_name(local: &[u8]) -> String {
    match local {
        b"wsp" => "sp".into(),
        b"wgp" => "grpSp".into(),
        _ => String::from_utf8_lossy(local).into_owned(),
    }
}

pub(super) fn text_box_index(start: &BytesStart<'_>) -> Option<usize> {
    attribute(start, b"n")?.parse().ok()
}

/// Where the text of a shape goes: a box, turned by the node's transform.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct TextBoxPlace {
    pub(crate) index: usize,
    /// Left, top, width and height.
    pub(crate) frame: [f64; 4],
    /// Left, top, right and bottom.
    pub(crate) insets: [f64; 4],
    /// `ctr`, `b` or nothing for the top.
    pub(crate) anchor: String,
    /// Japanese characters stand upright in lines that run down.
    pub(crate) upright: bool,
    /// The colour of text that names none.
    pub(crate) color: Option<String>,
    pub(crate) name: String,
    /// The lines are as long as their text.
    pub(crate) no_wrap: bool,
    /// The box is as tall as its text, and with `no_wrap` as wide.
    pub(crate) fits_text: bool,
}

pub(super) fn text_box_place(
    shape: &Shape,
    index: usize,
    frame: [f64; 4],
    insets: [f64; 4],
    transform: Matrix,
) -> Node {
    let place = TextBoxPlace {
        index,
        frame,
        insets,
        anchor: shape.vertical_anchor.clone(),
        upright: shape.text_vertical == "eaVert",
        color: match shape.style.text_paint() {
            Some(Paint::Solid { color, .. }) => Some(color),
            _ => None,
        },
        name: shape.name.clone(),
        no_wrap: shape.no_wrap,
        fits_text: shape.fits_text,
    };
    Node::Group {
        id: format!("{}-text-box", shape.id),
        nodes: Vec::new(),
        transform,
        opacity: 1.0,
        clip_id: None,
        meta: SourceMeta {
            kind: PLACE_KIND.into(),
            source_id: serde_json::to_string(&place).unwrap_or_default(),
            ..SourceMeta::default()
        },
    }
}

impl TextBoxPlace {
    /// Writes this place back to the node that [`Self::of`] read it from.
    pub(crate) fn mark(&self, node: &mut Node) {
        if let Node::Group { meta, .. } = node {
            meta.source_id = serde_json::to_string(self).unwrap_or_default();
        }
    }

    /// The place a node of a drawing marks, if it marks one.
    pub(crate) fn of(node: &Node) -> Option<(Self, Matrix)> {
        match node {
            Node::Group {
                transform, meta, ..
            } if meta.kind == PLACE_KIND => {
                Some((serde_json::from_str(&meta.source_id).ok()?, *transform))
            }
            _ => None,
        }
    }
}

/// Draws the shapes in `xml` on a page of their own.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_shapes(
    xml: &[u8],
    (width, height): (f64, f64),
    theme: &Theme,
    relationships: &Relationships,
    part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    max_events: usize,
    id_namespace: &str,
) -> Result<Page> {
    parse_slide(
        xml,
        1,
        width,
        height,
        theme,
        relationships,
        part,
        package,
        max_events,
        id_namespace,
        &HashMap::new(),
        &PresentationTextStyles::default(),
        &mut Vec::new(),
    )
}
