//! Repeated presentation attributes moved into one `<style>` rule each.
//!
//! A worksheet writes `font-family="Calibri, Arial, 'Yu Gothic', sans-serif"
//! font-size="11" fill="#000000"` on every cell; here each such set of
//! attributes becomes one rule (`.a{font-family:…;font-size:11px;fill:#000000}`)
//! and the elements carry `class="a"` instead. What is drawn does not change:
//! a class rule sets a property on the element exactly as the presentation
//! attribute it replaces did, since nothing else in the document styles it.
//!
//! That premise is checked, not assumed. A document that already has a
//! `<style>` element, `class` attributes or animation is returned unchanged:
//! moving an attribute into a class rule raises it above a type selector in
//! an existing stylesheet, and animations of presentation attributes are not
//! something to second-guess. Inline `style` attributes are fine; they beat a
//! class rule just as they beat the attribute.

use std::collections::HashMap;
use std::io::Cursor;

use quick_xml::escape::minimal_escape;
use quick_xml::events::{BytesEnd, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};

use crate::error::{Error, Result};

/// Presentation attributes that are also CSS properties, and so can move into
/// a rule. Geometry (`x`, `d`, `transform`) and references that differ per
/// element stay where they are.
const MOVABLE: &[&str] = &[
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "text-anchor",
    "opacity",
];

/// One element's movable attributes, in document order, as `name:value`
/// declarations: the key that elements with the same style share.
fn declarations(element: &BytesStart<'_>) -> Result<Option<String>> {
    let mut declarations = String::new();
    for attribute in element.attributes() {
        let attribute = attribute.map_err(|error| Error::InvalidInput(error.to_string()))?;
        let Ok(name) = std::str::from_utf8(attribute.key.as_ref()) else {
            continue;
        };
        if !MOVABLE.contains(&name) {
            continue;
        }
        let value = attribute
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|error| Error::InvalidInput(error.to_string()))?;
        let Some(value) = css_value(name, value.trim()) else {
            // Something a rule cannot say the same way: leave the element.
            return Ok(None);
        };
        if !declarations.is_empty() {
            declarations.push(';');
        }
        declarations.push_str(name);
        declarations.push(':');
        declarations.push_str(&value);
    }
    Ok((!declarations.is_empty()).then_some(declarations))
}

/// A presentation attribute's value as a CSS declaration value. A bare number
/// is a length in user units in an attribute but invalid CSS for `font-size`,
/// so lengths get `px`, which is one user unit. Values that could end or
/// escape a declaration are refused.
fn css_value(name: &str, value: &str) -> Option<String> {
    if value.is_empty()
        || value
            .bytes()
            .any(|byte| matches!(byte, b';' | b'{' | b'}' | b'<' | b'\\' | b'/' | b'!'))
    {
        return None;
    }
    let is_length = matches!(
        name,
        "font-size" | "stroke-width" | "stroke-dashoffset" | "stroke-dasharray"
    );
    if !is_length {
        return Some(value.to_owned());
    }
    let mut out = String::with_capacity(value.len() + 4);
    for (index, part) in value
        .split(|character: char| character == ',' || character.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .enumerate()
    {
        if index > 0 {
            out.push(' ');
        }
        out.push_str(part);
        if part.parse::<f64>().is_ok_and(f64::is_finite) {
            out.push_str("px");
        }
    }
    Some(out)
}

/// Short class names in order of use: `a` … `z`, then `a0`, `a1`, …
fn class_name(index: usize) -> String {
    const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
    const REST: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut name = String::new();
    name.push(LETTERS[index % LETTERS.len()] as char);
    let mut rest = index / LETTERS.len();
    while rest > 0 {
        rest -= 1;
        name.push(REST[rest % REST.len()] as char);
        rest /= REST.len();
    }
    name
}

/// Rewrite `svg` with repeated presentation attribute sets as classes, or
/// return `None` when the document is not one this can do safely or nothing
/// would get shorter.
pub(super) fn style_classes(svg: &[u8]) -> Result<Option<Vec<u8>>> {
    let text = std::str::from_utf8(svg)
        .map_err(|error| Error::InvalidInput(format!("SVG is not valid UTF-8: {error}")))?;
    // First pass: is it safe, and which sets repeat?
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut reader = Reader::from_str(text);
    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Start(element) | Event::Empty(element)) => {
                let local = element.local_name();
                if matches!(
                    local.as_ref(),
                    b"style" | b"animate" | b"animateColor" | b"animateTransform" | b"set"
                ) {
                    return Ok(None);
                }
                if element
                    .attributes()
                    .flatten()
                    .any(|attribute| attribute.key.as_ref() == b"class")
                {
                    return Ok(None);
                }
                if let Some(key) = declarations(&element)? {
                    *counts.entry(key).or_default() += 1;
                }
            }
            Ok(_) => {}
            Err(error) => {
                return Err(Error::InvalidInput(format!(
                    "failed to parse SVG input: {error}"
                )));
            }
        }
    }
    // A set earns a class when writing it once in the stylesheet and a
    // `class` on each element is shorter than repeating it. The commonest
    // sets get the shortest names.
    let mut repeated: Vec<(String, usize)> =
        counts.into_iter().filter(|(_, count)| *count > 1).collect();
    repeated.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut classes: HashMap<String, String> = HashMap::new();
    let mut stylesheet = String::new();
    for (key, count) in repeated {
        let name = class_name(classes.len());
        // Roughly what the attributes cost on one element against
        // ` class="a"`; the rule itself is paid once.
        let attribute_bytes = key.len() + 4 * key.matches(';').count() + 4;
        let class_bytes = name.len() + 9;
        let rule_bytes = name.len() + key.len() + 3;
        if count * attribute_bytes <= count * class_bytes + rule_bytes {
            continue;
        }
        stylesheet.push('.');
        stylesheet.push_str(&name);
        stylesheet.push('{');
        stylesheet.push_str(&key);
        stylesheet.push('}');
        classes.insert(key, name);
    }
    if classes.is_empty() {
        return Ok(None);
    }

    // Second pass: write it out, with the stylesheet as the root's first
    // child so that it comes before everything it styles.
    let mut writer = Writer::new(Cursor::new(Vec::with_capacity(svg.len())));
    let mut reader = Reader::from_str(text);
    let mut root_open = false;
    let write = |writer: &mut Writer<Cursor<Vec<u8>>>, event: Event<'_>| {
        writer
            .write_event(event)
            .map_err(|error| Error::InvalidInput(error.to_string()))
    };
    loop {
        let event = reader
            .read_event()
            .map_err(|error| Error::InvalidInput(format!("failed to parse SVG input: {error}")))?;
        match event {
            Event::Eof => break,
            Event::Start(element) => {
                let element = with_class(element, &classes)?;
                write(&mut writer, Event::Start(element))?;
                if !root_open {
                    root_open = true;
                    write(&mut writer, Event::Start(BytesStart::new("style")))?;
                    write(
                        &mut writer,
                        Event::Text(BytesText::from_escaped(minimal_escape(stylesheet.as_str()))),
                    )?;
                    write(&mut writer, Event::End(BytesEnd::new("style")))?;
                }
            }
            Event::Empty(element) => {
                let element = with_class(element, &classes)?;
                write(&mut writer, Event::Empty(element))?;
            }
            other => write(&mut writer, other)?,
        }
    }
    if !root_open {
        return Ok(None);
    }
    let rewritten = writer.into_inner().into_inner();
    Ok((rewritten.len() < svg.len()).then_some(rewritten))
}

