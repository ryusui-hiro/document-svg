//! `<w:altChunk>`: text that the file holds as another document, a Word
//! document or a web page, which Word reads in when it opens the file. It is
//! written into the document's own parts before they are read, as Word does it.

mod css;
mod html;
mod mime;
mod tree;

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{Read, Seek};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::document::html::decode_html_bytes;
use crate::error::{Error, Result};
use crate::ooxml::{ZipPackage, attribute, local_name};
use crate::xml_escape::quoted as escape;

const DOCUMENT: &str = "word/document.xml";
const STYLES: &str = "word/styles.xml";
const NUMBERING: &str = "word/numbering.xml";
const IMAGE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";
const NAMESPACES: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

/// Documents in documents, past which the inner ones are left out.
const MAX_DEPTH: u32 = 3;
const MAX_CHUNKS: usize = 500;

/// What a document brings along.
#[derive(Default)]
struct Import {
    body: String,
    /// What goes at the end of these parts of the document that takes it in.
    additions: Vec<(&'static str, String)>,
    /// By the part that they belong to: id, type, target, and whether it lies
    /// outside the file.
    relationships: Vec<(&'static str, [String; 3], bool)>,
    parts: Vec<(String, Vec<u8>)>,
    warnings: Vec<String>,
}

/// Where a document stands that is stored in another.
struct Chunk {
    from: usize,
    to: usize,
    relationship: String,
    /// `<w:matchSrc>`: it keeps its own styles.
    keeps_styles: bool,
}

pub(super) struct Limits {
    pub(super) entry_bytes: u64,
    pub(super) events: usize,
}

/// Writes the documents stored in a document into its parts.
pub(super) fn take_in<R: Read + Seek>(
    package: &mut ZipPackage<R>,
    limits: &Limits,
) -> Result<Vec<String>> {
    take_in_at(package, limits, 0)
}

fn take_in_at<R: Read + Seek>(
    package: &mut ZipPackage<R>,
    limits: &Limits,
    depth: u32,
) -> Result<Vec<String>> {
    let Some(document) = package.read_optional(DOCUMENT)? else {
        return Ok(Vec::new());
    };
    if !document
        .windows(b"altChunk".len())
        .any(|name| name == b"altChunk")
    {
        return Ok(Vec::new());
    }
    let Ok(document) = String::from_utf8(document) else {
        return Ok(Vec::new());
    };
    let relationships = package.relationships(DOCUMENT, limits.events)?;
    let mut warnings = Vec::new();
    let mut whole = String::with_capacity(document.len());
    let mut from = 0;
    for (index, chunk) in chunks(&document, limits.events)?.into_iter().enumerate() {
        let Some(part) = relationships.target(&chunk.relationship, DOCUMENT) else {
            continue;
        };
        let Some(bytes) = package.read_optional(&part)? else {
            continue;
        };
        if index >= MAX_CHUNKS {
            break;
        }
        // No number of the document itself, nor of another one in it, is as
        // large as those that this one gets.
        let first = (index + 1) * 1_000usize.pow(MAX_DEPTH - depth + 1);
        let names = html::Names {
            first_list: first,
            prefix: format!("chunk{first}-"),
        };
        let import = if bytes.starts_with(b"PK\x03\x04") {
            if depth >= MAX_DEPTH {
                None
            } else {
                Some(word(package, &bytes, &chunk, &names, limits, depth)?)
            }
        } else {
            page(&part, &bytes, &names, limits)
        };
        let Some(import) = import else {
            continue;
        };
        whole.push_str(&document[from..chunk.from]);
        whole.push_str(&import.body);
        from = chunk.to;
        for (part, xml) in import.additions {
            append(package, part, &xml)?;
        }
        for (part, [id, kind, target], external) in import.relationships {
            let outside = if external {
                r#" TargetMode="External""#
            } else {
                ""
            };
            append(
                package,
                relationships_of(part),
                &format!(
                    r#"<Relationship Id="{}" Type="{}" Target="{}"{outside}/>"#,
                    escape(&id),
                    escape(&kind),
                    escape(&target)
                ),
            )?;
        }
        for (part, bytes) in import.parts {
            package.put(part, bytes);
        }
        for warning in import.warnings {
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
    }
    whole.push_str(&document[from..]);
    package.put(DOCUMENT.into(), whole.into_bytes());
    Ok(warnings)
}

fn relationships_of(part: &str) -> &'static str {
    match part {
        NUMBERING => "word/_rels/numbering.xml.rels",
        "word/footnotes.xml" => "word/_rels/footnotes.xml.rels",
        "word/endnotes.xml" => "word/_rels/endnotes.xml.rels",
        _ => "word/_rels/document.xml.rels",
    }
}

/// Puts elements at the end of a part's root, or makes the part.
fn append<R: Read + Seek>(package: &mut ZipPackage<R>, part: &str, xml: &str) -> Result<()> {
    if xml.is_empty() {
        return Ok(());
    }
    let own = package
        .read_optional(part)?
        .and_then(|own| String::from_utf8(own).ok())
        .filter(|own| own.contains("</"));
    let whole = match own {
        Some(own) => {
            let end = own.rfind("</").unwrap_or(own.len());
            format!("{}{xml}{}", &own[..end], &own[end..])
        }
        None => {
            let root = match part {
                STYLES => "w:styles",
                NUMBERING => "w:numbering",
                "word/footnotes.xml" => "w:footnotes",
                "word/endnotes.xml" => "w:endnotes",
                _ => "Relationships",
            };
            format!("<{root} {NAMESPACES}>{xml}</{root}>")
        }
    };
    package.put(part.into(), whole.into_bytes());
    Ok(())
}

fn chunks(document: &str, events: usize) -> Result<Vec<Chunk>> {
    let mut found: Vec<Chunk> = Vec::new();
    let mut open = false;
    scan(document, events, |event, from, to| match event {
        Event::Start(start) | Event::Empty(start) => match local_name(start.name().as_ref()) {
            b"altChunk" => {
                open = matches!(event, Event::Start(_));
                found.push(Chunk {
                    from,
                    to,
                    relationship: attribute(start, b"id").unwrap_or_default(),
                    keeps_styles: false,
                });
            }
            b"matchSrc" if open => {
                if let Some(chunk) = found.last_mut() {
                    chunk.keeps_styles = super::toggle_value(start);
                }
            }
            _ => {}
        },
        Event::End(end) if local_name(end.name().as_ref()) == b"altChunk" => {
            open = false;
            if let Some(chunk) = found.last_mut() {
                chunk.to = to;
            }
        }
        _ => {}
    })?;
    Ok(found)
}

/// Goes through the events of a part, with where each starts and ends.
fn scan(xml: &str, events: usize, mut see: impl FnMut(&Event<'_>, usize, usize)) -> Result<()> {
    let mut reader = Reader::from_reader(xml.as_bytes());
    reader.config_mut().trim_text(false);
    reader.config_mut().check_end_names = false;
    let mut buffer = Vec::new();
    let place = |reader: &Reader<&[u8]>| {
        usize::try_from(reader.buffer_position())
            .unwrap_or(usize::MAX)
            .min(xml.len())
    };
    for _ in 0..events {
        let from = place(&reader);
        let event = reader.read_event_into(&mut buffer)?;
        if matches!(event, Event::Eof) {
            return Ok(());
        }
        see(&event, from, place(&reader));
        buffer.clear();
    }
    Err(Error::LimitExceeded(
        "DOCX text stored as another document exceeds the limit of XML events".into(),
    ))
}

/// A web page, a web archive or a text. `None` for anything else.
fn page(part: &str, bytes: &[u8], names: &html::Names, limits: &Limits) -> Option<Import> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let start = bytes.trim_ascii_start();
    let head = String::from_utf8_lossy(&start[..start.len().min(2_000)]).to_ascii_lowercase();
    let extension = part
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    if head.starts_with(r"{\rtf") || head.contains("<pkg:package") {
        return None;
    }
    let is_archive = ["mime-version:", "content-type:", "from:", "subject:"]
        .iter()
        .any(|name| head.starts_with(name));
    if is_archive {
        let archive = mime::Archive::parse(bytes);
        let page = archive.page()?;
        let text = decode(&page.bytes, page.charset.as_deref());
        let find = |address: &str| archive.find(address).map(|part| part.bytes.clone());
        return Some(pictured(html::convert(
            &text,
            limits.events,
            names.clone(),
            &find,
        )));
    }
    if extension == "txt" {
        let text = decode(bytes, None);
        return Some(Import {
            body: text
                .lines()
                .map(|line| {
                    format!(
                        r#"<w:p><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#,
                        escape(line)
                    )
                })
                .collect(),
            ..Import::default()
        });
    }
    if !head.contains('<') && !matches!(extension.as_str(), "htm" | "html" | "xhtml") {
        return None;
    }
    let text = decode(bytes, None);
    Some(pictured(html::convert(
        &text,
        limits.events,
        names.clone(),
        &|_| None,
    )))
}

fn pictured(page: html::Converted) -> Import {
    let mut import = Import {
        body: page.body,
        additions: vec![(NUMBERING, page.numbering)],
        warnings: page.warnings,
        ..Import::default()
    };
    for (id, extension, bytes) in page.pictures {
        let part = format!("word/media/{id}.{extension}");
        import
            .relationships
            .push((DOCUMENT, [id, IMAGE.into(), format!("/{part}")], false));
        import.parts.push((part, bytes));
    }
    import
}

fn decode(bytes: &[u8], charset: Option<&str>) -> String {
    let named = charset.and_then(|name| encoding_rs::Encoding::for_label(name.as_bytes()));
    if let Some(encoding) = named {
        return encoding.decode(bytes).0.into_owned();
    }
    match decode_html_bytes(bytes.to_vec()) {
        Ok((text, _)) => text,
        Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned(),
    }
}

/// A style of a document, and where it stands in its part.
struct Style {
    id: String,
    kind: String,
    name: String,
    from: usize,
    to: usize,
}

fn styles(xml: &str, events: usize) -> Result<Vec<Style>> {
    let mut found: Vec<Style> = Vec::new();
    let mut open = false;
    scan(xml, events, |event, from, to| match event {
        Event::Start(start) | Event::Empty(start) => match local_name(start.name().as_ref()) {
            b"style" => {
                open = true;
                found.push(Style {
                    id: attribute(start, b"styleId").unwrap_or_default(),
                    kind: attribute(start, b"type").unwrap_or_default(),
                    name: String::new(),
                    from,
                    to,
                });
            }
            b"name" if open => {
                if let Some(style) = found.last_mut() {
                    style.name = attribute(start, b"val")
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                }
            }
            _ => {}
        },
        Event::End(end) if local_name(end.name().as_ref()) == b"style" => {
            open = false;
            if let Some(style) = found.last_mut() {
                style.to = to;
            }
        }
        _ => {}
    })?;
    Ok(found)
}

/// How the names in a document change that goes into another.
struct Renames<'a> {
    names: &'a html::Names,
    styles: HashMap<String, String>,
}

impl Renames<'_> {
    fn number(&self, id: &str) -> Option<String> {
        let id: usize = id.parse().ok()?;
        Some(id.checked_add(self.names.first_list)?.to_string())
    }

