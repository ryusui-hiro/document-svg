//! Picking elements out of an SVG by id, so that only they are drawn.
//!
//! The selection is drawn by the ordinary renderer from a reduced copy of
//! the file: a selected element is kept as written, the groups around it keep
//! their own attributes (so their transforms, clips, masks and opacity still
//! apply), and every other drawn element is moved into a `<defs>` where it
//! stands. A `<defs>` draws nothing, but whatever is inside it can still be
//! referenced, so a `<use>`, a gradient or a clip that points at an element
//! outside the selection keeps working.

use std::collections::HashMap;
use std::ops::Range;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::ooxml::{attribute, local_name};
use crate::{Error, Result};

/// Elements that only describe or define, and draw nothing where they are
/// written. They stay where they are in every reduced copy.
const NOT_DRAWN: &[&str] = &[
    "defs",
    "style",
    "clippath",
    "mask",
    "pattern",
    "marker",
    "symbol",
    "lineargradient",
    "radialgradient",
    "filter",
    "title",
    "desc",
    "metadata",
    "font",
    "font-face",
    "color-profile",
    "cursor",
    "view",
];

/// Elements whose children are drawn where they are written, so a child of
/// one can be selected on its own.
const CONTAINERS: &[&str] = &["svg", "g", "a", "switch"];

/// Image types the renderer reads from a `data:` URI.
const DRAWN_IMAGE_TYPES: &[&str] = &[
    "data:image/png;",
    "data:image/jpeg;",
    "data:image/gif;",
    "data:image/webp;",
    "data:image/svg+xml;base64,",
];

struct Element {
    /// Position in document order; the root is 0.
    index: usize,
    /// One past the index of its last descendant.
    end: usize,
    /// The qualified name's prefix with its colon, such as `svg:`, or empty.
    prefix: String,
    open: Range<usize>,
    close: Option<Range<usize>>,
    children: Vec<Child>,
}

enum Child {
    Element(Element),
    /// Text, comments and anything else, as written; `text` is the
    /// character data it stands for, when it is text.
    Other(Range<usize>, Option<String>),
}

/// What is known about every element, by its position in document order.
#[derive(Clone, Debug)]
struct Info {
    local: String,
    id: Option<String>,
    parent: Option<usize>,
}

/// An `<image>` the renderer will not draw because it points outside the
/// file, so it is taken out of every reduced copy.
#[derive(Clone, Debug)]
pub(crate) struct ExternalImage {
    pub index: usize,
    pub id: Option<String>,
    pub href: String,
    range: Range<usize>,
}

/// A parsed SVG that can be reduced to a selection.
pub(crate) struct Layout<'a> {
    source: &'a str,
    prolog: Vec<Range<usize>>,
    root: Element,
    epilog: Vec<Range<usize>>,
    infos: Vec<Info>,
    ids: HashMap<String, Vec<usize>>,
    external_images: Vec<ExternalImage>,
    /// `<image>` elements with a `data:` picture the renderer reads.
    embedded_images: Vec<usize>,
}

