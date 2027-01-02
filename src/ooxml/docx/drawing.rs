//! Pictures, charts and shapes in the text of a Word document
//! (`w:drawing`, `w:pict`, `w:object`).

use std::borrow::Cow;
use std::io::{Read, Seek};
use std::ops::Range;

use quick_xml::Reader;
use quick_xml::events::Event;

use super::EMU_PER_POINT;
use super::model::{
    Anchor, Content, Drawing, Object, Paragraph, Position, RULE_WIDTH, Side, TextBox, Wrap,
};
use super::parse::Parser;
use super::run::Run;
use crate::error::Result;
use crate::ir::{MaskDefinition, Matrix, Node, compose};
use crate::ooxml::element::Element;
use crate::ooxml::pptx::embedded::{TEXT_BOX_ELEMENT, draw_shapes};
use crate::ooxml::xlsx_drawing::picture_from_bytes;
use crate::ooxml::{Relationships, local_name};

/// Text boxes hold paragraphs that may hold text boxes; Word nests none.
pub(super) const MAX_TEXT_BOX_DEPTH: usize = 4;

/// Where in the paragraph a drawing goes.
enum Place {
    InText,
    Floating(Box<Anchor>),
}

impl<R: Read + Seek> Parser<'_, R> {
    /// Reads a `w:drawing`, `w:pict` or `w:object` into the paragraph.
    /// Returns how many of its objects stand in the text.
    pub(super) fn drawing(&mut self, xml: &[u8], paragraph: &mut Paragraph) -> Result<usize> {
        let xml = &*centred_gradients(xml);
        let (xml, boxes) = self.take_text_boxes(xml)?;
        let tree = Element::parse(&xml, self.max_events)?;
        let mut boxes = boxes;
        let mut in_text = 0usize;
        for element in &tree.children {
            match element.name.as_str() {
                "drawing" => {
                    for frame in &element.children {
                        let place = match frame.name.as_str() {
                            "inline" => Place::InText,
                            // The selection pane hides it.
                            "anchor" if is_hidden(frame) => continue,
                            // Word lets no picture float in a text box.
                            "anchor" if self.text_box_depth > 0 && frame.find("pic").is_some() => {
                                Place::InText
                            }
                            "anchor" => {
                                let mut anchor = anchor(frame);
                                anchor.on_its_side = self.settings.compatibility_mode >= 15
                                    && stands_on_its_side(frame);
                                Place::Floating(Box::new(anchor))
                            }
                            _ => continue,
                        };
                        if let Some(mut object) = self.frame(frame, &xml, &mut boxes)? {
                            if matches!(place, Place::InText)
                                && self.settings.compatibility_mode >= 15
                                && stands_on_its_side(frame)
                            {
                                object.lay_on_its_side();
                            }
                            in_text += put(paragraph, place, object);
                        }
                    }
                }
                "pict" | "object" => {
                    for drawing in self.shape_types.read(element) {
                        if let Some(rule) = drawing.rule {
                            let mut normal = Run::normal(self.styles);
                            normal.settle(self.theme);
                            // The line is as high as one of the document's
                            // usual text.
                            let object = Object {
                                content: Content::Rule(rule),
                                width: RULE_WIDTH,
                                height: normal.line_height(false).0,
                                effects: [0.0; 4],
                                alt_text: drawing.alt_text,
                            };
                            in_text += put(paragraph, Place::InText, object);
                            continue;
                        }
                        let size = (drawing.width, drawing.height);
                        let Some(content) = self.shapes(
                            drawing.xml.as_bytes(),
                            size,
                            (0.0, 0.0),
                            true,
                            &mut boxes,
                        )?
                        else {
                            continue;
                        };
                        let object = Object {
                            content,
                            width: drawing.width.max(1.0),
                            height: drawing.height.max(1.0),
                            effects: [0.0; 4],
                            alt_text: drawing.alt_text,
                        };
                        let place = match drawing.anchor {
                            Some(anchor) => Place::Floating(Box::new(anchor)),
                            None => Place::InText,
                        };
                        in_text += put(paragraph, place, object);
                    }
                }
                _ => {}
            }
        }
        Ok(in_text)
    }

    /// Takes the text of each text box out of `xml`, reads it, and leaves an
    /// element with its number in its place.
    fn take_text_boxes(&mut self, xml: &[u8]) -> Result<(Vec<u8>, Vec<Option<TextBox>>)> {
        let mut spans = Vec::<Range<usize>>::new();
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(false);
        reader.config_mut().check_end_names = false;
        let mut buffer = Vec::new();
        for _ in 0..self.max_events {
            match reader.read_event_into(&mut buffer)? {
                Event::Start(start) if local_name(start.name().as_ref()) == b"txbxContent" => {
                    let from = usize::try_from(reader.buffer_position()).unwrap_or(usize::MAX);
                    let end = start.to_end().into_owned();
                    let mut skipped = Vec::new();
                    let span = reader.read_to_end_into(end.name(), &mut skipped)?;
                    let to = usize::try_from(span.end).unwrap_or(usize::MAX);
                    spans.push(from.min(xml.len())..to.min(xml.len()));
                }
                Event::Eof => break,
                _ => {}
            }
            buffer.clear();
        }
        if spans.is_empty() {
            return Ok((xml.to_vec(), Vec::new()));
        }
        let mut rest = Vec::with_capacity(xml.len());
        let mut boxes = Vec::with_capacity(spans.len());
        let mut at = 0usize;
        for (index, span) in spans.into_iter().enumerate() {
            rest.extend_from_slice(&xml[at..span.start]);
            rest.extend_from_slice(format!("<{TEXT_BOX_ELEMENT} n=\"{index}\"/>").as_bytes());
            at = span.end;
            if self.text_box_depth >= MAX_TEXT_BOX_DEPTH {
                self.warn("DOCX text box inside other text boxes is left out");
                boxes.push(None);
                continue;
            }
            self.text_box_depth += 1;
            let blocks = self.blocks(&xml[span]);
            self.text_box_depth -= 1;
            boxes.push(Some(TextBox { blocks: blocks? }));
        }
        rest.extend_from_slice(&xml[at..]);
        Ok((rest, boxes))
    }

    /// Reads a `wp:inline` or `wp:anchor`.
    fn frame(
        &mut self,
        frame: &Element,
        xml: &[u8],
        boxes: &mut [Option<TextBox>],
    ) -> Result<Option<Object>> {
        let size = frame.child("extent").map_or((0.0, 0.0), |extent| {
            (
                extent.number("cx").unwrap_or(0.0).max(0.0) / EMU_PER_POINT,
                extent.number("cy").unwrap_or(0.0).max(0.0) / EMU_PER_POINT,
            )
        });
        let effects = frame.child("effectExtent").map_or([0.0; 4], |extent| {
            ["t", "b", "l", "r"].map(|side| {
                let least = if frame.name == "anchor" { -size.1 } else { 0.0 };
                (extent.number(side).unwrap_or(0.0) / EMU_PER_POINT).clamp(least, size.1.max(1.0))
            })
        });
        let Some(data) = frame
            .child("graphic")
            .and_then(|graphic| graphic.child("graphicData"))
        else {
            return Ok(None);
        };
        let content = if let Some(chart) = data.child("chart") {
            self.chart(chart.attribute("id").unwrap_or_default())?
        } else if let Some(diagram) = data.child("relIds") {
            self.diagram(diagram, size, boxes)?
        } else if let Some(picture) = data.child("pic").filter(|picture| is_plain(picture)) {
            self.picture(picture)?
        } else if data
            .children
            .iter()
            .any(|child| matches!(child.name.as_str(), "pic" | "wsp" | "wgp" | "wpc"))
        {
            let origin = if data.child("wpc").is_some() {
                (0.0, 0.0)
            } else {
                data.find("off").map_or((0.0, 0.0), |offset| {
                    (
                        offset.number("x").unwrap_or(0.0) / EMU_PER_POINT,
                        offset.number("y").unwrap_or(0.0) / EMU_PER_POINT,
                    )
                })
            };
            let turned = data
                .find("xfrm")
                .and_then(|place| place.number("rot"))
                .is_some_and(|angle| angle != 0.0);
            let kept = turned || data.child("wpc").is_some();
            let mut content = self.shapes(xml, size, origin, kept, boxes)?;
            if let Some(Content::Drawing(drawing)) = &mut content {
                drawing.is_picture = data.child("pic").is_some();
            }
            content
        } else if data.find("blip").is_some() {
            self.picture(data)?
        } else {
            None
        };
        // What is not drawn still takes its room in the text.
        let content = content.unwrap_or_else(|| Content::Drawing(Box::default()));
        let properties = frame.child("docPr");
        Ok(Some(Object {
            content,
            width: size.0.max(1.0),
            height: size.1.max(1.0),
            effects,
            alt_text: properties
                .and_then(|properties| {
                    properties
                        .attribute("descr")
                        .filter(|text| !text.is_empty())
                        .or_else(|| properties.attribute("name"))
                })
                .unwrap_or_default()
                .to_owned(),
        }))
    }

    fn chart(&mut self, id: &str) -> Result<Option<Content>> {
        let Some(part) = self.relationships.target(id, self.part) else {
            self.warn(format!("chart relationship {id} is missing"));
            return Ok(None);
        };
        let Some(xml) = self.package.read_optional(&part)? else {
            self.warn(format!("chart part {part} is missing"));
            return Ok(None);
        };
        if let Some(reason) = crate::ooxml::chart::not_drawn(&xml) {
            self.warn(format!("a chart {reason}"));
            return Ok(None);
        }
        match crate::ooxml::chart::read_chart(
            &part,
            &xml,
            &crate::ooxml::chart::ChartTheme::of(self.theme, true, 10.0),
            self.package,
            self.max_events,
        ) {
            Ok(chart) => {
                if let Some(warning) = chart.warning() {
                    self.warn(warning);
                }
                Ok(Some(Content::Chart(Box::new(chart))))
            }
            Err(error) => {
                self.warn(format!("chart part {part} is not rendered: {error}"));
                Ok(None)
            }
        }
    }

    fn picture(&mut self, picture: &Element) -> Result<Option<Content>> {
        // An SVG picture's vector original (`asvg:svgBlip`, inside the blip)
        // wins over its PNG stand-in, as in Word.
        let blip = picture.find("blip");
        let id = blip
            .and_then(|blip| blip.find("svgBlip"))
            .and_then(|vector| vector.attribute("embed"))
            .or_else(|| blip.and_then(|blip| blip.attribute("embed")))
            .unwrap_or_default()
            .to_owned();
        if id.is_empty() {
            return Ok(None);
        }
        let Some(part) = self.relationships.target(&id, self.part) else {
            self.warn(format!("image relationship {id} is missing"));
            return Ok(None);
        };
        let Some(bytes) = self.package.read_optional(&part)? else {
            self.warn(format!("image part {part} is missing"));
            return Ok(None);
        };
        match picture_from_bytes(&part, bytes) {
            Ok(picture) => Ok(Some(Content::Picture(picture.href))),
            Err(warning) => {
                self.warn(warning.replace("; a placeholder was drawn", ""));
                Ok(None)
            }
        }
    }

    /// SmartArt, from the drawing Word keeps of it.
    fn diagram(
        &mut self,
        diagram: &Element,
        size: (f64, f64),
        boxes: &mut [Option<TextBox>],
    ) -> Result<Option<Content>> {
        let data = diagram.attribute("dm").unwrap_or_default();
        let drawing = self
            .relationships
            .target(data, self.part)
            .map(|part| self.package.read_optional(&part))
            .transpose()?
            .flatten()
            .and_then(|xml| Element::parse(&xml, self.max_events).ok())
            .and_then(|tree| {
                let id = tree.find("dataModelExt")?.attribute("relId")?;
                self.relationships.target(id, self.part)
            });
        let Some(part) = drawing else {
            self.warn("SmartArt without a cached drawing is not rendered");
            return Ok(None);
        };
        let Some(xml) = self.package.read_optional(&part)? else {
            self.warn(format!("SmartArt cached drawing {part} is missing"));
            return Ok(None);
        };
        // Its pictures are its own.
        let relationships = self.package.relationships(&part, self.max_events)?;
        self.shapes_of((&relationships, &part), &xml, size, (0.0, 0.0), true, boxes)
    }

    /// Draws DrawingML shapes, moving `origin` to (0, 0). The size that the
    /// first one names is `kept`, or it fills the frame.
    fn shapes(
        &mut self,
        xml: &[u8],
        size: (f64, f64),
        origin: (f64, f64),
        kept: bool,
        boxes: &mut [Option<TextBox>],
    ) -> Result<Option<Content>> {
        self.shapes_of(
            (self.relationships, self.part),
            xml,
            size,
            origin,
            kept,
            boxes,
        )
    }

    /// As [`Self::shapes`], of a part with these relationships.
    fn shapes_of(
        &mut self,
        (relationships, part): (&Relationships, &str),
        xml: &[u8],
        size: (f64, f64),
        origin: (f64, f64),
        kept: bool,
        boxes: &mut [Option<TextBox>],
    ) -> Result<Option<Content>> {
        *self.drawing_counter += 1;
        let page = draw_shapes(
            &with_frame(xml, size, kept),
            (size.0.max(1.0), size.1.max(1.0)),
            self.theme,
            relationships,
            part,
            self.package,
            self.max_events,
            &format!("drawing-{}", self.drawing_counter),
        )?;
        for warning in page.warnings {
            self.warn(warning);
        }
        let mut drawing = Drawing {
            is_picture: false,
            nodes: page
                .nodes
                .into_iter()
                .filter(
                    |node| !matches!(node, Node::Path { meta, .. } if meta.kind == "background"),
                )
                .collect(),
            clips: page.clips,
            masks: page.masks,
            patterns: page.patterns,
            boxes: boxes
                .iter_mut()
                .map(|text| text.take().unwrap_or_default())
                .collect(),
        };
        if origin != (0.0, 0.0) {
            drawing.shift(-origin.0, -origin.1);
        }
        Ok((!drawing.nodes.is_empty()).then(|| Content::Drawing(Box::new(drawing))))
    }
}

