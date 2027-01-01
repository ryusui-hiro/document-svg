//! What an embedded picture may bring into a page.
//!
//! A picture of a document is copied into the page as a `data:` URI, so
//! whatever else the source put in it would travel along: bytes after the end
//! of the image, metadata nobody draws, a file that is no image at all under
//! an image's name, or an SVG picture with a script. This module looks at
//! every picture just before a page is written, whichever reader made it, and
//! keeps the part that is drawn. What it takes out is said in a warning.
//!
//! It is not a virus scanner: it does not judge what the removed bytes were,
//! and data hidden in the pixels themselves stays there.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use quick_xml::events::attributes::Attribute;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, Writer};

use crate::ir::{Node, Page};
use crate::ooxml::local_name;

/// Undrawn data a picture may carry before it is taken out: metadata such as
/// EXIF, XMP and comments. Ordinary pictures stay below it, so they are
/// copied byte for byte.
const MAX_UNDRAWN_BYTES: usize = 64 * 1024;
/// Colour profiles change how a picture looks, so they are kept, up to a
/// size no real profile reaches.
const MAX_PROFILE_BYTES: usize = 4 * 1024 * 1024;
/// Bytes after the end of an image that are only padding.
const MAX_PADDING_BYTES: usize = 16;
/// SVG pictures inside SVG pictures that are looked into.
const MAX_SVG_DEPTH: usize = 4;
/// Picture ids named in one warning.
const NAMED_PICTURES: usize = 5;

/// What was done to the pictures of a page.
#[derive(Default)]
struct Findings {
    /// Pictures left out, by reason.
    dropped: Vec<(String, Vec<String>)>,
    /// Pictures that carried undrawn data, and how much in all.
    trimmed: Vec<String>,
    trimmed_bytes: usize,
    /// What was taken out of SVG pictures, and from which.
    inert: Vec<(&'static str, Vec<String>)>,
}

/// The result of looking at one picture.
#[derive(Clone, Debug, PartialEq)]
enum Verdict {
    Unchanged,
    Changed {
        href: String,
        removed_bytes: usize,
        removed_parts: Vec<&'static str>,
    },
    Dropped(String),
}

/// Looks at every picture of `page` and keeps only what is drawn.
pub(crate) fn clean(page: &mut Page) {
    let mut findings = Findings::default();
    let mut seen = HashMap::new();
    clean_nodes(&mut page.nodes, &mut findings, &mut seen);
    for mask in &mut page.masks {
        clean_nodes(&mut mask.nodes, &mut findings, &mut seen);
    }
    for pattern in &mut page.patterns {
        clean_nodes(&mut pattern.nodes, &mut findings, &mut seen);
    }
    for (reason, ids) in findings.dropped {
        page.warn(format!(
            "{} embedded picture(s) left out: {reason} ({})",
            ids.len(),
            name_some(&ids)
        ));
    }
    if !findings.trimmed.is_empty() {
        page.warn(format!(
            "{} embedded picture(s) carried {} byte(s) that are not part of the drawing (after the end of the image, or in its metadata); that data was removed and the pictures look the same ({})",
            findings.trimmed.len(),
            findings.trimmed_bytes,
            name_some(&findings.trimmed)
        ));
    }
    for (part, ids) in findings.inert {
        page.warn(format!(
            "{part} removed from {} embedded SVG picture(s) ({})",
            ids.len(),
            name_some(&ids)
        ));
    }
}

fn name_some(ids: &[String]) -> String {
    let mut names = ids
        .iter()
        .take(NAMED_PICTURES)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if ids.len() > NAMED_PICTURES {
        names.push_str(", …");
    }
    names
}

fn record<T: PartialEq>(list: &mut Vec<(T, Vec<String>)>, key: T, id: &str) {
    match list.iter_mut().find(|(known, _)| *known == key) {
        Some((_, ids)) => ids.push(id.to_owned()),
        None => list.push((key, vec![id.to_owned()])),
    }
}

fn clean_nodes(
    nodes: &mut Vec<Node>,
    findings: &mut Findings,
    seen: &mut HashMap<String, Verdict>,
) {
    nodes.retain_mut(|node| match node {
        Node::Image { id, href, .. } => {
            let verdict = match seen.get(href.as_str()) {
                Some(verdict) => verdict.clone(),
                None => {
                    let verdict = inspect(href, 0);
                    // Only what has to be done again is kept: the key is the
                    // picture itself, and most pictures need nothing.
                    if verdict != Verdict::Unchanged {
                        seen.insert(href.clone(), verdict.clone());
                    }
                    verdict
                }
            };
            match verdict {
                Verdict::Unchanged => true,
                Verdict::Changed {
                    href: cleaned,
                    removed_bytes,
                    removed_parts,
                } => {
                    *href = cleaned;
                    if removed_bytes > 0 {
                        findings.trimmed.push(id.clone());
                        findings.trimmed_bytes += removed_bytes;
                    }
                    for part in removed_parts {
                        record(&mut findings.inert, part, id);
                    }
                    true
                }
                Verdict::Dropped(reason) => {
                    record(&mut findings.dropped, reason, id);
                    false
                }
            }
        }
        Node::Group { nodes, .. } => {
            clean_nodes(nodes, findings, seen);
            true
        }
        _ => true,
    });
}

/// Looks at one picture reference.
fn inspect(href: &str, depth: usize) -> Verdict {
    let trimmed = href.trim();
    if trimmed.is_empty() {
        return Verdict::Unchanged;
    }
    let Some(rest) = strip_prefix_ignore_case(trimmed, "data:") else {
        // A page is self-contained. A plain relative name is what a caller
        // of the library may put there on purpose; an address is not.
        return if is_address(trimmed) {
            Verdict::Dropped("it is an address, not a picture in the document".into())
        } else {
            Verdict::Unchanged
        };
    };
    let Some((header, payload)) = rest.split_once(',') else {
        return Verdict::Dropped("its data is damaged".into());
    };
    let header = header.to_ascii_lowercase();
    let declared = header.split(';').next().unwrap_or_default().trim();
    let bytes = if header.ends_with(";base64") {
        match decode_base64(payload) {
            Some(bytes) => bytes,
            None => return Verdict::Dropped("its data is damaged".into()),
        }
    } else {
        percent_decode(payload)
    };
    let Some(kind) = Kind::of(&bytes) else {
        return Verdict::Dropped(format!(
            "its data is not an image, though it is declared as {}",
            printable(declared)
        ));
    };
    if kind == Kind::Svg {
        return match clean_svg(&bytes, depth + 1) {
            Err(reason) => Verdict::Dropped(format!(
                "an SVG picture that may do more than draw: {reason}"
            )),
            Ok(None) if declared == "image/svg+xml" => Verdict::Unchanged,
            Ok(None) => Verdict::Changed {
                href: data_uri("image/svg+xml", &bytes),
                removed_bytes: 0,
                removed_parts: Vec::new(),
            },
            Ok(Some(cleaned)) => Verdict::Changed {
                href: data_uri("image/svg+xml", &cleaned.svg),
                removed_bytes: cleaned.removed_bytes,
                removed_parts: cleaned.removed_parts,
            },
        };
    }
    match kind.without_undrawn_data(&bytes) {
        None => Verdict::Unchanged,
        Some(cleaned) => Verdict::Changed {
            removed_bytes: bytes.len() - cleaned.len(),
            href: data_uri(declared, &cleaned),
            removed_parts: Vec::new(),
        },
    }
}

fn data_uri(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", BASE64.encode(bytes))
}

fn strip_prefix_ignore_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &value[prefix.len()..])
}

