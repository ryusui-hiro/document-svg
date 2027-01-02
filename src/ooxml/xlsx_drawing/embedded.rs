//! Objects of other programs in a worksheet, such as a CAD drawing or a Word
//! document, and form controls. A drawing part holds only a hidden shape for
//! each; its place and the picture that Excel shows of it stand in the
//! worksheet itself, and the rest in VML, where an older Excel had it all.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::controls::control_shapes;
use super::vml::LegacyObject;
use crate::error::{Error, Result};
use crate::ooxml::vml::PictureLook;
use crate::ooxml::{attribute, local_name};
use crate::xml_escape::attr;

const EMU_PER_PIXEL: i64 = 9_525;
const EMU_PER_POINT: f64 = 12_700.0;

fn emu(points: f64) -> i64 {
    (points * EMU_PER_POINT).round() as i64
}

#[derive(Default)]
struct Embedded {
    /// By which the VML part calls it.
    shape: String,
    /// What the program that made it calls itself, or the name of a control.
    name: String,
    control: bool,
    picture: Option<String>,
    printed: bool,
    /// The two corners of its place, as the parts of an anchor.
    corners: [String; 2],
    /// What the VML part says of it.
    legacy: Option<LegacyObject>,
}

/// The objects of a worksheet, from back to front.
pub(in crate::ooxml) struct EmbeddedObjects(Vec<Embedded>);

/// Drawing parts that show the objects.
#[derive(Default)]
pub(in crate::ooxml) struct ObjectDrawings {
    /// With pictures by the relationships of the worksheet.
    pub(in crate::ooxml) of_sheet: Option<Vec<u8>>,
    /// With pictures by the relationships of the VML part.
    pub(in crate::ooxml) of_legacy: Option<Vec<u8>>,
    pub(in crate::ooxml) warnings: Vec<String>,
}

impl EmbeddedObjects {
    /// From the worksheet and what its VML part holds.
    pub(in crate::ooxml) fn read(
        xml: &[u8],
        legacy: Vec<LegacyObject>,
        max_events: usize,
    ) -> Result<Self> {
        let mut objects = read_objects(xml, max_events)?;
        let named = objects
            .iter()
            .map(|object| object.shape.clone())
            .collect::<HashSet<_>>();
        let mut by_shape = HashMap::new();
        for object in legacy {
            if named.contains(&object.id) {
                by_shape.entry(object.id.clone()).or_insert(object);
            } else if object.kind != "Pict" {
                // Before Excel 2010 controls stood in the VML part alone.
                objects.push(Embedded {
                    name: object.kind.clone(),
                    control: true,
                    printed: true,
                    legacy: Some(object),
                    ..Embedded::default()
                });
            }
        }
        for object in &mut objects {
            if object.legacy.is_none() {
                object.legacy = by_shape.remove(&object.shape);
            }
            if let Some(legacy) = &object.legacy {
                object.printed &= legacy.printed && !legacy.hidden;
                if object.corners.iter().any(String::is_empty)
                    && let Some(anchor) = legacy.anchor
                {
                    object.corners = [0, 4].map(|at| {
                        format!(
                            "<col>{}</col><colOff>{}</colOff><row>{}</row><rowOff>{}</rowOff>",
                            anchor[at],
                            anchor[at + 1].saturating_mul(EMU_PER_PIXEL),
                            anchor[at + 2],
                            anchor[at + 3].saturating_mul(EMU_PER_PIXEL)
                        )
                    });
                }
            }
        }
        objects.retain(|object| object.printed);
        Ok(Self(objects))
    }