/// The drawing with a place for its shape where it names none: the whole of
/// the frame, which Word fills with it. A size that it names is replaced too
/// unless it is to be `kept`.
fn with_frame(xml: &[u8], (width, height): (f64, f64), kept: bool) -> Cow<'_, [u8]> {
    let find = |needle: &[u8], from: usize| {
        xml.get(from..)?
            .windows(needle.len())
            .position(|window| window == needle)
            .map(|at| at + from)
    };
    let place = |properties: usize| {
        let end = find(b">", properties)?;
        (xml.get(end - 1) != Some(&b'/')).then_some(end + 1)
    };
    if let Some(place) = find(b"xfrm", 0) {
        // The size of the frame counts, whatever the shape in it says.
        let own = find(b"ext ", place).and_then(|at| Some((at, find(b">", at)?)));
        let (Some((at, end)), false) = (own, kept) else {
            return Cow::Borrowed(xml);
        };
        let mut framed = xml[..at].to_vec();
        framed.extend_from_slice(
            format!(
                "ext cx=\"{:.0}\" cy=\"{:.0}\"{}",
                width * EMU_PER_POINT,
                height * EMU_PER_POINT,
                if xml[end - 1] == b'/' { "/" } else { "" }
            )
            .as_bytes(),
        );
        framed.extend_from_slice(&xml[end..]);
        return Cow::Owned(framed);
    }
    let Some(at) = find(b":spPr", 0).and_then(place) else {
        return Cow::Borrowed(xml);
    };
    let mut framed = xml[..at].to_vec();
    framed.extend_from_slice(
        format!(
            "<xfrm><off x=\"0\" y=\"0\"/><ext cx=\"{:.0}\" cy=\"{:.0}\"/></xfrm>",
            width * EMU_PER_POINT,
            height * EMU_PER_POINT
        )
        .as_bytes(),
    );
    framed.extend_from_slice(&xml[at..]);
    Cow::Owned(framed)
}