/// A URL with a scheme, or one that takes the scheme of the page around it.
/// One letter before the colon is a Windows drive, not a scheme.
fn is_address(href: &str) -> bool {
    if href.starts_with("//") {
        return true;
    }
    href.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() > 1
            && scheme
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte))
    })
}

/// A declared type is text from the document; a warning shows it short.
fn printable(declared: &str) -> String {
    if declared.is_empty() {
        return "nothing".into();
    }
    declared
        .chars()
        .filter(|character| !character.is_control())
        .take(60)
        .collect()
}

fn decode_base64(payload: &str) -> Option<Vec<u8>> {
    BASE64.decode(payload).ok().or_else(|| {
        let compact = payload
            .bytes()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect::<Vec<_>>();
        let end = compact
            .iter()
            .rposition(|byte| *byte != b'=')
            .map_or(0, |last| last + 1);
        base64::engine::general_purpose::STANDARD_NO_PAD
            .decode(&compact[..end])
            .ok()
    })
}

fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let digit = |at: usize| bytes.get(at).and_then(|byte| (*byte as char).to_digit(16));
        if bytes[index] == b'%'
            && let (Some(high), Some(low)) = (digit(index + 1), digit(index + 2))
        {
            out.push((high * 16 + low) as u8);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    out
}

/// Image formats a page may carry, told by the bytes and not by the name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Png,
    Jpeg,
    Gif,
    WebP,
    Svg,
    /// BMP, TIFF, JPEG 2000 and the HEIF family: known by their signature
    /// and copied as they are.
    Other,
}