    fn value(&self, element: &[u8], name: &str, value: &str) -> Option<String> {
        let (prefix, local) = name.split_once(':').unwrap_or(("", name));
        if prefix == "r" || name == "o:relid" {
            return Some(format!("{}{value}", self.names.prefix));
        }
        match (element, local) {
            (b"numId", "val") if value != "0" => self.number(value),
            (b"abstractNumId" | b"lvlPicBulletId", "val")
            | (b"num", "numId")
            | (b"abstractNum", "abstractNumId")
            | (b"numPicBullet", "numPicBulletId")
            | (b"footnoteReference" | b"endnoteReference" | b"footnote" | b"endnote", "id") => {
                self.number(value)
            }
            (b"pStyle" | b"rStyle" | b"tblStyle" | b"basedOn" | b"link" | b"next", "val")
            | (b"style", "styleId") => self.styles.get(value).cloned(),
            // Only the document that takes it in says what its usual text is.
            (b"style", "default") => Some("0".into()),
            _ => None,
        }
    }

    fn apply(&self, xml: &str, events: usize) -> Result<String> {
        let mut whole = String::with_capacity(xml.len());
        let mut kept = 0;
        scan(xml, events, |event, from, to| {
            let (Event::Start(start) | Event::Empty(start)) = event else {
                return;
            };
            if let Some(tag) = self.tag(start, matches!(event, Event::Empty(_))) {
                whole.push_str(&xml[kept..from]);
                whole.push_str(&tag);
                kept = to;
            }
        })?;
        whole.push_str(&xml[kept..]);
        Ok(whole)
    }