/// Word sets a gradient that runs outwards as a circle around the middle of
/// its shape, whatever `a:fillToRect` says.
fn centred_gradients(xml: &[u8]) -> Cow<'_, [u8]> {
    const START: &[u8] = b"path path=\"circle\"><a:fillToRect";
    let find = |from: usize| {
        xml[from..]
            .windows(START.len())
            .position(|window| window == START)
            .map(|at| from + at + START.len())
    };
    let mut output = Vec::new();
    let mut done = 0usize;
    while let Some(at) = find(done) {
        let Some(end) = xml[at..].iter().position(|byte| *byte == b'>') else {
            break;
        };
        output.extend_from_slice(&xml[done..at]);
        output.extend_from_slice(br#" l="50000" t="50000" r="50000" b="50000""#);
        done = at + end - usize::from(end > 0 && xml[at + end - 1] == b'/');
    }
    if output.is_empty() {
        return Cow::Borrowed(xml);
    }
    output.extend_from_slice(&xml[done..]);
    Cow::Owned(output)
}

fn put(paragraph: &mut Paragraph, place: Place, object: Object) -> usize {
    match place {
        Place::InText => {
            paragraph.objects.push(object);
            1
        }
        Place::Floating(anchor) => {
            paragraph.floating.push((*anchor, object));
            0
        }
    }
}