impl<'a> Layout<'a> {
    pub(crate) fn parse(source: &'a str) -> Result<Self> {
        let mut reader = Reader::from_str(source);
        reader.config_mut().trim_text(false);
        let mut prolog = Vec::new();
        let mut epilog = Vec::new();
        let mut stack: Vec<Element> = Vec::new();
        let mut root = None;
        let mut infos: Vec<Info> = Vec::new();
        let mut external_images = Vec::new();
        let mut embedded_images = Vec::new();
        loop {
            let start = reader.buffer_position() as usize;
            let event = reader.read_event()?;
            let end = reader.buffer_position() as usize;
            let range = start..end;
            let open = |element: &BytesStart<'_>, infos: &mut Vec<Info>, stack: &[Element]| {
                let name = String::from_utf8_lossy(element.name().as_ref()).into_owned();
                let local = String::from_utf8_lossy(local_name(element.name().as_ref()))
                    .to_ascii_lowercase();
                let prefix = name
                    .rfind(':')
                    .map(|at| name[..=at].to_string())
                    .unwrap_or_default();
                let index = infos.len();
                infos.push(Info {
                    local,
                    id: attribute(element, b"id").filter(|id: &String| !id.is_empty()),
                    parent: stack.last().map(|parent| parent.index),
                });
                Element {
                    index,
                    end: index + 1,
                    prefix,
                    open: range.clone(),
                    close: None,
                    children: Vec::new(),
                }
            };
            match event {
                Event::Eof => break,
                Event::Start(element) => {
                    let opened = open(&element, &mut infos, &stack);
                    note_image(
                        &element,
                        &infos[opened.index],
                        opened.index,
                        &mut external_images,
                        &mut embedded_images,
                    );
                    stack.push(opened);
                }
                Event::Empty(element) => {
                    let mut opened = open(&element, &mut infos, &stack);
                    note_image(
                        &element,
                        &infos[opened.index],
                        opened.index,
                        &mut external_images,
                        &mut embedded_images,
                    );
                    opened.end = infos.len();
                    match stack.last_mut() {
                        Some(parent) => parent.children.push(Child::Element(opened)),
                        None if root.is_none() => root = Some(opened),
                        None => {
                            return Err(Error::InvalidInput(
                                "input contains content after the SVG root".into(),
                            ));
                        }
                    }
                }
                Event::End(_) => {
                    let mut closed = stack
                        .pop()
                        .ok_or_else(|| Error::InvalidInput("unbalanced SVG markup".into()))?;
                    closed.close = Some(range);
                    closed.end = infos.len();
                    match stack.last_mut() {
                        Some(parent) => parent.children.push(Child::Element(closed)),
                        None => root = Some(closed),
                    }
                }
                Event::Text(text) => {
                    let decoded = text.decode().ok().map(|text| text.into_owned());
                    push_other(&mut stack, &mut prolog, &mut epilog, &root, range, decoded);
                }
                Event::CData(text) => {
                    let decoded = text.decode().ok().map(|text| text.into_owned());
                    push_other(&mut stack, &mut prolog, &mut epilog, &root, range, decoded);
                }
                Event::GeneralRef(reference) => {
                    let name = reference.decode().map(|name| name.into_owned()).ok();
                    let decoded = name.as_deref().and_then(resolve_reference);
                    push_other(&mut stack, &mut prolog, &mut epilog, &root, range, decoded);
                }
                _ => push_other(&mut stack, &mut prolog, &mut epilog, &root, range, None),
            }
        }
        if !stack.is_empty() {
            return Err(Error::InvalidInput(
                "the SVG ends before its elements are closed".into(),
            ));
        }
        let root = root.ok_or_else(|| Error::InvalidInput("the SVG has no root element".into()))?;
        if infos[0].local != "svg" {
            return Err(Error::InvalidInput(
                "input must have an <svg> root element".into(),
            ));
        }
        // Element ranges of the external images, now that every one is known.
        let mut ranges = HashMap::new();
        collect_ranges(&root, &mut ranges);
        for image in &mut external_images {
            image.range = ranges.get(&image.index).cloned().unwrap_or(0..0);
        }
        let mut ids: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, info) in infos.iter().enumerate() {
            if let Some(id) = &info.id {
                ids.entry(id.clone()).or_default().push(index);
            }
        }
        Ok(Self {
            source,
            prolog,
            root,
            epilog,
            infos,
            ids,
            external_images,
            embedded_images,
        })
    }

    /// The element `id` names, if it is drawn where it is written and can
    /// be drawn on its own.
    pub(crate) fn locate(&self, id: &str) -> std::result::Result<usize, String> {
        let found = self
            .ids
            .get(id)
            .ok_or_else(|| format!("no element has id {id:?}"))?;
        let [index] = found[..] else {
            return Err(format!(
                "{} elements have id {id:?}; ids must be unique to select by them",
                found.len()
            ));
        };
        let info = &self.infos[index];
        if NOT_DRAWN.contains(&info.local.as_str()) {
            return Err(format!(
                "#{id} is a <{}>, which draws nothing where it is written",
                info.local
            ));
        }
        let mut parent = info.parent;
        while let Some(at) = parent {
            let ancestor = &self.infos[at];
            if !CONTAINERS.contains(&ancestor.local.as_str()) {
                let hint = if ancestor.local == "text" {
                    "select the whole <text> instead".to_string()
                } else {
                    "select the element that draws it, such as the <use>".to_string()
                };
                return Err(format!(
                    "#{id} is inside a <{}>, so it is not drawn on its own; {hint}",
                    ancestor.local
                ));
            }
            parent = ancestor.parent;
        }
        Ok(index)
    }

    /// The SVG with only the elements at `selected` drawn, or the whole page
    /// when `selected` holds the root. Pictures that point outside the file
    /// are always left out.
    pub(crate) fn reduce(&self, selected: &[usize]) -> String {
        let mut selected = selected.to_vec();
        selected.sort_unstable();
        selected.dedup();
        let mut out = String::with_capacity(self.source.len());
        for range in &self.prolog {
            out.push_str(&self.source[range.clone()]);
        }
        self.write(&self.root, &selected, &mut out);
        for range in &self.epilog {
            out.push_str(&self.source[range.clone()]);
        }
        out
    }

    fn write(&self, element: &Element, selected: &[usize], out: &mut String) {
        let full = element.open.start..element.close.as_ref().unwrap_or(&element.open).end;
        if selected.binary_search(&element.index).is_ok() {
            self.copy(full, out);
            return;
        }
        let holds_selection = selected
            .iter()
            .any(|index| *index > element.index && *index < element.end);
        if holds_selection || element.index == 0 {
            out.push_str(&self.source[element.open.clone()]);
            for child in &element.children {
                match child {
                    Child::Element(child) => self.write(child, selected, out),
                    Child::Other(range, _) => out.push_str(&self.source[range.clone()]),
                }
            }
            if let Some(close) = &element.close {
                out.push_str(&self.source[close.clone()]);
            }
        } else if NOT_DRAWN.contains(&self.infos[element.index].local.as_str()) {
            self.copy(full, out);
        } else {
            out.push('<');
            out.push_str(&element.prefix);
            out.push_str("defs>");
            self.copy(full, out);
            out.push_str("</");
            out.push_str(&element.prefix);
            out.push_str("defs>");
        }
    }

    /// Copy source bytes, leaving out the pictures that point outside the file.
    fn copy(&self, range: Range<usize>, out: &mut String) {
        let mut at = range.start;
        for image in &self.external_images {
            if image.range.start >= at && image.range.end <= range.end && !image.range.is_empty() {
                out.push_str(&self.source[at..image.range.start]);
                at = image.range.end;
            }
        }
        out.push_str(&self.source[at..range.end]);
    }

    /// The id of the element at `index`, if it has one.
    pub(crate) fn id(&self, index: usize) -> Option<&str> {
        self.infos[index].id.as_deref()
    }

    fn within(&self, index: usize, selected: &[usize]) -> bool {
        let mut at = Some(index);
        while let Some(current) = at {
            if selected.contains(&current) {
                return true;
            }
            at = self.infos[current].parent;
        }
        false
    }

    /// Pictures inside the selection that point outside the file.
    pub(crate) fn external_images_in(&self, selected: &[usize]) -> Vec<&ExternalImage> {
        self.external_images
            .iter()
            .filter(|image| self.within(image.index, selected))
            .collect()
    }

    /// `<image>` elements with an embedded picture inside the selection.
    pub(crate) fn embedded_images_in(&self, selected: &[usize]) -> Vec<Option<&str>> {
        self.embedded_images
            .iter()
            .filter(|index| self.within(**index, selected))
            .map(|index| self.id(*index))
            .collect()
    }

    /// The text each `<text>` inside the selection writes, in document order,
    /// with the id of the text element or of the nearest selected element.
    pub(crate) fn texts_in(&self, selected: &[usize]) -> Vec<(Option<String>, String)> {
        let mut texts = Vec::new();
        self.collect_texts(&self.root, selected, false, &mut texts);
        texts
    }

    fn collect_texts(
        &self,
        element: &Element,
        selected: &[usize],
        inside: bool,
        texts: &mut Vec<(Option<String>, String)>,
    ) {
        let inside = inside || selected.contains(&element.index);
        let info = &self.infos[element.index];
        if NOT_DRAWN.contains(&info.local.as_str()) {
            return;
        }
        if inside && info.local == "text" {
            let mut text = String::new();
            gather_text(element, &mut text);
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                texts.push((info.id.clone(), text));
            }
            return;
        }
        for child in &element.children {
            if let Child::Element(child) = child {
                self.collect_texts(child, selected, inside, texts);
            }
        }
    }
}