impl Kind {
    fn of(bytes: &[u8]) -> Option<Self> {
        let at = |offset: usize, expected: &[u8]| {
            bytes.get(offset..offset + expected.len()) == Some(expected)
        };
        if at(0, b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if at(0, &[0xff, 0xd8, 0xff]) {
            Some(Self::Jpeg)
        } else if at(0, b"GIF87a") || at(0, b"GIF89a") {
            Some(Self::Gif)
        } else if at(0, b"RIFF") && at(8, b"WEBP") {
            Some(Self::WebP)
        } else if at(0, b"BM") && bytes.len() >= 26 && is_bitmap_header(bytes)
            || at(0, b"II*\0")
            || at(0, b"MM\0*")
            || at(0, b"II+\0")
            || at(0, b"MM\0+")
            || at(0, b"\0\0\0\x0cjP  \r\n\x87\n")
            || at(0, &[0xff, 0x4f, 0xff, 0x51])
            || at(4, b"ftypavif")
            || at(4, b"ftypavis")
            || at(4, b"ftyphei")
            || at(4, b"ftypmif1")
        {
            Some(Self::Other)
        } else if looks_like_svg(bytes) {
            Some(Self::Svg)
        } else {
            None
        }
    }

    /// The image without the data nobody draws, or `None` when there is
    /// nothing to take out or the file is too damaged to tell its parts.
    fn without_undrawn_data(self, bytes: &[u8]) -> Option<Vec<u8>> {
        let parts = match self {
            Self::Png => png_parts(bytes),
            Self::Jpeg => jpeg_parts(bytes),
            Self::Gif => gif_parts(bytes),
            Self::WebP => return webp_without_undrawn_data(bytes),
            Self::Svg | Self::Other => None,
        }?;
        parts.keep_drawn(bytes)
    }
}

/// The size of a BMP's second header, which every BMP has at byte 14.
fn is_bitmap_header(bytes: &[u8]) -> bool {
    matches!(
        u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]),
        12 | 16 | 40 | 52 | 56 | 64 | 108 | 124
    )
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    let head = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
    head.trim_ascii_start().starts_with(b"<")
        && (contains(head, b"<svg") || contains(head, b":svg"))
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Where an image ends, and which ranges inside it are not drawn.
struct Parts {
    undrawn: Vec<(usize, usize)>,
    end: usize,
}

impl Parts {
    fn keep_drawn(self, bytes: &[u8]) -> Option<Vec<u8>> {
        let undrawn_bytes = self
            .undrawn
            .iter()
            .map(|(start, end)| end - start)
            .sum::<usize>();
        let keep_undrawn = undrawn_bytes <= MAX_UNDRAWN_BYTES;
        let keep_rest = is_padding(&bytes[self.end..]);
        if keep_undrawn && keep_rest {
            return None;
        }
        let mut out = Vec::with_capacity(bytes.len());
        let mut from = 0;
        if !keep_undrawn {
            for (start, end) in self.undrawn {
                out.extend_from_slice(&bytes[from..start]);
                from = end;
            }
        }
        out.extend_from_slice(&bytes[from..self.end]);
        Some(out)
    }
}

/// Nothing, a few bytes, or zeros up to a disk block or a memory page.
fn is_padding(rest: &[u8]) -> bool {
    rest.len() <= MAX_PADDING_BYTES
        || (rest.len() <= MAX_UNDRAWN_BYTES && rest.iter().all(|byte| *byte == 0))
}

fn png_parts(bytes: &[u8]) -> Option<Parts> {
    /// Ancillary chunks that change how the picture looks or plays.
    const DRAWN: [&[u8; 4]; 17] = [
        b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"sBIT", b"bKGD", b"hIST", b"pHYs", b"sPLT",
        b"cICP", b"mDCV", b"cLLI", b"acTL", b"fcTL", b"fdAT", b"tIME",
    ];
    let mut undrawn = Vec::new();
    let mut offset = 8;
    loop {
        let header = bytes.get(offset..offset + 8)?;
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let kind = [header[4], header[5], header[6], header[7]];
        let end = offset.checked_add(12)?.checked_add(length)?;
        if end > bytes.len() {
            return None;
        }
        if &kind == b"IEND" {
            return Some(Parts { undrawn, end });
        }
        let ancillary = kind[0].is_ascii_lowercase();
        if ancillary && (!DRAWN.contains(&&kind) || length > MAX_PROFILE_BYTES) {
            undrawn.push((offset, end));
        }
        offset = end;
    }
}

fn jpeg_parts(bytes: &[u8]) -> Option<Parts> {
    let mut undrawn = Vec::new();
    let mut profile_bytes = 0usize;
    let mut has_exif = false;
    let mut offset = 2;
    loop {
        // Any number of fill bytes may come before a marker.
        while bytes.get(offset) == Some(&0xff) && bytes.get(offset + 1) == Some(&0xff) {
            offset += 1;
        }
        if bytes.get(offset) != Some(&0xff) {
            return None;
        }
        let marker = *bytes.get(offset + 1)?;
        match marker {
            0xd9 => {
                return Some(Parts {
                    undrawn,
                    end: offset + 2,
                });
            }
            0x01 | 0xd0..=0xd7 => {
                offset += 2;
                continue;
            }
            _ => {}
        }
        let length = u16::from_be_bytes([*bytes.get(offset + 2)?, *bytes.get(offset + 3)?]);
        let end = offset + 2 + usize::from(length);
        if length < 2 || end > bytes.len() {
            return None;
        }
        let body = &bytes[offset + 4..end];
        let drawn = match marker {
            // JFIF, the EXIF block with the orientation, colour profiles and
            // Adobe's colour transform decide how the picture looks.
            0xe0 => body.starts_with(b"JFIF\0"),
            0xe1 => body.starts_with(b"Exif\0") && !std::mem::replace(&mut has_exif, true),
            0xe2 if body.starts_with(b"ICC_PROFILE\0") => {
                profile_bytes += body.len();
                profile_bytes <= MAX_PROFILE_BYTES
            }
            0xee => body.starts_with(b"Adobe"),
            0xe2..=0xef | 0xfe => false,
            _ => true,
        };
        if !drawn {
            undrawn.push((offset, end));
        }
        offset = end;
        if marker == 0xda {
            // Entropy-coded data runs to the next marker that is neither a
            // stuffed zero, a restart nor a fill byte.
            loop {
                let next = bytes[offset..].iter().position(|byte| *byte == 0xff)?;
                offset += next;
                match bytes.get(offset + 1)? {
                    0x00 | 0xd0..=0xd7 => offset += 2,
                    0xff => offset += 1,
                    _ => break,
                }
            }
        }
    }
}