/// `element` with its movable attributes replaced by `class`, where its set
/// has one; otherwise `element` as it was, byte for byte.
fn with_class<'a>(
    element: BytesStart<'a>,
    classes: &HashMap<String, String>,
) -> Result<BytesStart<'a>> {
    let Some(name) = declarations(&element)?.and_then(|key| classes.get(&key)) else {
        return Ok(element);
    };
    let mut rewritten = BytesStart::new(
        std::str::from_utf8(element.name().as_ref())
            .map_err(|error| Error::InvalidInput(error.to_string()))?
            .to_owned(),
    );
    let mut placed = false;
    for attribute in element.attributes() {
        let attribute = attribute.map_err(|error| Error::InvalidInput(error.to_string()))?;
        let movable =
            std::str::from_utf8(attribute.key.as_ref()).is_ok_and(|key| MOVABLE.contains(&key));
        if movable {
            if !placed {
                rewritten.push_attribute(("class", name.as_str()));
                placed = true;
            }
        } else {
            rewritten.push_attribute(attribute);
        }
    }
    Ok(rewritten)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classes(svg: &str) -> Option<String> {
        style_classes(svg.as_bytes())
            .unwrap()
            .map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn repeated_styles_become_one_rule_each() {
        let cell = |x: u32| {
            format!(
                "<text x=\"{x}\" font-family=\"Calibri, &apos;Yu Gothic&apos;\" font-size=\"11\" fill=\"#000000\">v</text>"
            )
        };
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\">\n  {}\n  {}\n  {}\n  <path d=\"M0 0h1\" stroke=\"#FF0000\" stroke-width=\"0.5\" stroke-dasharray=\"1,2\"/><path d=\"M0 1h1\" stroke=\"#FF0000\" stroke-width=\"0.5\" stroke-dasharray=\"1,2\"/><path d=\"M0 2h1\" stroke=\"#FF0000\" stroke-width=\"0.5\" stroke-dasharray=\"1,2\"/>\n  <rect width=\"1\" fill=\"#00FF00\"/>\n</svg>",
            cell(1),
            cell(2),
            cell(3)
        );
        let out = classes(&svg).unwrap();
        assert!(
            out.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\"><style>.a{font-family:Calibri, 'Yu Gothic';font-size:11px;fill:#000000}.b{stroke:#FF0000;stroke-width:0.5px;stroke-dasharray:1px 2px}</style>"),
            "{out}"
        );
        assert!(out.contains("<text x=\"2\" class=\"a\">v</text>"), "{out}");
        assert!(out.contains("<path d=\"M0 1h1\" class=\"b\"/>"), "{out}");
        // A style used once stays an attribute.
        assert!(
            out.contains("<rect width=\"1\" fill=\"#00FF00\"/>"),
            "{out}"
        );
    }

    #[test]
    fn documents_with_their_own_styling_are_left_alone() {
        let body = "<path fill=\"red\" d=\"M0 0\"/><path fill=\"red\" d=\"M0 0\"/><path fill=\"red\" d=\"M0 0\"/>";
        for extra in [
            "<style>path{fill:blue}</style>",
            "<g class=\"x\"/>",
            "<animate attributeName=\"fill\" to=\"blue\"/>",
            "<set attributeName=\"fill\" to=\"blue\"/>",
        ] {
            let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\">{extra}{body}</svg>");
            assert_eq!(classes(&svg), None, "{extra}");
        }
        let lone =
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><path fill=\"red\" d=\"M0 0\"/></svg>";
        assert_eq!(classes(lone), None);
    }

    #[test]
    fn class_names_stay_short_and_distinct() {
        let names: Vec<String> = (0..2000).map(class_name).collect();
        assert_eq!(&names[..3], ["a", "b", "c"]);
        assert_eq!(names[26], "a0");
        let unique: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len());
        assert!(
            names
                .iter()
                .all(|name| name.as_bytes()[0].is_ascii_lowercase())
        );
    }
}
