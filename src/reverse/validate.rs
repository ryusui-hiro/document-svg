//! Checks that an input SVG can only draw: no scripts, foreign content,
//! external references, entity declarations or CSS that reaches outside
//! the document.

use base64::Engine;
use quick_xml::Reader;
use quick_xml::events::Event;

use super::{MAX_NESTED_SVG_DEPTH, MAX_SVG_ELEMENT_DEPTH, push_style_text};
use crate::error::{Error, Result};
use crate::ooxml::{decode_xml_reference, local_name};

/// Refuse an SVG that could do anything but draw: scripts, foreign content,
/// external references, entity declarations and CSS that reaches outside the
/// document. Shared with the draw.io reader, which embeds SVG pictures.
pub(crate) fn validate_svg_document(bytes: &[u8], depth: usize) -> Result<()> {
    if depth > MAX_NESTED_SVG_DEPTH {
        return Err(Error::LimitExceeded(format!(
            "nested SVG depth exceeds {MAX_NESTED_SVG_DEPTH}"
        )));
    }
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut saw_root = false;
    let mut root_closed = false;
    let mut element_depth = 0usize;
    let mut style_depth = None::<usize>;
    let mut style_text = String::new();
    loop {
        match reader.read_event_into(&mut buffer)? {
            Event::DocType(doctype) => {
                // Every draw.io SVG export starts with the standard SVG 1.1
                // document type, so refusing all of them would refuse the
                // files this converter most needs to read. What has to stay
                // out is an entity declaration, which needs an internal subset;
                // an external DTD is never fetched by this reader or written to
                // the output.
                let text = doctype
                    .decode()
                    .map_err(|error| {
                        Error::InvalidInput(format!("invalid SVG document type: {error}"))
                    })?
                    .to_ascii_uppercase();
                if text.contains('[') || text.contains("ENTITY") {
                    return Err(Error::InvalidInput(
                        "SVG document type entities are not allowed".into(),
                    ));
                }
            }
            Event::PI(_) => {
                return Err(Error::InvalidInput(
                    "SVG processing instructions are not allowed".into(),
                ));
            }
            // A reference inside a style rule is reported separately from the
            // text around it, so `u&#114;l(...)` would slip past a check that
            // only ever sees one chunk at a time. Resolving each reference into
            // the same buffer as the text, and checking the whole rule once the
            // element closes, is what makes the check see what CSS will.
            Event::GeneralRef(reference) if style_depth.is_some() => {
                push_style_text(
                    &mut style_text,
                    &decode_xml_reference(&reference, "SVG CSS")?,
                )?;
            }
            Event::Start(start) => {
                if root_closed {
                    return Err(Error::InvalidInput(
                        "input contains content after the SVG root".into(),
                    ));
                }
                if !saw_root {
                    if local_name(start.name().as_ref()) != b"svg" {
                        return Err(Error::InvalidInput(
                            "input must have an <svg> root element".into(),
                        ));
                    }
                    validate_svg_root_namespace(&start)?;
                    saw_root = true;
                }
                validate_svg_element(&start, reader.decoder(), depth)?;
                if local_name(start.name().as_ref()).eq_ignore_ascii_case(b"style") {
                    style_depth = Some(element_depth + 1);
                }
                element_depth += 1;
                if element_depth > MAX_SVG_ELEMENT_DEPTH {
                    return Err(Error::LimitExceeded(format!(
                        "SVG elements are nested more than {MAX_SVG_ELEMENT_DEPTH} levels deep"
                    )));
                }
            }
            Event::Empty(start) => {
                if root_closed {
                    return Err(Error::InvalidInput(
                        "input contains content after the SVG root".into(),
                    ));
                }
                if !saw_root {
                    if local_name(start.name().as_ref()) != b"svg" {
                        return Err(Error::InvalidInput(
                            "input must have an <svg> root element".into(),
                        ));
                    }
                    validate_svg_root_namespace(&start)?;
                    saw_root = true;
                    root_closed = true;
                }
                validate_svg_element(&start, reader.decoder(), depth)?;
            }
            Event::Text(text) => {
                let value = text.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid SVG text encoding: {error}"))
                })?;
                if (!saw_root || root_closed) && !value.trim().is_empty() {
                    return Err(Error::InvalidInput(
                        "input contains text outside the SVG root".into(),
                    ));
                }
                if style_depth.is_some() {
                    push_style_text(&mut style_text, &value)?;
                }
            }
            Event::CData(text) => {
                if !saw_root || root_closed {
                    return Err(Error::InvalidInput(
                        "input contains CDATA outside the SVG root".into(),
                    ));
                }
                if style_depth.is_some() {
                    let value = String::from_utf8_lossy(text.as_ref());
                    push_style_text(&mut style_text, &value)?;
                }
            }
            Event::End(end) => {
                element_depth = element_depth.saturating_sub(1);
                if element_depth == 0 {
                    root_closed = true;
                }
                if local_name(end.name().as_ref()).eq_ignore_ascii_case(b"style") {
                    style_depth = None;
                    validate_css_references(&style_text)?;
                    style_text.clear();
                }
            }
            Event::Eof => {
                if !style_text.is_empty() {
                    validate_css_references(&style_text)?;
                }
                break;
            }
            _ => {}
        }
        buffer.clear();
    }
    if !saw_root || !root_closed {
        return Err(Error::InvalidInput(
            "input does not contain an SVG root".into(),
        ));
    }
    Ok(())
}