fn gif_parts(bytes: &[u8]) -> Option<Parts> {
    let color_table = |flags: u8| {
        if flags & 0x80 == 0 {
            0
        } else {
            3 << ((flags & 7) + 1)
        }
    };
    let skip_blocks = |mut offset: usize| -> Option<usize> {
        loop {
            let length = usize::from(*bytes.get(offset)?);
            offset += 1 + length;
            if length == 0 {
                return Some(offset);
            }
        }
    };
    let mut undrawn = Vec::new();
    let mut offset = 13 + color_table(*bytes.get(10)?);
    loop {
        match *bytes.get(offset)? {
            0x3b => {
                return Some(Parts {
                    undrawn,
                    end: offset + 1,
                });
            }
            0x2c => {
                let flags = *bytes.get(offset + 9)?;
                // The byte after the colour table is the LZW code size.
                offset = skip_blocks(offset + 10 + color_table(flags) + 1)?;
            }
            0x21 => {
                let label = *bytes.get(offset + 1)?;
                let end = skip_blocks(offset + 2)?;
                let name = bytes.get(offset + 3..offset + 14).unwrap_or_default();
                let drawn = match label {
                    0xf9 | 0x01 => true,
                    0xff => {
                        name == b"NETSCAPE2.0" || name == b"ANIMEXTS1.0" || name == b"ICCRGBG1012"
                    }
                    _ => false,
                };
                if !drawn || end - offset > MAX_PROFILE_BYTES && label != 0xf9 {
                    undrawn.push((offset, end));
                }
                offset = end;
            }
            _ => return None,
        }
    }
}

/// WebP keeps its size in the header and says there which metadata follows,
/// so both are written again when a chunk is taken out.
fn webp_without_undrawn_data(bytes: &[u8]) -> Option<Vec<u8>> {
    const DRAWN: [&[u8]; 7] = [
        b"VP8 ", b"VP8L", b"VP8X", b"ALPH", b"ANIM", b"ANMF", b"ICCP",
    ];
    const EXIF_AND_XMP_FLAGS: u8 = 0x08 | 0x04;
    let size = u32::from_le_bytes([
        *bytes.get(4)?,
        *bytes.get(5)?,
        *bytes.get(6)?,
        *bytes.get(7)?,
    ]) as usize;
    let end = size.checked_add(8)?;
    if end < 12 || end > bytes.len() {
        return None;
    }
    let mut undrawn = Vec::new();
    let mut offset = 12;
    while offset + 8 <= end {
        let length = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let padded = length.checked_add(length & 1)?;
        let next = offset.checked_add(8)?.checked_add(padded)?.min(end);
        let name = &bytes[offset..offset + 4];
        if !DRAWN.contains(&name) || (name == b"ICCP" && length > MAX_PROFILE_BYTES) {
            undrawn.push((offset, next));
        }
        offset = next;
    }
    let metadata_goes = undrawn
        .iter()
        .map(|(start, end)| end - start)
        .sum::<usize>()
        > MAX_UNDRAWN_BYTES;
    let mut out = Parts { undrawn, end }.keep_drawn(bytes)?;
    let size = u32::try_from(out.len() - 8).ok()?;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    if metadata_goes && out.get(12..16) == Some(b"VP8X") {
        *out.get_mut(20)? &= !EXIF_AND_XMP_FLAGS;
    }
    Some(out)
}

/// An SVG with what is not drawn, or does more than draw, taken out.
pub(crate) struct CleanedSvg {
    pub svg: Vec<u8>,
    pub removed_bytes: usize,
    pub removed_parts: Vec<&'static str>,
}

const SCRIPTS: &str = "scripts and event handlers were";
const FOREIGN: &str = "embedded HTML and other foreign content was";
const ANIMATIONS: &str = "animations were";
const ADDRESSES: &str = "links and references to other files or sites were";
const STYLES: &str = "style rules with escapes or references outside the picture were";
const PICTURES: &str = "data that is not an image was";