/// Whether a floating object is one that the selection pane hides.
fn is_hidden(frame: &Element) -> bool {
    frame
        .child("docPr")
        .and_then(|properties| properties.attribute("hidden"))
        .is_some_and(|value| matches!(value, "1" | "true" | "on"))
}

/// Whether what a frame holds is turned so far that it is wide where it was
/// high. From Word 2013 on, it takes the room in the text that it then needs.
fn stands_on_its_side(frame: &Element) -> bool {
    let turned = frame
        .find("xfrm")
        .and_then(|transform| transform.number("rot"))
        .unwrap_or(0.0)
        / 60_000.0;
    (45.0..135.0).contains(&turned.rem_euclid(180.0))
}

/// Whether a picture is shown whole and upright in a plain frame, so that it
/// needs no drawing of its own.
fn is_plain(picture: &Element) -> bool {
    let cropped = picture.find("srcRect").is_some_and(|crop| {
        ["l", "t", "r", "b"]
            .iter()
            .any(|side| crop.number(side).unwrap_or(0.0) != 0.0)
    });
    let Some(shape) = picture.child("spPr") else {
        return !cropped;
    };
    let turned = shape.child("xfrm").is_some_and(|transform| {
        transform.number("rot").unwrap_or(0.0) != 0.0
            || ["flipH", "flipV"].iter().any(|flip| {
                transform
                    .attribute(flip)
                    .is_some_and(|value| matches!(value, "1" | "true"))
            })
    });
    let viewed = shape
        .child("scene3d")
        .and_then(|scene| scene.child("camera"))
        .is_some_and(|camera| {
            camera.child("rot").is_some()
                || camera
                    .attribute("prst")
                    .is_some_and(|preset| preset != "orthographicFront")
        });
    let outlined = shape.child("ln").is_some_and(|line| {
        line.children
            .iter()
            .any(|child| matches!(child.name.as_str(), "solidFill" | "gradFill" | "pattFill"))
    });
    let shaped = shape.child("custGeom").is_some()
        || shape
            .child("prstGeom")
            .and_then(|geometry| geometry.attribute("prst"))
            .is_some_and(|preset| preset != "rect");
    let effects = shape
        .child("effectLst")
        .is_some_and(|effects| !effects.children.is_empty())
        || picture.find("blip").is_some_and(|blip| {
            blip.children
                .iter()
                .any(|child| !matches!(child.name.as_str(), "extLst"))
        });
    !(cropped || turned || viewed || outlined || shaped || effects)
}