fn validate_svg_root_namespace(start: &quick_xml::events::BytesStart<'_>) -> Result<()> {
    let raw_name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
    let namespace_key = raw_name.split_once(':').map_or_else(
        || "xmlns".to_owned(),
        |(prefix, _)| format!("xmlns:{prefix}"),
    );
    let mut namespace = None::<String>;
    for item in start.attributes().with_checks(true) {
        let item = item
            .map_err(|error| Error::InvalidInput(format!("invalid SVG root attribute: {error}")))?;
        if item.key.as_ref() == namespace_key.as_bytes() {
            namespace = Some(String::from_utf8_lossy(item.value.as_ref()).into_owned());
        }
    }
    if raw_name.contains(':') && namespace.as_deref() != Some("http://www.w3.org/2000/svg") {
        return Err(Error::InvalidInput(
            "prefixed SVG root must use the SVG namespace".into(),
        ));
    }
    if namespace
        .as_deref()
        .is_some_and(|value| value != "http://www.w3.org/2000/svg")
    {
        return Err(Error::InvalidInput(
            "SVG root uses an unsupported namespace".into(),
        ));
    }
    Ok(())
}

fn validate_svg_element(
    start: &quick_xml::events::BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    depth: usize,
) -> Result<()> {
    let name = String::from_utf8_lossy(local_name(start.name().as_ref())).to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "script"
            | "foreignobject"
            | "iframe"
            | "object"
            | "embed"
            | "animate"
            | "animatetransform"
            | "animatemotion"
            | "discard"
            | "set"
    ) {
        return Err(Error::InvalidInput(format!(
            "active SVG element <{name}> is not allowed"
        )));
    }
    for item in start.attributes().with_checks(true) {
        let item =
            item.map_err(|error| Error::InvalidInput(format!("invalid SVG attribute: {error}")))?;
        let key = String::from_utf8_lossy(local_name(item.key.as_ref())).to_ascii_lowercase();
        let value = item
            .decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, decoder)?
            .into_owned();
        if key.starts_with("on") || key == "base" {
            return Err(Error::InvalidInput(format!(
                "SVG event attribute {key} is not allowed"
            )));
        }
        if key == "href" {
            validate_svg_href(&value, depth)?;
        }
        if !is_inert_text_attribute(&key) {
            validate_css_references(&value)?;
        }
    }
    Ok(())
}

fn validate_svg_href(value: &str, depth: usize) -> Result<()> {
    let value = value.trim();
    if value.is_empty() || value.starts_with('#') {
        return Ok(());
    }
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("data:image/png;")
        || lower.starts_with("data:image/jpeg;")
        || lower.starts_with("data:image/gif;")
        || lower.starts_with("data:image/webp;")
        || lower.starts_with("data:image/bmp;")
    {
        return Ok(());
    }
    if lower.starts_with("data:image/svg+xml;base64,") {
        let encoded = value
            .split_once(',')
            .map(|(_, data)| data)
            .unwrap_or_default();
        let compact = encoded
            .bytes()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect::<Vec<_>>();
        let nested = base64::engine::general_purpose::STANDARD
            .decode(compact)
            .map_err(|error| {
                Error::InvalidInput(format!("invalid nested SVG data URI: {error}"))
            })?;
        return validate_svg_document(&nested, depth + 1);
    }
    Err(Error::InvalidInput(format!(
        "external or active SVG reference is not allowed: {}",
        value.chars().take(80).collect::<String>()
    )))
}

/// Attributes that carry document text and that no renderer reads as CSS or
/// as a reference, so the CSS rules would only reject ordinary text with a
/// backslash or a `/*` in it: a Windows path in a PDF text run's
/// `aria-label`, or an image's alt text.
///
/// `content` is where draw.io keeps a copy of the diagram; this converter
/// parses it as XML before trusting it. `aria-*` and `data-*` values are
/// accessibility and application data, never style, paint or links. Only
/// the attribute name decides, so `style`, presentation attributes and
/// `href` stay checked.
pub(crate) fn is_inert_text_attribute(key: &str) -> bool {
    key == "content" || key.starts_with("aria-") || key.starts_with("data-")
}

pub(crate) fn validate_css_references(value: &str) -> Result<()> {
    let lower = value.to_ascii_lowercase();
    if lower.contains('\\') || lower.contains("/*") {
        return Err(Error::InvalidInput(
            "SVG CSS escapes and comments are not allowed".into(),
        ));
    }
    if lower.contains("@import") || lower.contains("javascript:") {
        return Err(Error::InvalidInput(
            "external or active SVG CSS is not allowed".into(),
        ));
    }
    let mut remainder = value;
    while let Some(index) = remainder.to_ascii_lowercase().find("url(") {
        let after = &remainder[index + 4..];
        let Some(end) = after.find(')') else {
            return Err(Error::InvalidInput("unterminated SVG CSS url()".into()));
        };
        let target = after[..end]
            .trim()
            .trim_matches(|character| matches!(character, '\'' | '"'));
        if !target.starts_with('#') {
            return Err(Error::InvalidInput(
                "external SVG CSS url() reference is not allowed".into(),
            ));
        }
        remainder = &after[end + 1..];
    }
    Ok(())
}

#[cfg(test)]
mod css_reference_tests {
    use super::*;

    #[test]
    fn text_attributes_may_hold_backslashes_and_comment_markers() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><text x="1" y="5" aria-label="C:\Users\me /* note */" data-source-id="font:\F1"><tspan>C:\Users\me</tspan></text></svg>"#;
        validate_svg_document(svg, 0).unwrap();
    }

    #[test]
    fn style_and_presentation_attributes_stay_checked() {
        for attribute in [
            r#"style="fill:u\rl(https://example.com/x)""#,
            r#"fill="u\rl(https://example.com/x)""#,
            r#"style="fill:red/* x */""#,
        ] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="5" height="5" {attribute}/></svg>"#
            );
            assert!(
                validate_svg_document(svg.as_bytes(), 0).is_err(),
                "{attribute}"
            );
        }
    }
}