/// Takes out of an SVG what does more than draw, and the undrawn data past
/// [`MAX_UNDRAWN_BYTES`]. `Ok(None)` means nothing had to change; an error
/// says why the SVG cannot be made safe to copy.
pub(crate) fn clean_svg(bytes: &[u8], depth: usize) -> Result<Option<CleanedSvg>, String> {
    if depth > MAX_SVG_DEPTH {
        return Err(format!(
            "SVG pictures are nested more than {MAX_SVG_DEPTH} deep"
        ));
    }
    let valid = crate::reverse::validate_svg_document(bytes, 0);
    if valid.is_ok() && bytes.len() <= MAX_UNDRAWN_BYTES && !contains(bytes, b"data:") {
        return Ok(None);
    }
    let mut cleaner = SvgCleaner {
        depth,
        removed_bytes: 0,
        removed_parts: Vec::new(),
        changed: false,
    };
    let svg = cleaner.run(bytes)?;
    if !cleaner.changed && valid.is_ok() {
        return Ok(None);
    }
    crate::reverse::validate_svg_document(&svg, 0).map_err(|error| error.to_string())?;
    Ok(Some(CleanedSvg {
        svg,
        removed_bytes: cleaner.removed_bytes,
        removed_parts: cleaner.removed_parts,
    }))
}

struct SvgCleaner {
    depth: usize,
    removed_bytes: usize,
    removed_parts: Vec<&'static str>,
    changed: bool,
}

impl SvgCleaner {
    fn remove(&mut self, part: &'static str) {
        self.changed = true;
        if !self.removed_parts.contains(&part) {
            self.removed_parts.push(part);
        }
    }

    fn trim(&mut self, bytes: usize) {
        self.changed = true;
        self.removed_bytes += bytes;
    }

    fn run(&mut self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        let damaged =
            |error: &dyn std::fmt::Display| format!("it is not well-formed XML ({error})");
        let mut reader = Reader::from_reader(bytes);
        reader.config_mut().trim_text(false);
        let mut writer = Writer::new(Vec::with_capacity(bytes.len()));
        let mut buffer = Vec::new();
        // Element names down to the current one; those inside a removed
        // element are only counted.
        let mut open = Vec::<Vec<u8>>::new();
        let mut removed_depth = 0usize;
        let mut style = None::<String>;
        loop {
            buffer.clear();
            let event = reader
                .read_event_into(&mut buffer)
                .map_err(|error| damaged(&error))?;
            if removed_depth > 0 {
                match event {
                    Event::Start(_) => removed_depth += 1,
                    Event::End(_) => removed_depth -= 1,
                    Event::Eof => break,
                    _ => {}
                }
                continue;
            }
            match event {
                Event::Eof => break,
                Event::PI(_) => {
                    self.remove(ADDRESSES);
                }
                Event::Comment(comment) if comment.len() > MAX_UNDRAWN_BYTES => {
                    self.trim(comment.len());
                }
                Event::Start(start) => {
                    let name = local_name(start.name().as_ref()).to_ascii_lowercase();
                    if let Some(part) = active_element(&name) {
                        self.remove(part);
                        removed_depth = 1;
                        continue;
                    }
                    let cleaned = self.element(&start, reader.decoder())?;
                    writer
                        .write_event(Event::Start(cleaned))
                        .map_err(|error| damaged(&error))?;
                    if name == b"style" {
                        style = Some(String::new());
                    }
                    open.push(name);
                }
                Event::Empty(start) => {
                    let name = local_name(start.name().as_ref()).to_ascii_lowercase();
                    if let Some(part) = active_element(&name) {
                        self.remove(part);
                        continue;
                    }
                    let cleaned = self.element(&start, reader.decoder())?;
                    writer
                        .write_event(Event::Empty(cleaned))
                        .map_err(|error| damaged(&error))?;
                }
                Event::End(end) => {
                    open.pop();
                    if let Some(rules) = style.take() {
                        let rules = self.style_rules(&rules);
                        writer
                            .write_event(Event::Text(quick_xml::events::BytesText::from_escaped(
                                crate::xml_escape::markup(&rules),
                            )))
                            .map_err(|error| damaged(&error))?;
                    }
                    writer
                        .write_event(Event::End(end))
                        .map_err(|error| damaged(&error))?;
                }
                Event::Text(text) if style.is_some() => {
                    let text = text.decode().map_err(|error| damaged(&error))?;
                    push_style(&mut style, &text);
                }
                Event::CData(text) if style.is_some() => {
                    push_style(&mut style, &String::from_utf8_lossy(&text));
                }
                Event::GeneralRef(reference) if style.is_some() => {
                    let text = crate::ooxml::decode_xml_reference(&reference, "SVG CSS")
                        .map_err(|error| error.to_string())?;
                    push_style(&mut style, &text);
                }
                Event::Text(text)
                    if text.len() > MAX_UNDRAWN_BYTES && !holds_drawn_text(open.last()) =>
                {
                    self.trim(text.len());
                }
                Event::CData(text)
                    if text.len() > MAX_UNDRAWN_BYTES && !holds_drawn_text(open.last()) =>
                {
                    self.trim(text.len());
                }
                event => writer.write_event(event).map_err(|error| damaged(&error))?,
            }
        }
        Ok(writer.into_inner())
    }

