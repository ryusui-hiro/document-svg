//! Objects of other programs in a worksheet, such as a CAD drawing or a Word
//! document. A drawing part holds only a hidden shape for each; its place and
//! the picture that Excel shows of it stand in the worksheet itself.

use std::fmt::Write as _;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::error::{Error, Result};
use crate::ooxml::{attribute, local_name};
use crate::xml_escape::attr;

#[derive(Default)]
struct Embedded {
    /// What the program that made it calls itself, or the name of a control.
    name: String,
    control: bool,
    picture: Option<String>,
    printed: bool,
    /// The two corners of its place, as the parts of an anchor.
    corners: [String; 2],
}

/// The objects of a worksheet as a drawing part of pictures, if it has any,
/// and what to say of those without one.
pub(in crate::ooxml) fn embedded_objects(
    xml: &[u8],
    max_events: usize,
) -> Result<(Option<Vec<u8>>, Vec<String>)> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut warnings = Vec::new();
    let mut drawing = String::new();
    let mut current = None::<Embedded>;
    let mut corner = None::<usize>;
    let mut field = None::<String>;
    // What an older Excel reads instead of the object before it.
    let mut fallback = 0usize;
    let mut finish = |object: Embedded, warnings: &mut Vec<String>| {
        if !object.printed {
            return;
        }
        let [from, to] = &object.corners;
        match &object.picture {
            Some(id) if !from.is_empty() && !to.is_empty() => {
                let _ = write!(
                    drawing,
                    r#"<twoCellAnchor><from>{from}</from><to>{to}</to><pic><nvPicPr><cNvPr id="0" name="{}"/></nvPicPr><blipFill><blip r:embed="{}"/></blipFill><spPr/></pic></twoCellAnchor>"#,
                    attr(&object.name),
                    attr(id),
                );
            }
            _ => warnings.push(format!(
                "XLSX {} {:?} has no picture in the file and is not drawn",
                if object.control {
                    "form control"
                } else {
                    "embedded object"
                },
                object.name
            )),
        }
    };
    let read = |start: &BytesStart<'_>| Embedded {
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
                    finish(read(&start), &mut warnings);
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
                    if let Some(object) = current.take() {
                        finish(object, &mut warnings);
                    }
                }
                b"from" | b"to" => corner = None,
                _ => field = None,
            },
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    let drawing = (!drawing.is_empty()).then(|| {
        format!(
            r#"<wsDr xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">{drawing}</wsDr>"#
        )
        .into_bytes()
    });
    Ok((drawing, warnings))
}
