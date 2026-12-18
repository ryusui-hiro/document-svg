//! Bounded XMind mind-map package preview.
//!
//! XMind packages are ZIP containers with either content.xml or content.json.
//! This adapter renders root and attached topic titles as a safe outline.

use std::io::Cursor;
use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::Event;
use serde_json::Value;

use crate::convert::{ConvertOptions, PageConsumer, read_limited_file};
use crate::document::html::{HtmlBlock, render_blocks_to_pages_with_warnings};
use crate::error::{Error, Result};
use crate::ooxml::local_name;
use crate::ooxml::{ZipLimits, ZipPackage, invalid_archive};

const MAX_XMIND_INPUT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_XMIND_ENTRIES: usize = 100_000;
const MAX_XMIND_PART_BYTES: u64 = 64 * 1024 * 1024;
const MAX_XMIND_EXPANDED_BYTES: u64 = 256 * 1024 * 1024;
const XMIND_ZIP_LIMITS: ZipLimits = ZipLimits {
    entries: MAX_XMIND_ENTRIES,
    entry_bytes: MAX_XMIND_PART_BYTES,
    total_bytes: MAX_XMIND_EXPANDED_BYTES,
};
const MAX_XMIND_XML_EVENTS: usize = 1_000_000;
const MAX_XMIND_XML_DEPTH: usize = 256;
const MAX_XMIND_TOPICS: usize = 200_000;
const MAX_XMIND_TEXT_BYTES: usize = 64 * 1024 * 1024;

/// How much of `content.xml` or `content.json` is read to tell an XMind map
/// from another ZIP package that has a part of that name.
const XMIND_SNIFF_BYTES: u64 = 256 * 1024;

/// Whether a ZIP file is an XMind map, by XMind's own markers rather than
/// by part names alone (ODF packages, for one, also have a `content.xml`):
/// a `content.xml` whose root element is XMind's `xmap-content` (XMind 8,
/// and the compatibility copy newer versions keep), or a `content.json`
/// that holds a sheet's `rootTopic` (XMind Zen and later).
///
/// Only the signature, the central directory and the start of those parts
/// are read.
pub(crate) fn looks_like_xmind_archive(path: &Path) -> bool {
    let Some(mut package) = ZipPackage::sniff(path, XMIND_ZIP_LIMITS) else {
        return false;
    };
    if package
        .read_prefix("content.xml", XMIND_SNIFF_BYTES)
        .ok()
        .flatten()
        .is_some_and(|prefix| xml_root_is_xmap_content(&prefix))
    {
        return true;
    }
    package
        .read_prefix("content.json", XMIND_SNIFF_BYTES)
        .ok()
        .flatten()
        .is_some_and(|prefix| json_holds_root_topic(&prefix))
}

/// Whether the first element of an XML document (or of its start) is
/// XMind's `xmap-content`.
fn xml_root_is_xmap_content(prefix: &[u8]) -> bool {
    let mut reader = Reader::from_reader(prefix);
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(element) | Event::Empty(element)) => {
                return local_name(element.name().as_ref()) == b"xmap-content";
            }
            Ok(Event::DocType(_) | Event::Eof) | Err(_) => return false,
            Ok(_) => {}
        }
        buffer.clear();
    }
}