fn gather_text(element: &Element, text: &mut String) {
    for child in &element.children {
        match child {
            Child::Element(child) => gather_text(child, text),
            Child::Other(_, Some(part)) => text.push_str(part),
            Child::Other(_, None) => {}
        }
    }
}

fn note_image(
    element: &BytesStart<'_>,
    info: &Info,
    index: usize,
    external: &mut Vec<ExternalImage>,
    embedded: &mut Vec<usize>,
) {
    if info.local != "image" {
        return;
    }
    let href = attribute(element, b"href").unwrap_or_default();
    let trimmed = href.trim();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return;
    }
    if DRAWN_IMAGE_TYPES.iter().any(|kind| lower.starts_with(kind)) {
        embedded.push(index);
        return;
    }
    external.push(ExternalImage {
        index,
        id: info.id.clone(),
        href: trimmed.chars().take(120).collect(),
        range: 0..0,
    });
}

fn collect_ranges(element: &Element, ranges: &mut HashMap<usize, Range<usize>>) {
    ranges.insert(
        element.index,
        element.open.start..element.close.as_ref().unwrap_or(&element.open).end,
    );
    for child in &element.children {
        if let Child::Element(child) = child {
            collect_ranges(child, ranges);
        }
    }
}

fn push_other(
    stack: &mut [Element],
    prolog: &mut Vec<Range<usize>>,
    epilog: &mut Vec<Range<usize>>,
    root: &Option<Element>,
    range: Range<usize>,
    text: Option<String>,
) {
    match stack.last_mut() {
        Some(parent) => parent.children.push(Child::Other(range, text)),
        None if root.is_none() => prolog.push(range),
        None => epilog.push(range),
    }
}