/// Reads the place of a `wp:anchor`.
fn anchor(frame: &Element) -> Anchor {
    let position = |name: &str| {
        // A share of the page comes as an alternative to an offset.
        let position = frame.child(name).or_else(|| {
            frame
                .children
                .iter()
                .filter(|child| child.name == "AlternateContent")
                .find_map(|child| child.find(name))
        });
        let Some(position) = position else {
            return Position::default();
        };
        let text = |name: &str| {
            position
                .find(name)
                .map(|child| child.text.trim().to_owned())
        };
        Position {
            relative: position
                .attribute("relativeFrom")
                .unwrap_or_default()
                .to_owned(),
            offset: text("posOffset")
                .and_then(|offset| offset.parse::<f64>().ok())
                .map_or(0.0, |offset| offset / EMU_PER_POINT),
            align: text("align").filter(|align| !align.is_empty()),
            share: text("pctPosHOffset")
                .or_else(|| text("pctPosVOffset"))
                .and_then(|share| share.parse::<f64>().ok())
                .map(|share| share / 100_000.0),
        }
    };
    let is_on = |name: &str| {
        frame
            .attribute(name)
            .is_some_and(|value| matches!(value, "1" | "true"))
    };
    let (mut horizontal, mut vertical) = (position("positionH"), position("positionV"));
    if is_on("simplePos")
        && let Some(place) = frame.child("simplePos")
    {
        for (position, axis) in [(&mut horizontal, "x"), (&mut vertical, "y")] {
            *position = Position {
                relative: "page".into(),
                offset: place.number(axis).unwrap_or(0.0) / EMU_PER_POINT,
                ..Position::default()
            };
        }
    }
    // What a line or a shadow adds to the object keeps the text away too,
    // unless the text follows the shape.
    let effects = ["wrapTopAndBottom", "wrapSquare"]
        .iter()
        .any(|name| frame.child(name).is_some())
        .then(|| frame.child("effectExtent"))
        .flatten();
    let distance = |name: &str, side: &str| {
        let more = effects.and_then(|extent| extent.number(side));
        (frame.number(name).unwrap_or(0.0).max(0.0) + more.unwrap_or(0.0).max(0.0)) / EMU_PER_POINT
    };
    let wraps = ["wrapTopAndBottom", "wrapSquare", "wrapTight", "wrapThrough"]
        .iter()
        .any(|name| frame.child(name).is_some());
    Anchor {
        horizontal,
        vertical,
        // What the text goes round is never behind it, whatever the file
        // says.
        behind: is_on("behindDoc") && !wraps,
        level: frame.number("relativeHeight").unwrap_or(0.0) as i64,
        wrap: if frame.child("wrapTopAndBottom").is_some() {
            Wrap::TopAndBottom
        } else if let Some(square) = ["wrapSquare", "wrapTight", "wrapThrough"]
            .iter()
            .find_map(|name| frame.child(name))
        {
            Wrap::Square(Side::of(square.attribute("wrapText")))
        } else {
            Wrap::None
        },
        distance: [
            distance("distT", "t"),
            distance("distL", "l"),
            distance("distB", "b"),
            distance("distR", "r"),
        ],
        outline: ["wrapTight", "wrapThrough"]
            .iter()
            .find_map(|name| frame.child(name)?.child("wrapPolygon"))
            .map_or_else(Vec::new, outline),
        after: (0, 0),
        on_its_side: false,
    }
}