/// Whether the start of a JSON document is an XMind sheet list (or sheet):
/// an array or object that names a `rootTopic`.
fn json_holds_root_topic(prefix: &[u8]) -> bool {
    let text = String::from_utf8_lossy(prefix);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    (text.starts_with('[') || text.starts_with('{')) && text.contains("\"rootTopic\"")
}

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let bytes = read_limited_file(
        path,
        options.max_input_bytes.min(MAX_XMIND_INPUT_BYTES),
        "XMind input",
    )?;
    let mut package = ZipPackage::from_reader_with_limits(Cursor::new(bytes), XMIND_ZIP_LIMITS)
        .map_err(|error| invalid_archive("XMind", error))?;
    let mut warnings = vec![
        "XMind relationships, notes, attachments, hyperlinks, and canvas coordinates are omitted"
            .to_owned(),
    ];
    let blocks = if let Some(bytes) = package.read_optional("content.xml")? {
        parse_xml(&bytes, options.max_xml_events)?
    } else if let Some(bytes) = package.read_optional("content.json")? {
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|error| Error::InvalidInput(format!("invalid XMind content.json: {error}")))?;
        parse_json(&value)?
    } else {
        return Err(Error::InvalidInput(
            "XMind package contains neither content.xml nor content.json".into(),
        ));
    };
    if blocks.is_empty() {
        return Err(Error::InvalidInput(
            "XMind content contains no topic titles".into(),
        ));
    }
    render_blocks_to_pages_with_warnings(&blocks, sink, options, &warnings)?;
    warnings.sort();
    warnings.dedup();
    Ok(warnings)
}