    fn tag(&self, start: &BytesStart<'_>, is_empty: bool) -> Option<String> {
        let name = start.name();
        let element = local_name(name.as_ref());
        let mut changed = false;
        let mut tag = format!("<{}", String::from_utf8_lossy(name.as_ref()));
        for attribute in start.attributes().with_checks(false).flatten() {
            let key = String::from_utf8_lossy(attribute.key.as_ref());
            let value = String::from_utf8_lossy(&attribute.value);
            let own = self.value(element, &key, &value);
            changed |= own.is_some();
            let value = own
                .map_or(value.into_owned(), |own| own)
                .replace('"', "&quot;");
            let _ = write!(tag, r#" {key}="{value}""#);
        }
        tag.push_str(if is_empty { "/>" } else { ">" });
        changed.then_some(tag)
    }
}

/// What a Word document brings into the one that holds it.
fn word<R: Read + Seek>(
    outer: &mut ZipPackage<R>,
    bytes: &[u8],
    chunk: &Chunk,
    names: &html::Names,
    limits: &Limits,
    depth: u32,
) -> Result<Import> {
    let mut package = ZipPackage::from_bytes(bytes, limits.entry_bytes)?;
    let mut import = Import {
        warnings: take_in_at(&mut package, limits, depth + 1)?,
        ..Import::default()
    };
    let text = |package: &mut ZipPackage<_>, part: &str| -> Result<String> {
        Ok(package
            .read_optional(part)?
            .and_then(|xml| String::from_utf8(xml).ok())
            .unwrap_or_default())
    };
    let own = text(&mut package, STYLES)?;
    let there = outer
        .read_optional(STYLES)?
        .and_then(|xml| String::from_utf8(xml).ok());
    let mut renames = Renames {
        names,
        styles: HashMap::new(),
    };
    match there {
        // The document without styles takes them all.
        None => {
            let end = own.rfind("</").unwrap_or(own.len());
            let start = scan_root(&own, limits.events)?;
            if start < end {
                import.additions.push((
                    STYLES,
                    number_styles(names, &own[start..end], limits.events)?,
                ));
            }
        }
        Some(there) => {
            let there = styles(&there, limits.events)?;
            let own_styles = styles(&own, limits.events)?;
            let mut brought = Vec::new();
            for style in &own_styles {
                let same = there
                    .iter()
                    .find(|other| {
                        other.kind == style.kind
                            && if style.name.is_empty() {
                                other.id == style.id
                            } else {
                                other.name == style.name
                            }
                    })
                    .filter(|_| !chunk.keeps_styles);
                if let Some(same) = same {
                    renames.styles.insert(style.id.clone(), same.id.clone());
                    continue;
                }
                if there.iter().any(|other| other.id == style.id) {
                    renames
                        .styles
                        .insert(style.id.clone(), format!("{}{}", names.prefix, style.id));
                }
                brought.push(style);
            }
            let mut xml = String::new();
            for style in brought {
                xml.push_str(&renames.apply(&own[style.from..style.to], limits.events)?);
            }
            import.additions.push((STYLES, xml));
        }
    }
    let document = text(&mut package, DOCUMENT)?;
    import.body = renames.apply(body(&document, limits.events)?, limits.events)?;
    let mut seen = HashSet::new();
    let mut room = limits.entry_bytes;
    for (part, root) in [
        (DOCUMENT, ""),
        (NUMBERING, "numbering"),
        ("word/footnotes.xml", "footnote"),
        ("word/endnotes.xml", "endnote"),
    ] {
        if part != DOCUMENT {
            let xml = text(&mut package, part)?;
            if xml.is_empty() {
                continue;
            }
            let inner = if root == "numbering" {
                let start = scan_root(&xml, limits.events)?;
                let end = xml.rfind("</").unwrap_or(xml.len());
                xml.get(start..end).unwrap_or_default().to_owned()
            } else {
                notes(&xml, root, limits.events)?
            };
            import
                .additions
                .push((part, renames.apply(&inner, limits.events)?));
        }
        let relationships = package.relationships(part, limits.events)?;
        for (id, kind, target, external) in relationships.all() {
            let kind_name = kind.rsplit('/').next().unwrap_or_default();
            if matches!(
                kind_name,
                "styles"
                    | "numbering"
                    | "theme"
                    | "settings"
                    | "webSettings"
                    | "fontTable"
                    | "footnotes"
                    | "endnotes"
                    | "comments"
                    | "glossaryDocument"
                    | "customXml"
                    | "aFChunk"
            ) {
                continue;
            }
            let new_target = if external {
                target.to_owned()
            } else {
                let Some(inner) = relationships.target(id, part) else {
                    continue;
                };
                copy(
                    &mut package,
                    &inner,
                    &renames,
                    &mut import,
                    (&mut seen, &mut room),
                    limits,
                )?;
                format!("/{}", stored(names, &inner))
            };
            import.relationships.push((
                part,
                [format!("{}{id}", names.prefix), kind.to_owned(), new_target],
                external,
            ));
        }
    }
    Ok(import)
}

/// Where the children of a part's root start.
fn scan_root(xml: &str, events: usize) -> Result<usize> {
    let mut start = None;
    scan(xml, events, |event, _, to| {
        if start.is_none() && matches!(event, Event::Start(_)) {
            start = Some(to);
        }
    })?;
    Ok(start.unwrap_or(xml.len()))
}

/// Styles that keep their names, with the numbers of their lists changed.
fn number_styles(names: &html::Names, xml: &str, events: usize) -> Result<String> {
    let mut whole = String::new();
    let mut kept = 0;
    let renames = Renames {
        names,
        styles: HashMap::new(),
    };
    scan(xml, events, |event, from, to| {
        if let Event::Start(start) | Event::Empty(start) = event
            && local_name(start.name().as_ref()) == b"numId"
            && let Some(tag) = renames.tag(start, matches!(event, Event::Empty(_)))
        {
            whole.push_str(&xml[kept..from]);
            whole.push_str(&tag);
            kept = to;
        }
    })?;
    whole.push_str(&xml[kept..]);
    Ok(whole)
}

/// What stands in `w:body`, but for the properties of the last section.
fn body(document: &str, events: usize) -> Result<&str> {
    let (mut depth, mut start, mut end, mut last) = (0usize, None, None, None);
    scan(document, events, |event, from, to| match event {
        Event::Start(tag) | Event::Empty(tag) => {
            let name = tag.name();
            let name = local_name(name.as_ref());
            if start.is_none() && name == b"body" {
                start = Some((to, depth));
            } else if start.is_some_and(|(_, body)| depth == body + 1) {
                last = (name == b"sectPr").then_some(from);
            }
            if matches!(event, Event::Start(_)) {
                depth += 1;
            }
        }
        Event::End(tag) => {
            depth = depth.saturating_sub(1);
            if local_name(tag.name().as_ref()) == b"body" && end.is_none() {
                end = Some(from);
            }
        }
        _ => {}
    })?;
    let from = start.map_or(document.len(), |(from, _)| from);
    Ok(document
        .get(from..last.or(end).unwrap_or(from))
        .unwrap_or_default())
}

/// The notes of a part that are not the lines above them.
fn notes(xml: &str, element: &str, events: usize) -> Result<String> {
    let mut whole = String::new();
    let mut from = None;
    scan(xml, events, |event, start, end| match event {
        Event::Start(tag) if local_name(tag.name().as_ref()) == element.as_bytes() => {
            from = attribute(tag, b"type")
                .is_none_or(|kind| kind == "normal")
                .then_some(start);
        }
        Event::End(tag) if local_name(tag.name().as_ref()) == element.as_bytes() => {
            if let Some(from) = from.take() {
                whole.push_str(&xml[from..end]);
            }
        }
        _ => {}
    })?;
    Ok(whole)
}

/// Where a part of a document goes in the one that holds it.
fn stored(names: &html::Names, part: &str) -> String {
    format!("word/{}/{part}", names.prefix.trim_end_matches('-'))
}

/// Takes over a part, with those that it refers to.
fn copy<R: Read + Seek>(
    package: &mut ZipPackage<R>,
    part: &str,
    renames: &Renames<'_>,
    import: &mut Import,
    (seen, room): (&mut HashSet<String>, &mut u64),
    limits: &Limits,
) -> Result<()> {
    if !seen.insert(part.to_owned()) {
        return Ok(());
    }
    let Some(bytes) = package.read_optional(part)? else {
        return Ok(());
    };
    *room = room.checked_sub(bytes.len() as u64).ok_or_else(|| {
        Error::LimitExceeded(format!(
            "DOCX text stored as another document expands beyond {} bytes",
            limits.entry_bytes
        ))
    })?;
    let relationships = package.relationships(part, limits.events)?;
    let is_text = ["header", "footer"]
        .iter()
        .any(|name| part.starts_with(&format!("word/{name}")));
    let bytes = match String::from_utf8(bytes) {
        Ok(xml) if is_text => renames.apply(&xml, limits.events)?.into_bytes(),
        Ok(xml) => xml.into_bytes(),
        Err(error) => error.into_bytes(),
    };
    let place = stored(renames.names, part);
    let mut own = String::new();
    for (id, kind, target, external) in relationships.all() {
        let (target, mode) = if external {
            (target.to_owned(), r#" TargetMode="External""#)
        } else {
            let Some(inner) = relationships.target(id, part) else {
                continue;
            };
            copy(package, &inner, renames, import, (seen, room), limits)?;
            (format!("/{}", stored(renames.names, &inner)), "")
        };
        let prefix = if is_text { &renames.names.prefix } else { "" };
        let _ = write!(
            own,
            r#"<Relationship Id="{prefix}{}" Type="{}" Target="{}"{mode}/>"#,
            escape(id),
            escape(kind),
            escape(&target)
        );
    }
    if !own.is_empty()
        && let Some((folder, file)) = place.rsplit_once('/')
    {
        import.parts.push((
            format!("{folder}/_rels/{file}.rels"),
            format!("<Relationships>{own}</Relationships>").into_bytes(),
        ));
    }
    import.parts.push((place, bytes));
    Ok(())
}