    /// Style rules without comments, or nothing when they reach outside.
    fn style_rules(&mut self, rules: &str) -> String {
        let plain = without_css_comments(rules);
        if crate::reverse::validate_css_references(&plain).is_err() {
            self.remove(STYLES);
            return String::new();
        }
        if plain.len() != rules.len() {
            self.changed = true;
        }
        plain
    }

    fn element(
        &mut self,
        start: &BytesStart<'_>,
        decoder: quick_xml::encoding::Decoder,
    ) -> Result<BytesStart<'static>, String> {
        let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
        let mut cleaned = BytesStart::new(name);
        for attribute in start.attributes().with_checks(true) {
            let attribute = attribute.map_err(|error| format!("a damaged attribute ({error})"))?;
            let key = attribute.key.as_ref();
            let local = local_name(key).to_ascii_lowercase();
            if local.starts_with(b"on") {
                self.remove(SCRIPTS);
                continue;
            }
            if local == b"base" {
                self.remove(ADDRESSES);
                continue;
            }
            let value = attribute
                .decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, decoder)
                .map_err(|error| format!("a damaged attribute ({error})"))?;
            if local == b"href" {
                match self.reference(&value) {
                    Some(kept) => {
                        cleaned.push_attribute(Attribute {
                            key: attribute.key,
                            value: kept
                                .map_or_else(|| attribute.value.to_vec(), String::into_bytes)
                                .into(),
                        });
                    }
                    None => continue,
                }
                continue;
            }
            let application_data = local == b"content"
                || local.starts_with(b"aria-")
                || local.starts_with(b"data-")
                || key.contains(&b':');
            if application_data && value.len() > MAX_UNDRAWN_BYTES {
                self.trim(value.len());
                continue;
            }
            if local == b"style" {
                let rules = self.style_rules(&value);
                if rules.len() != value.len() {
                    if !rules.is_empty() {
                        cleaned.push_attribute((key, crate::xml_escape::quoted(&rules).as_bytes()));
                    }
                    continue;
                }
            } else if !crate::reverse::is_inert_text_attribute(&String::from_utf8_lossy(&local))
                && crate::reverse::validate_css_references(&value).is_err()
            {
                if application_data {
                    // An editor's own note, such as the path of a file.
                    self.trim(value.len());
                } else {
                    self.remove(STYLES);
                }
                continue;
            }
            cleaned.push_attribute(Attribute {
                key: attribute.key,
                value: attribute.value.clone(),
            });
        }
        Ok(cleaned.into_owned())
    }

    /// What to do with a reference: `None` takes the attribute out,
    /// `Some(None)` keeps it as written, `Some(Some(_))` writes a new value.
    fn reference(&mut self, value: &str) -> Option<Option<String>> {
        let target = value.trim();
        if target.is_empty() || target.starts_with('#') {
            return Some(None);
        }
        if strip_prefix_ignore_case(target, "data:").is_none() {
            self.remove(ADDRESSES);
            return None;
        }
        match inspect(target, self.depth) {
            Verdict::Unchanged => Some(None),
            Verdict::Changed {
                href,
                removed_bytes,
                removed_parts,
            } => {
                self.changed = true;
                self.removed_bytes += removed_bytes;
                for part in removed_parts {
                    self.remove(part);
                }
                Some(Some(href))
            }
            Verdict::Dropped(_) => {
                self.remove(PICTURES);
                None
            }
        }
    }
}

fn push_style(style: &mut Option<String>, text: &str) {
    if let Some(rules) = style {
        rules.push_str(text);
    }
}

fn active_element(name: &[u8]) -> Option<&'static str> {
    match name {
        b"script" | b"handler" | b"listener" => Some(SCRIPTS),
        b"foreignobject" | b"iframe" | b"object" | b"embed" | b"audio" | b"video" => Some(FOREIGN),
        b"animate" | b"animatecolor" | b"animatetransform" | b"animatemotion" | b"discard"
        | b"set" => Some(ANIMATIONS),
        _ => None,
    }
}

fn holds_drawn_text(element: Option<&Vec<u8>>) -> bool {
    element.is_some_and(|name| {
        matches!(
            name.as_slice(),
            b"text" | b"tspan" | b"textpath" | b"tref" | b"a" | b"style"
        )
    })
}

