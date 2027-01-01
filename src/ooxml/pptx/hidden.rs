//! Objects that the selection pane hides (`<p:cNvPr hidden="1">`).

use std::ops::Range;

use quick_xml::Reader;
use quick_xml::events::Event;

use super::{attribute, local_name};

/// `xml` without the objects that PowerPoint does not draw. With
/// `keeps_placeholders`, as for a layout or a master, a hidden placeholder
/// stays, since a slide takes its place and its look from it.
pub(super) fn without_hidden(xml: Vec<u8>, keeps_placeholders: bool) -> Vec<u8> {
    if !xml.windows(8).any(|name| name == b" hidden=") {
        return xml;
    }
    let mut cut = Vec::new();
    for range in hidden_objects(&xml, keeps_placeholders) {
        // One in a hidden group is gone with it.
        while cut
            .last()
            .is_some_and(|last: &Range<usize>| range.start <= last.start)
        {
            cut.pop();
        }
        cut.push(range);
    }
    let mut kept = Vec::with_capacity(xml.len());
    let mut at = 0;
    for range in cut {
        kept.extend_from_slice(&xml[at..range.start]);
        at = range.end;
    }
    kept.extend_from_slice(&xml[at..]);
    kept
}

struct Object {
    start: usize,
    hidden: bool,
    placeholder: bool,
}

/// Where the hidden objects stand, each after those inside it.
fn hidden_objects(xml: &[u8], keeps_placeholders: bool) -> Vec<Range<usize>> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut open = Vec::<Object>::new();
    let mut found = Vec::new();
    loop {
        let start = reader.buffer_position() as usize;
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(tag)) if is_object(local_name(tag.name().as_ref())) => {
                open.push(Object {
                    start,
                    hidden: false,
                    placeholder: false,
                });
            }
            Ok(Event::Start(tag) | Event::Empty(tag)) => {
                let Some(object) = open.last_mut() else {
                    buffer.clear();
                    continue;
                };
                match local_name(tag.name().as_ref()) {
                    b"cNvPr" => {
                        object.hidden |= matches!(
                            attribute(&tag, b"hidden").as_deref(),
                            Some("1" | "true" | "on")
                        );
                    }
                    b"ph" => object.placeholder = true,
                    _ => {}
                }
            }
            Ok(Event::End(tag)) if is_object(local_name(tag.name().as_ref())) => {
                if let Some(object) = open.pop()
                    && object.hidden
                    && !(keeps_placeholders && object.placeholder)
                {
                    found.push(object.start..reader.buffer_position() as usize);
                }
            }
            Ok(Event::Eof) | Err(_) => return found,
            _ => {}
        }
        buffer.clear();
    }
}

fn is_object(name: &[u8]) -> bool {
    matches!(
        name,
        b"sp" | b"pic" | b"cxnSp" | b"graphicFrame" | b"grpSp" | b"contentPart"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(xml: &str, keeps_placeholders: bool) -> String {
        String::from_utf8(without_hidden(xml.into(), keeps_placeholders)).unwrap()
    }

    #[test]
    fn hidden_objects_are_left_out() {
        let xml = r#"<p:spTree><p:sp><p:cNvPr id="2" hidden="1"/></p:sp><p:sp><p:cNvPr id="3" hidden="0"/></p:sp><p:grpSp><p:cNvPr id="4"/><p:pic><p:cNvPr id="5" hidden="true"/></p:pic></p:grpSp></p:spTree>"#;
        assert_eq!(
            cut(xml, false),
            r#"<p:spTree><p:sp><p:cNvPr id="3" hidden="0"/></p:sp><p:grpSp><p:cNvPr id="4"/></p:grpSp></p:spTree>"#
        );
        let group = r#"<a><p:grpSp><p:cNvPr hidden="1"/><p:sp><p:cNvPr hidden="1"/></p:sp><p:sp><p:cNvPr id="6"/></p:sp></p:grpSp></a>"#;
        assert_eq!(cut(group, false), "<a></a>");
    }

    #[test]
    fn a_hidden_placeholder_still_shapes_the_slides() {
        let xml = r#"<a><p:sp><p:cNvPr hidden="1"/><p:nvPr><p:ph/></p:nvPr></p:sp></a>"#;
        assert_eq!(cut(xml, true), xml);
        assert_eq!(cut(xml, false), "<a></a>");
    }
}