/// The corners of a `wp:wrapPolygon`, which counts a side as 21,600.
fn outline(polygon: &Element) -> Vec<(f64, f64)> {
    let corners = polygon
        .children
        .iter()
        .take(MAX_OUTLINE)
        .filter_map(|point| Some((point.number("x")? / 21_600.0, point.number("y")? / 21_600.0)))
        .filter(|(x, y)| x.abs() <= 100.0 && y.abs() <= 100.0)
        .collect::<Vec<_>>();
    if corners.len() < 3 {
        return Vec::new();
    }
    corners
}

/// The most corners of an outline that are read.
const MAX_OUTLINE: usize = 4_096;

impl Drawing {
    pub(super) fn shift(&mut self, x: f64, y: f64) {
        for node in &mut self.nodes {
            shift_node(node, x, y);
        }
        for clip in &mut self.clips {
            clip.transform = compose([1.0, 0.0, 0.0, 1.0, x, y], clip.transform);
        }
        shift_masks(&mut self.masks, x, y);
    }
}

/// Moves masks along with the nodes that they are for.
pub(super) fn shift_masks(masks: &mut [MaskDefinition], x: f64, y: f64) {
    for node in masks.iter_mut().flat_map(|mask| &mut mask.nodes) {
        shift_node(node, x, y);
    }
}

/// Moves a node on its page.
pub(super) fn shift_node(node: &mut Node, x: f64, y: f64) {
    let moved = |transform: &mut Matrix| {
        *transform = compose([1.0, 0.0, 0.0, 1.0, x, y], *transform);
    };
    let still = |transform: &Matrix| *transform == crate::ir::IDENTITY;
    match node {
        Node::Text {
            x: left,
            y: top,
            transform,
            runs,
            ..
        } if still(transform) => {
            *left += x;
            *top += y;
            for offset in runs.iter_mut().flat_map(|run| &mut run.glyph_x_offsets) {
                *offset += x;
            }
        }
        Node::Image {
            x: left,
            y: top,
            transform,
            ..
        } if still(transform) => {
            *left += x;
            *top += y;
        }
        // The clips of what is in a group are moved by themselves, and the
        // group's transform would move them once more.
        Node::Group {
            nodes, transform, ..
        } if still(transform) && !nodes.is_empty() => {
            for node in nodes {
                shift_node(node, x, y);
            }
        }
        Node::Path { transform, .. }
        | Node::Text { transform, .. }
        | Node::Image { transform, .. }
        | Node::Group { transform, .. } => moved(transform),
    }
}