    /// The cells that the lists among them show.
    pub(in crate::ooxml) fn choices(&self) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .filter_map(|object| object.legacy.as_ref())
            .map(|object| object.choices.as_str())
            .filter(|range| !range.is_empty())
    }

    /// Draws them, with the texts of the cells at each of their ranges.
    pub(in crate::ooxml) fn drawings(
        &self,
        texts: &HashMap<String, Vec<String>>,
    ) -> ObjectDrawings {
        let mut of_sheet = String::new();
        let mut of_legacy = String::new();
        let mut warnings = Vec::new();
        for object in &self.0 {
            let legacy = object.legacy.as_ref();
            let name = attr(&object.name);
            let [from, to] = &object.corners;
            let (open, close) = if !from.is_empty() && !to.is_empty() {
                (
                    format!("<twoCellAnchor><from>{from}</from><to>{to}</to>"),
                    "</twoCellAnchor>",
                )
            } else if let Some((position, size)) =
                legacy.and_then(|object| Some((object.position?, object.size)))
            {
                let [x, y] = position.map(emu);
                let [width, height] = size.map(emu);
                (
                    format!(
                        r#"<absoluteAnchor><pos x="{x}" y="{y}"/><ext cx="{width}" cy="{height}"/>"#
                    ),
                    "</absoluteAnchor>",
                )
            } else {
                (String::new(), "")
            };
            let placed = !open.is_empty();
            let anchor = |drawing: &mut String, content: &str| {
                let _ = write!(drawing, "{open}{content}{close}");
            };
            let picture = match &object.picture {
                Some(id) => Some((&mut of_sheet, id)),
                None => legacy
                    .and_then(|object| object.picture.as_ref())
                    .map(|id| (&mut of_legacy, id)),
            };
            if let Some((drawing, id)) = picture.filter(|_| placed) {
                let look = legacy.map_or_else(PictureLook::default, |object| object.look.clone());
                let frame = |fill: &str, line: &str| {
                    let paint = |color: &str| {
                        if color.is_empty() {
                            "<a:noFill/>".to_owned()
                        } else {
                            format!(r#"<a:solidFill><a:srgbClr val="{color}"/></a:solidFill>"#)
                        }
                    };
                    format!(
                        r#"<sp><nvSpPr><cNvPr id="0" name="{name}"/></nvSpPr><spPr><a:prstGeom prst="rect"/>{}<a:ln w="{EMU_PER_PIXEL}">{}</a:ln></spPr></sp>"#,
                        paint(fill),
                        paint(line)
                    )
                };
                let paints = legacy.filter(|object| object.kind == "Pict");
                if let Some(fill) = paints.and_then(|object| object.fill.as_deref()) {
                    anchor(drawing, &frame(fill, ""));
                }
                anchor(
                    drawing,
                    &format!(
                        r#"<pic><nvPicPr><cNvPr id="0" name="{name}"/></nvPicPr><blipFill>{}</blipFill><spPr/></pic>"#,
                        look.fill(id)
                    ),
                );
                if let Some(line) = paints.and_then(|object| object.line.as_deref()) {
                    anchor(drawing, &frame("", line));
                }
                continue;
            }
            let shapes = legacy
                .filter(|_| object.control && placed)
                .and_then(|object| {
                    let choices = texts.get(&object.choices).map_or(&[][..], Vec::as_slice);
                    Some((control_shapes(object, choices)?, object.size))
                });
            if let Some((shapes, size)) = shapes {
                let [width, height] = size.map(emu);
                anchor(
                    &mut of_sheet,
                    &format!(
                        r#"<grpSp><nvGrpSpPr><cNvPr id="0" name="{name}"/></nvGrpSpPr><grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{width}" cy="{height}"/><a:chOff x="0" y="0"/><a:chExt cx="{width}" cy="{height}"/></a:xfrm></grpSpPr>{shapes}</grpSp>"#
                    ),
                );
                continue;
            }
            warnings.push(format!(
                "XLSX {} {:?} has no picture in the file and is not drawn",
                if object.control {
                    "form control"
                } else {
                    "embedded object"
                },
                object.name
            ));
        }
        let part = |drawing: String| {
            (!drawing.is_empty()).then(|| {
                format!(
                    r#"<wsDr xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">{drawing}</wsDr>"#
                )
                .into_bytes()
            })
        };
        ObjectDrawings {
            of_sheet: part(of_sheet),
            of_legacy: part(of_legacy),
            warnings,
        }
    }
}

/// What the worksheet itself says of its objects and controls.
fn read_objects(xml: &[u8], max_events: usize) -> Result<Vec<Embedded>> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut objects = Vec::new();
    let mut current = None::<Embedded>;
    let mut corner = None::<usize>;
    let mut field = None::<String>;
    // What an older Excel reads instead of the object before it.
    let mut fallback = 0usize;
    let read = |start: &BytesStart<'_>| Embedded {
        shape: attribute(start, b"shapeId").unwrap_or_default(),
        name: attribute(start, b"progId")
            .or_else(|| attribute(start, b"name"))
            .unwrap_or_default(),
        control: local_name(start.name().as_ref()) == b"control",
        printed: true,
        ..Embedded::default()
    };
    for events in 0.. {
        if events > max_events {
            return Err(Error::InvalidInput(format!(
                "worksheet XML exceeds {max_events} events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => match local_name(start.name().as_ref()) {
                b"Fallback" => fallback += 1,
                b"oleObject" | b"control" if fallback == 0 => current = Some(read(&start)),
                b"objectPr" | b"controlPr" => {
                    if let Some(object) = &mut current {
                        object.picture = attribute(&start, b"id");
                        object.printed =
                            !matches!(attribute(&start, b"print").as_deref(), Some("0" | "false"));
                    }
                }
                b"from" => corner = Some(0),
                b"to" => corner = Some(1),
                name if corner.is_some() => {
                    field = std::str::from_utf8(name)
                        .ok()
                        .filter(|name| matches!(*name, "col" | "colOff" | "row" | "rowOff"))
                        .map(str::to_owned);
                }
                _ => {}
            },
            Event::Empty(start) => {
                if matches!(local_name(start.name().as_ref()), b"oleObject" | b"control")
                    && fallback == 0
                {
                    objects.push(read(&start));
                }
            }
            Event::Text(text) => {
                if let (Some(object), Some(corner), Some(field)) = (&mut current, corner, &field)
                    && let Some(value) = std::str::from_utf8(&text)
                        .ok()
                        .and_then(|text| text.trim().parse::<i64>().ok())
                {
                    let _ = write!(object.corners[corner], "<{field}>{value}</{field}>");
                }
            }
            Event::End(end) => match local_name(end.name().as_ref()) {
                b"Fallback" => fallback = fallback.saturating_sub(1),
                b"oleObject" | b"control" => {
                    objects.extend(current.take());
                }
                b"from" | b"to" => corner = None,
                _ => field = None,
            },
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(objects)
}
