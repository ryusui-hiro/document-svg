//! Shapes of an Excel sheet (`xdr:sp`, `xdr:cxnSp`) and of a Word document
//! (`wps:wsp`, `wpg:wgp`, `wpc:wpc`), drawn as a slide's are. The text of the latter is Word's own, `w:txbxContent`: the Word reader
//! takes it out, leaves an empty element in its place and lays it out where
//! [`text_box_place`] says the shape has room for it.

use std::collections::HashMap;
use std::io::{Read, Seek};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::{Deserialize, Serialize};

use super::{PptxTextStyle, PresentationTextStyles, Shape, parse_slide};
use crate::error::Result;
use crate::ir::{Matrix, Node, Page, Paint, SourceMeta};
use crate::ooxml::pptx::theme::Theme;
use crate::ooxml::{Relationships, ZipPackage, attribute, local_name};

/// Stands in a shape for the text the Word reader took out of it.
pub(crate) const TEXT_BOX_ELEMENT: &str = "docsvgTextBox";

const EMU_PER_POINT: f64 = 12_700.0;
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
    /// The letters fill the box.
    pub(crate) stretched: bool,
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
        no_wrap: shape.no_wrap == Some(true),
        fits_text: shape.fits_text,
        stretched: shape.text_stretched,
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

/// Draws one shape or connector of an Excel sheet in `[x, y, width, height]`,
/// the box it has before it is turned, in points. `None` for one that has no
/// `spPr` to say what it looks like.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_sheet_shape(
    xml: &[u8],
    place: [f64; 4],
    turn: (f64, bool, bool),
    theme: &Theme,
    relationships: &Relationships,
    part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    max_events: usize,
    id_namespace: &str,
) -> Result<Option<Page>> {
    let Some(xml) = placed(xml, place, turn, max_events)? else {
        return Ok(None);
    };
    // Text that names no size is as large as the cells' in a new workbook.
    let text = PresentationTextStyles {
        other: vec![PptxTextStyle {
            font_size: 11.0,
            ..PptxTextStyle::default()
        }],
        on_sheet: true,
        ..PresentationTextStyles::default()
    };
    let [x, y, width, height] = place;
    parse_slide(
        &xml,
        1,
        (x + width).max(1.0),
        (y + height).max(1.0),
        theme,
        relationships,
        part,
        package,
        max_events,
        id_namespace,
        &HashMap::new(),
        &text,
        &mut Vec::new(),
    )
    .map(Some)
}

/// The shape with its own `a:off` and `a:ext` made those of `place`: on a
/// sheet the cells say where it is.
fn placed(
    xml: &[u8],
    [x, y, width, height]: [f64; 4],
    (rotation, flip_horizontal, flip_vertical): (f64, bool, bool),
    max_events: usize,
) -> Result<Option<Vec<u8>>> {
    let turned = format!(
        "rot=\"{}\" flipH=\"{}\" flipV=\"{}\"",
        (rotation * 60_000.0).round(),
        u8::from(flip_horizontal),
        u8::from(flip_vertical)
    );
    let emu = |points: f64| (points * EMU_PER_POINT).round();
    let offset = format!("off x=\"{}\" y=\"{}\"", emu(x), emu(y));
    let extent = format!("ext cx=\"{}\" cy=\"{}\"", emu(width), emu(height));
    let mut reader = Reader::from_reader(xml);
    let mut stack = Vec::<Vec<u8>>::new();
    let mut result = Vec::with_capacity(xml.len() + 128);
    let mut copied = 0;
    let mut done = false;
    let mut buffer = Vec::new();
    for _ in 0..max_events {
        let from = reader.buffer_position() as usize;
        let event = reader.read_event_into(&mut buffer)?;
        let to = reader.buffer_position() as usize;
        let (start, empty) = match event {
            Event::Start(start) => (start, false),
            Event::Empty(start) => (start, true),
            Event::End(_) => {
                stack.pop();
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        let name = start.name();
        let name = local_name(name.as_ref()).to_vec();
        let parent = stack.last().map(Vec::as_slice).unwrap_or_default();
        let close = if empty { "/" } else { "" };
        match (parent, name.as_slice()) {
            // Without a transform, one goes first in the properties.
            (b"sp" | b"cxnSp" | b"pic", b"spPr") if !empty => {
                let mut ahead = xml[to..]
                    .iter()
                    .skip_while(|byte| byte.is_ascii_whitespace());
                let tag = ahead
                    .by_ref()
                    .take_while(|byte| !matches!(**byte, b'>' | b' ' | b'/'))
                    .copied()
                    .collect::<Vec<_>>();
                if !tag.ends_with(b"xfrm") {
                    result.extend_from_slice(&xml[copied..to]);
                    result.extend_from_slice(
                        format!("<xfrm {turned}><{offset}/><{extent}/></xfrm>").as_bytes(),
                    );
                    copied = to;
                }
                done = true;
            }
            (b"spPr", b"xfrm") if stack.len() == 2 && !empty => {
                result.extend_from_slice(&xml[copied..from]);
                let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
                result.extend_from_slice(format!("<{name} {turned}>").as_bytes());
                copied = to;
            }
            (b"xfrm", b"off") if stack.len() == 3 => {
                result.extend_from_slice(&xml[copied..from]);
                result.extend_from_slice(format!("<{offset}{close}>").as_bytes());
                copied = to;
            }
            (b"xfrm", b"ext") if stack.len() == 3 => {
                result.extend_from_slice(&xml[copied..from]);
                result.extend_from_slice(format!("<{extent}{close}>").as_bytes());
                copied = to;
            }
            _ => {}
        }
        if !empty {
            stack.push(name);
        }
        buffer.clear();
    }
    result.extend_from_slice(&xml[copied..]);
    Ok(done.then_some(result))
}