fn without_css_comments(rules: &str) -> String {
    let mut out = String::with_capacity(rules.len());
    let mut rest = rules;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = match rest[start + 2..].find("*/") {
            Some(end) => &rest[start + 2 + end + 2..],
            None => "",
        };
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stands in for a hidden file. It is only text; nothing here runs.
    fn hidden(length: usize) -> Vec<u8> {
        b"MZ harmless test data ".repeat(length / 22 + 1)[..length].to_vec()
    }

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = (data.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&[0; 4]);
        out
    }

    fn png(extra: &[u8]) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        out.extend(chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]));
        out.extend_from_slice(extra);
        out.extend(chunk(b"IDAT", &[0; 12]));
        out.extend(chunk(b"IEND", b""));
        out
    }

    fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![0xff, marker];
        out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(body);
        out
    }

    fn jpeg(extra: &[u8]) -> Vec<u8> {
        let mut out = vec![0xff, 0xd8];
        out.extend(segment(0xe0, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0"));
        out.extend_from_slice(extra);
        out.extend(segment(0xda, &[1, 1, 0, 0, 63, 0]));
        // A stuffed zero and a restart marker are part of the picture.
        out.extend_from_slice(&[1, 2, 0xff, 0x00, 3, 0xff, 0xd0, 4, 0xff, 0xd9]);
        out
    }

    fn gif(extra: &[u8]) -> Vec<u8> {
        let mut out = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff".to_vec();
        out.extend_from_slice(extra);
        out.extend_from_slice(b"\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b");
        out
    }

    fn webp(extra: &[u8]) -> Vec<u8> {
        let mut body = b"WEBPVP8X\x0a\0\0\0\x0c\0\0\0\0\0\0\0\0\0VP8L\x04\0\0\0\x2f\0\0\0".to_vec();
        body.extend_from_slice(extra);
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend(body);
        out
    }

    fn changed(verdict: Verdict) -> (Vec<u8>, usize, Vec<&'static str>) {
        match verdict {
            Verdict::Changed {
                href,
                removed_bytes,
                removed_parts,
            } => (
                decode_base64(href.split_once(',').unwrap().1).unwrap(),
                removed_bytes,
                removed_parts,
            ),
            other => panic!("expected a change, got {other:?}"),
        }
    }

    #[test]
    fn ordinary_pictures_are_copied_byte_for_byte() {
        let small = hidden(2_000);
        let mut comment = vec![0x21, 0xfe, 5];
        comment.extend_from_slice(b"hello\0");
        for (mime, bytes) in [
            ("image/png", png(&chunk(b"tEXt", &small))),
            ("image/jpeg", jpeg(&segment(0xe1, b"Exif\0\0orientation"))),
            ("image/jpeg", jpeg(&segment(0xed, &small))),
            ("image/gif", gif(&comment)),
            ("image/webp", webp(b"")),
            ("image/tiff", b"II*\0\x08\0\0\0".to_vec()),
        ] {
            assert_eq!(
                inspect(&data_uri(mime, &bytes), 0),
                Verdict::Unchanged,
                "{mime}"
            );
        }
        // Padding to a block is no payload.
        let mut padded = jpeg(b"");
        padded.extend([0; 4096]);
        assert_eq!(
            inspect(&data_uri("image/jpeg", &padded), 0),
            Verdict::Unchanged
        );
    }

    #[test]
    fn data_after_the_end_of_an_image_is_removed() {
        for (mime, image) in [
            ("image/png", png(b"")),
            ("image/jpeg", jpeg(b"")),
            ("image/gif", gif(b"")),
            ("image/webp", webp(b"")),
        ] {
            let mut bytes = image.clone();
            bytes.extend(hidden(5_000));
            let (kept, removed, _) = changed(inspect(&data_uri(mime, &bytes), 0));
            assert_eq!(kept, image, "{mime}");
            assert_eq!(removed, 5_000, "{mime}");
        }
    }

    #[test]
    fn large_metadata_is_removed_and_what_is_drawn_stays() {
        let payload = hidden(300_000);
        let mut extra = chunk(b"prVt", &payload);
        extra.extend(chunk(b"gAMA", &[0, 0, 0xb1, 0x8f]));
        let (kept, ..) = changed(inspect(&data_uri("image/png", &png(&extra)), 0));
        assert_eq!(kept, png(&chunk(b"gAMA", &[0, 0, 0xb1, 0x8f])));

        let exif = segment(0xe1, b"Exif\0\0orientation");
        let mut extra = exif.clone();
        for part in payload.chunks(60_000) {
            extra.extend(segment(0xed, part));
        }
        let (kept, ..) = changed(inspect(&data_uri("image/jpeg", &jpeg(&extra)), 0));
        assert_eq!(kept, jpeg(&exif));

        let mut extra = vec![0x21, 0xfe];
        for part in payload.chunks(255) {
            extra.push(part.len() as u8);
            extra.extend_from_slice(part);
        }
        extra.push(0);
        let (kept, ..) = changed(inspect(&data_uri("image/gif", &gif(&extra)), 0));
        assert_eq!(kept, gif(b""));

        let mut extra = b"XMP ".to_vec();
        extra.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        extra.extend_from_slice(&payload);
        let (kept, ..) = changed(inspect(&data_uri("image/webp", &webp(&extra)), 0));
        let mut expected = webp(b"");
        expected[20] = 0;
        assert_eq!(kept, expected);
    }

    #[test]
    fn a_file_that_is_no_image_is_left_out_whatever_it_is_called() {
        for bytes in [hidden(5_000), b"%PDF-1.7".to_vec(), Vec::new()] {
            let Verdict::Dropped(reason) = inspect(&data_uri("image/png", &bytes), 0) else {
                panic!("kept {bytes:?}");
            };
            assert!(reason.contains("declared as image/png"), "{reason}");
        }
        assert!(matches!(
            inspect("https://example.invalid/a.png", 0),
            Verdict::Dropped(_)
        ));
        assert!(matches!(
            inspect("//example.invalid/a.png", 0),
            Verdict::Dropped(_)
        ));
        assert_eq!(inspect("assets/a.png", 0), Verdict::Unchanged);
    }

    #[test]
    fn an_svg_picture_keeps_its_drawing_and_loses_the_rest() {
        let inner = {
            let mut bytes = png(b"");
            bytes.extend(hidden(5_000));
            data_uri("image/png", &bytes)
        };
        let svg = format!(
            r##"<?xml version="1.0"?><?xml-stylesheet href="https://example.invalid/a.css"?>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:e="urn:editor" viewBox="0 0 9 9" onload="x()">
<metadata>{}</metadata><style>.a{{fill:#123456}} /* note */</style><script>x()</script>
<foreignObject><p>html</p></foreignObject>
<rect class="a" width="9" height="9" onclick="x()" e:path="C:\art"><animate attributeName="x" to="1"/></rect>
<image href="https://example.invalid/t.png" width="1" height="1"/><image id="p" href="{inner}" width="1" height="1"/>
<a href="javascript:x()"><text>A &amp; B</text></a></svg>"##,
            BASE64.encode(hidden(200_000))
        );
        for declared in ["image/svg+xml", "image/png"] {
            let (kept, removed, parts) = changed(inspect(&data_uri(declared, svg.as_bytes()), 0));
            let kept = String::from_utf8(kept).unwrap();
            assert!(removed > 200_000, "{removed}");
            for part in [SCRIPTS, FOREIGN, ANIMATIONS, ADDRESSES] {
                assert!(parts.contains(&part), "{part}: {parts:?}");
            }
            for gone in [
                "script", "onload", "onclick", "example", "html", "animate", "TVog", "C:\\", "note",
            ] {
                assert!(!kept.contains(gone), "{gone} in {kept}");
            }
            for stays in [
                ".a{fill:#123456}",
                r#"<rect class="a" width="9" height="9">"#,
                "A &amp; B",
                r#"id="p" href="data:image/png;base64,"#,
            ] {
                assert!(kept.contains(stays), "{stays} not in {kept}");
            }
        }
    }

    #[test]
    fn an_svg_that_cannot_be_made_safe_is_left_out() {
        let entity = r#"<!DOCTYPE svg [<!ENTITY a "b">]><svg xmlns="http://www.w3.org/2000/svg"/>"#;
        let broken = r#"<svg xmlns="http://www.w3.org/2000/svg"><g></svg>"#;
        for svg in [entity, broken] {
            assert!(
                matches!(
                    inspect(&data_uri("image/svg+xml", svg.as_bytes()), 0),
                    Verdict::Dropped(_)
                ),
                "{svg}"
            );
        }
        let mut nested = r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#.to_owned();
        for _ in 0..8 {
            nested = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg"><image href="{}"/></svg>"#,
                data_uri("image/svg+xml", nested.as_bytes())
            );
        }
        let (kept, _, parts) = changed(inspect(&data_uri("image/svg+xml", nested.as_bytes()), 0));
        assert!(kept.len() < nested.len());
        assert_eq!(parts, [PICTURES]);
    }

    #[test]
    fn a_page_says_what_was_taken_out_and_cleans_a_repeated_picture_once() {
        let mut bytes = png(b"");
        bytes.extend(hidden(5_000));
        let picture = |id: &str, href: String| Node::Image {
            id: id.into(),
            href,
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            transform: crate::ir::IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta: crate::ir::SourceMeta::default(),
        };
        let mut page = Page::new(1, 10.0, 10.0, "test");
        page.nodes = vec![
            picture("a", data_uri("image/png", &bytes)),
            Node::Group {
                id: "g".into(),
                nodes: vec![
                    picture("b", data_uri("image/png", &bytes)),
                    picture("c", data_uri("image/png", &hidden(100))),
                ],
                transform: crate::ir::IDENTITY,
                opacity: 1.0,
                clip_id: None,
                meta: crate::ir::SourceMeta::default(),
            },
        ];
        clean(&mut page);
        assert_eq!(page.warnings.len(), 2, "{:?}", page.warnings);
        assert!(page.warnings[0].contains("not an image, though it is declared as image/png (c)"));
        assert!(page.warnings[1].contains("10000 byte(s)") && page.warnings[1].contains("(a, b)"));
        let Node::Group { nodes, .. } = &page.nodes[1] else {
            panic!()
        };
        assert_eq!(nodes.len(), 1);
    }
}