fn resolve_reference(name: &str) -> Option<String> {
    let character = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)?
        }
    };
    Some(character.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r##"<?xml version="1.0"?>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
  <defs><linearGradient id="fade"><stop offset="0" stop-color="#000"/></linearGradient></defs>
  <g id="outer" transform="translate(5 5)">
    <rect id="a" width="10" height="10" fill="url(#fade)"/>
    <rect id="b" x="20" width="10" height="10"/>
  </g>
  <use id="copy" href="#b" x="40"/>
  <text id="price" x="5" y="90">&#165;1,980 <tspan id="tax">tax&amp;fees</tspan></text>
  <image id="photo" href="photo.png" width="10" height="10"/>
</svg>"##;

    #[test]
    fn unselected_elements_move_into_defs_where_they_stand() {
        let layout = Layout::parse(PAGE).unwrap();
        let a = layout.locate("a").unwrap();
        let reduced = layout.reduce(&[a]);
        assert!(reduced.contains(r#"<g id="outer" transform="translate(5 5)">"#));
        assert!(reduced.contains(r#"<defs><rect id="b""#));
        assert!(reduced.contains(r##"<defs><use id="copy" href="#b" x="40"/></defs>"##));
        assert!(reduced.contains(r#"<rect id="a" width="10" height="10" fill="url(#fade)"/>"#));
        assert!(!reduced.contains("photo.png"), "{reduced}");
        // A use keeps the element it draws, which stays referenceable.
        let copy = layout.locate("copy").unwrap();
        let reduced = layout.reduce(&[copy]);
        assert!(reduced.contains(r#"<defs><g id="outer""#));
        assert!(reduced.contains(r##"<use id="copy" href="#b" x="40"/>"##));
    }

    #[test]
    fn only_drawn_elements_with_a_unique_id_can_be_selected() {
        let layout = Layout::parse(PAGE).unwrap();
        assert!(layout.locate("fade").unwrap_err().contains("draws nothing"));
        assert!(layout.locate("tax").unwrap_err().contains("whole <text>"));
        assert!(layout.locate("nope").unwrap_err().contains("no element"));
        let twice = Layout::parse(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><g id="x"/><g id="x"/></svg>"#,
        )
        .unwrap();
        assert!(twice.locate("x").unwrap_err().contains("2 elements"));
    }

    #[test]
    fn texts_and_external_pictures_in_a_selection_are_named() {
        let layout = Layout::parse(PAGE).unwrap();
        let price = layout.locate("price").unwrap();
        let photo = layout.locate("photo").unwrap();
        assert_eq!(
            layout.texts_in(&[price]),
            [(Some("price".into()), "¥1,980 tax&fees".into())]
        );
        let images = layout.external_images_in(&[photo, price]);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].href, "photo.png");
        assert!(layout.external_images_in(&[price]).is_empty());
    }
}