fn parse_xml(bytes: &[u8], max_events: usize) -> Result<Vec<HtmlBlock>> {
    let mut reader = Reader::from_reader(Cursor::new(bytes));
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut stack = Vec::<Vec<u8>>::new();
    let mut title = None::<(u8, String)>;
    let mut blocks = Vec::new();
    let mut topics = 0usize;
    let mut text_bytes = 0usize;
    let mut events = 0usize;
    loop {
        events = events.saturating_add(1);
        if events > max_events.min(MAX_XMIND_XML_EVENTS) {
            return Err(Error::LimitExceeded(format!(
                "XMind content.xml exceeds {} parser events",
                max_events.min(MAX_XMIND_XML_EVENTS)
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(element) => {
                let qualified = element.name();
                let name = local_name(qualified.as_ref()).to_vec();
                if stack.len() >= MAX_XMIND_XML_DEPTH {
                    return Err(Error::LimitExceeded(format!(
                        "XMind XML nesting exceeds {MAX_XMIND_XML_DEPTH}"
                    )));
                }
                if name.as_slice() == b"topic" {
                    topics = topics.saturating_add(1);
                    if topics > MAX_XMIND_TOPICS {
                        return Err(Error::LimitExceeded(format!(
                            "XMind exceeds {MAX_XMIND_TOPICS} topics"
                        )));
                    }
                }
                if name.as_slice() == b"title"
                    && stack.iter().any(|item| item.as_slice() == b"topic")
                {
                    let level = stack
                        .iter()
                        .filter(|item| item.as_slice() == b"topic")
                        .count()
                        .clamp(1, 6) as u8;
                    title = Some((level, String::new()));
                }
                stack.push(name);
            }
            Event::Empty(element) => {
                let qualified = element.name();
                if local_name(qualified.as_ref()) == b"topic" {
                    topics = topics.saturating_add(1);
                }
            }
            Event::Text(text) => {
                if let Some((_, value)) = title.as_mut() {
                    let decoded = text.decode().map_err(|error| {
                        Error::InvalidInput(format!("invalid XMind title text: {error}"))
                    })?;
                    text_bytes = text_bytes.saturating_add(decoded.len());
                    if text_bytes > MAX_XMIND_TEXT_BYTES {
                        return Err(Error::LimitExceeded(format!(
                            "XMind rendered text exceeds {MAX_XMIND_TEXT_BYTES} bytes"
                        )));
                    }
                    value.push_str(&decoded);
                }
            }
            Event::CData(text) => {
                if let Some((_, value)) = title.as_mut() {
                    let decoded = text.decode().map_err(|error| {
                        Error::InvalidInput(format!("invalid XMind title CDATA: {error}"))
                    })?;
                    text_bytes = text_bytes.saturating_add(decoded.len());
                    if text_bytes > MAX_XMIND_TEXT_BYTES {
                        return Err(Error::LimitExceeded(format!(
                            "XMind rendered text exceeds {MAX_XMIND_TEXT_BYTES} bytes"
                        )));
                    }
                    value.push_str(&decoded);
                }
            }
            Event::End(element) => {
                let qualified = element.name();
                let name = local_name(qualified.as_ref());
                if name == b"title"
                    && let Some((level, value)) = title.take()
                {
                    let value = clean_text(&value);
                    if !value.is_empty() {
                        blocks.push(HtmlBlock::Heading { level, text: value });
                    }
                }
                stack.pop();
            }
            Event::DocType(_) => {
                return Err(Error::InvalidInput(
                    "XMind document type declarations are not supported".into(),
                ));
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(blocks)
}

fn parse_json(value: &Value) -> Result<Vec<HtmlBlock>> {
    let mut blocks = Vec::new();
    let root = value
        .get("rootTopic")
        .or_else(|| value.get("root_topic"))
        .unwrap_or(value);
    visit_json_topic(root, 1, &mut blocks, 0)?;
    Ok(blocks)
}

fn visit_json_topic(
    value: &Value,
    level: u8,
    blocks: &mut Vec<HtmlBlock>,
    count: usize,
) -> Result<usize> {
    if count >= MAX_XMIND_TOPICS {
        return Err(Error::LimitExceeded(format!(
            "XMind exceeds {MAX_XMIND_TOPICS} topics"
        )));
    }
    let mut count = count + 1;
    if let Some(title) = value.get("title").and_then(Value::as_str).map(clean_text)
        && !title.is_empty()
    {
        blocks.push(HtmlBlock::Heading {
            level: level.clamp(1, 6),
            text: title,
        });
    }
    if let Some(attached) = value
        .get("children")
        .and_then(|children| children.get("attached"))
        .and_then(Value::as_array)
    {
        for child in attached {
            count = visit_json_topic(child, level.saturating_add(1), blocks, count)?;
        }
    }
    Ok(count)
}

fn clean_text(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::io::Write;

    use super::looks_like_xmind_archive;

    fn sniff(parts: &[(&str, &[u8])]) -> bool {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("package");
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (name, data) in parts {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
        looks_like_xmind_archive(&path)
    }

    #[test]
    fn xmind_maps_are_recognised_by_their_own_markers() {
        // XMind 8: content.xml with XMind's root element.
        assert!(sniff(&[(
            "content.xml",
            b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n<!-- map -->\n<xmap-content xmlns=\"urn:xmind:xmap:xmlns:content:2.0\"><sheet/></xmap-content>"
        )]));
        // XMind Zen: content.json, a list of sheets or a single sheet.
        assert!(sniff(&[(
            "content.json",
            br#" [{"id":"s","class":"sheet","rootTopic":{"title":"Map"}}]"#
        )]));
        assert!(sniff(&[(
            "content.json",
            br#"{"rootTopic":{"title":"Map"}}"#
        )]));
        // Zen keeps a content.xml for older readers; either part is enough.
        assert!(sniff(&[
            ("content.json", br#"[{"rootTopic":{}}]"#),
            ("content.xml", b"<xmap-content/>"),
        ]));
    }

    #[test]
    fn other_zip_packages_with_a_content_part_are_not_xmind() {
        // A ZIP that merely has a content.xml.
        assert!(!sniff(&[(
            "content.xml",
            b"<?xml version=\"1.0\"?><data/>"
        )]));
        // ODF content without its mimetype entry.
        assert!(!sniff(&[(
            "content.xml",
            b"<office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\"/>"
        )]));
        // XMind's root element named only further down, or in a comment.
        assert!(!sniff(&[(
            "content.xml",
            b"<!-- <xmap-content> --><root><xmap-content/></root>"
        )]));
        assert!(!sniff(&[("content.xml", b"<!DOCTYPE x><xmap-content/>")]));
        // JSON without a root topic, or not JSON at all.
        assert!(!sniff(&[("content.json", br#"{"items":[1,2,3]}"#)]));
        assert!(!sniff(&[("content.json", br#"see "rootTopic""#)]));
        assert!(!sniff(&[("content.txt", b"<xmap-content/>")]));
        assert!(!sniff(&[]));
    }
}
