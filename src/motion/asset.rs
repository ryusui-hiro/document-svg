//! Reading and editing the still asset a motion binds to.

use std::collections::BTreeMap;

use quick_xml::Reader;
use quick_xml::escape::escape;
use quick_xml::events::{BytesStart, Event};

use super::MotionError;

/// An element that carries an id.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementInfo {
    /// Its local name, such as `g` or `text`.
    pub name: String,
    /// It is inside `<defs>` (or a `<symbol>`, `<clipPath>`, `<mask>`...).
    pub in_defs: bool,
    /// How deep it is: the root is 0.
    pub depth: usize,
    /// It is text or holds text.
    pub has_text: bool,
}

/// What an asset holds that a motion cares about.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AssetInfo {
    pub elements: BTreeMap<String, ElementInfo>,
    pub duplicate_ids: Vec<String>,
    /// `<script>` elements.
    pub scripts: usize,
    /// Event handler attributes, as `element#id onclick`.
    pub handlers: Vec<String>,
    /// SMIL animation elements.
    pub animations: usize,
    /// A style sheet has `@keyframes`.
    pub css_keyframes: bool,
}

const ANIMATION: &[&str] = &[
    "animate",
    "animateTransform",
    "animateMotion",
    "set",
    "discard",
];
const HIDDEN_CONTAINERS: &[&str] = &["defs", "symbol", "clipPath", "mask", "pattern", "marker"];

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// The attributes of `element` as written (values still escaped).
fn raw_attributes(element: &BytesStart<'_>) -> Vec<(String, String)> {
    element
        .attributes()
        .with_checks(false)
        .flatten()
        .map(|a| {
            (
                String::from_utf8_lossy(a.key.as_ref()).into_owned(),
                String::from_utf8_lossy(&a.value).into_owned(),
            )
        })
        .collect()
}

fn unescaped(value: &str) -> String {
    quick_xml::escape::unescape(value)
        .map(|v| v.into_owned())
        .unwrap_or_else(|_| value.to_string())
}

fn is_handler(key: &str) -> bool {
    let key = local(key).to_ascii_lowercase();
    key.len() > 2 && key.starts_with("on")
}

impl AssetInfo {
    /// Read the ids, scripts and animation of `svg`.
    pub fn read(svg: &str) -> Result<Self, String> {
        Self::read_ids(svg, true)
    }

    /// Read source identities literally for review. In particular an invalid
    /// padded SVG ID must never be linked to a different, trimmed spelling.
    pub fn read_exact_ids(svg: &str) -> Result<Self, String> {
        Self::read_ids(svg, false)
    }

    fn read_ids(svg: &str, trim_ids: bool) -> Result<Self, String> {
        let mut info = Self::default();
        let mut reader = Reader::from_str(svg.strip_prefix('\u{feff}').unwrap_or(svg));
        // Per open element: its id and whether it hides what it holds.
        let mut stack: Vec<(Option<String>, bool, String)> = Vec::new();
        let mut in_style = false;
        let mut saw_root = false;
        loop {
            let event = reader.read_event().map_err(|e| e.to_string())?;
            let (element, empty) = match event {
                Event::Eof => break,
                Event::Start(e) => (e.into_owned(), false),
                Event::Empty(e) => (e.into_owned(), true),
                Event::End(_) => {
                    if let Some((_, _, name)) = stack.pop()
                        && name == "style"
                    {
                        in_style = false;
                    }
                    continue;
                }
                Event::Text(text) if in_style => {
                    if String::from_utf8_lossy(&text).contains("@keyframes") {
                        info.css_keyframes = true;
                    }
                    continue;
                }
                Event::CData(text) if in_style => {
                    if String::from_utf8_lossy(&text).contains("@keyframes") {
                        info.css_keyframes = true;
                    }
                    continue;
                }
                _ => continue,
            };
            let qualified = String::from_utf8_lossy(element.name().as_ref()).into_owned();
            let name = local(&qualified).to_string();
            if !saw_root {
                saw_root = true;
                if name != "svg" {
                    return Err(format!("the root element is <{name}>, not <svg>"));
                }
            }
            let attributes = raw_attributes(&element);
            let id = attributes
                .iter()
                .find(|(k, _)| k == "id")
                .map(|(_, v)| unescaped(v))
                .map(|id| if trim_ids { id.trim().to_string() } else { id })
                .filter(|v| !v.is_empty());
            let hidden = stack.iter().any(|(_, h, _)| *h);
            if name == "script" {
                info.scripts += 1;
            }
            if ANIMATION.contains(&name.as_str()) {
                info.animations += 1;
            }
            if name == "text" {
                for (ancestor, _, _) in stack.iter() {
                    if let Some(ancestor) = ancestor
                        && let Some(entry) = info.elements.get_mut(ancestor)
                    {
                        entry.has_text = true;
                    }
                }
            }
            for (key, _) in &attributes {
                if is_handler(key) {
                    info.handlers.push(match &id {
                        Some(id) => format!("{name}#{id} {key}"),
                        None => format!("{name} {key}"),
                    });
                }
            }
            if let Some(id) = &id {
                if info.elements.contains_key(id) {
                    if !info.duplicate_ids.contains(id) {
                        info.duplicate_ids.push(id.clone());
                    }
                } else {
                    info.elements.insert(
                        id.clone(),
                        ElementInfo {
                            name: name.clone(),
                            in_defs: hidden,
                            depth: stack.len(),
                            has_text: name == "text",
                        },
                    );
                }
            }
            if !empty {
                if name == "style" {
                    in_style = true;
                }
                stack.push((id, HIDDEN_CONTAINERS.contains(&name.as_str()), name));
            }
        }
        if !saw_root {
            return Err("there is no <svg> element".into());
        }
        Ok(info)
    }
}

// ---------------------------------------------------------------- rewriting

/// One start or empty tag, as the rewriter shows it.
pub(crate) struct Tag<'a> {
    pub local: &'a str,
    pub attributes: &'a [(String, String)],
    pub id: Option<&'a str>,
    pub depth: usize,
}

/// What to do with a tag.
#[derive(Default)]
pub(crate) struct Action {
    /// Leave the element and everything in it out.
    pub drop: bool,
    /// Write the tag with these attributes (values escaped) instead.
    pub attributes: Option<Vec<(String, String)>>,
    /// Replace what the element holds with this markup.
    pub content: Option<String>,
    /// Write this markup as the element's first children.
    pub prepend: Option<String>,
}

/// `svg` rebuilt tag by tag: `tag` decides about each start or empty tag and
/// `style` may rewrite the text of `<style>` elements. Everything not
/// touched is copied byte for byte.
pub(crate) fn rewrite(
    svg: &str,
    mut tag: impl FnMut(&Tag<'_>) -> Action,
    mut style: impl FnMut(&str) -> Option<String>,
) -> Result<String, String> {
    let (bom, body) = match svg.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", svg),
    };
    let mut reader = Reader::from_str(body);
    let mut out = String::with_capacity(body.len() + 1024);
    out.push_str(bom);
    let mut copied = 0usize;
    let mut depth = 0usize;
    // Inside an element being dropped or whose content is replaced: the
    // depth at which it closes, and whether its end tag is kept.
    let mut skip_until: Option<(usize, bool)> = None;
    let mut in_style = false;
    let slice = |a: usize, b: usize| body.get(a..b).ok_or("the markup is cut in a character");
    loop {
        let before = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(|e| e.to_string())?;
        let after = reader.buffer_position() as usize;
        match event {
            Event::Eof => break,
            Event::Start(element) | Event::Empty(element) if skip_until.is_none() => {
                let empty = body.get(before..after).is_some_and(|t| t.ends_with("/>"));
                let qualified = String::from_utf8_lossy(element.name().as_ref()).into_owned();
                let attributes = raw_attributes(&element);
                let id = attributes
                    .iter()
                    .find(|(k, _)| k == "id")
                    .map(|(_, v)| v.trim().to_string());
                let action = tag(&Tag {
                    local: local(&qualified),
                    attributes: &attributes,
                    id: id.as_deref(),
                    depth,
                });
                if !empty {
                    depth += 1;
                    if local(&qualified) == "style" {
                        in_style = true;
                    }
                }
                if action.drop {
                    out.push_str(slice(copied, before)?);
                    copied = after;
                    if !empty {
                        skip_until = Some((depth - 1, false));
                    }
                    continue;
                }
                let touched = action.attributes.is_some()
                    || action.content.is_some()
                    || action.prepend.is_some();
                if !touched {
                    continue;
                }
                out.push_str(slice(copied, before)?);
                copied = after;
                let open = match &action.attributes {
                    Some(list) => {
                        let mut text = format!("<{qualified}");
                        for (k, v) in list {
                            text.push_str(&format!(" {k}=\"{}\"", v.replace('"', "&quot;")));
                        }
                        text.push('>');
                        text
                    }
                    None => {
                        let raw = slice(before, after)?;
                        if empty {
                            format!("{}>", raw.trim_end().trim_end_matches("/>").trim_end())
                        } else {
                            raw.to_string()
                        }
                    }
                };
                out.push_str(&open);
                if let Some(prepend) = &action.prepend {
                    out.push_str(prepend);
                }
                if let Some(content) = &action.content {
                    out.push_str(content);
                    if !empty {
                        // Skip the old content; its end tag is written then.
                        skip_until = Some((depth - 1, true));
                        in_style = false;
                        continue;
                    }
                }
                if empty {
                    out.push_str(&format!("</{qualified}>"));
                }
            }
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                in_style = false;
                if let Some((closes, keep_end)) = skip_until
                    && closes == depth
                {
                    skip_until = None;
                    copied = if keep_end { before } else { after };
                }
            }
            Event::Text(_) | Event::CData(_) if in_style && skip_until.is_none() => {
                let text = slice(before, after)?;
                if let Some(new) = style(text) {
                    out.push_str(slice(copied, before)?);
                    out.push_str(&new);
                    copied = after;
                }
            }
            _ => {}
        }
    }
    out.push_str(slice(copied, body.len())?);
    Ok(out)
}

// -------------------------------------------------------------------- edits

const PAINT: &[&str] = &[
    "fill",
    "stroke",
    "stop-color",
    "flood-color",
    "lighting-color",
    "color",
];

fn parse_color(text: &str) -> Option<svgtypes::Color> {
    text.trim().parse::<svgtypes::Color>().ok()
}

/// `css` declarations of a paint property set to `from` changed to `to`.
fn recolor_css(css: &str, from: svgtypes::Color, to: &str, count: &mut usize) -> String {
    let mut out = String::with_capacity(css.len());
    let mut segment = String::new();
    let flush = |segment: &mut String, out: &mut String, count: &mut usize| {
        if let Some((property, value)) = segment.split_once(':') {
            let name = property.trim().to_ascii_lowercase();
            let (value, important) = match value.trim().strip_suffix("!important") {
                Some(v) => (v, " !important"),
                None => (value.trim(), ""),
            };
            if PAINT.contains(&name.as_str()) && parse_color(value) == Some(from) {
                *count += 1;
                out.push_str(&format!("{property}:{to}{important}"));
                segment.clear();
                return;
            }
        }
        out.push_str(segment);
        segment.clear();
    };
    for c in css.chars() {
        if matches!(c, ';' | '{' | '}') {
            flush(&mut segment, &mut out, count);
            out.push(c);
        } else {
            segment.push(c);
        }
    }
    flush(&mut segment, &mut out, count);
    out
}

/// `svg` with every fill, stroke, stop and flood colour equal to `from`
/// (in any notation, such as `#f00` and `red`) set to `to`, in attributes,
/// style attributes and style sheets, and how many were changed. Ids stay,
/// so motion bound to them still applies.
pub fn recolor(svg: &str, from: &str, to: &str) -> Result<(String, usize), MotionError> {
    let source = parse_color(from)
        .ok_or_else(|| MotionError::Invalid(format!("{from:?} is not a colour")))?;
    let target =
        parse_color(to).ok_or_else(|| MotionError::Invalid(format!("{to:?} is not a colour")))?;
    let written = if target.alpha == 255 {
        format!("#{:02x}{:02x}{:02x}", target.red, target.green, target.blue)
    } else {
        format!(
            "rgba({},{},{},{})",
            target.red,
            target.green,
            target.blue,
            f64::from(target.alpha) / 255.0
        )
    };
    let mut count = 0usize;
    let mut style_count = 0usize;
    let result = rewrite(
        svg,
        |tag| {
            let mut changed = false;
            let attributes: Vec<(String, String)> = tag
                .attributes
                .iter()
                .map(|(k, v)| {
                    if PAINT.contains(&local(k)) && parse_color(&unescaped(v)) == Some(source) {
                        changed = true;
                        count += 1;
                        (k.clone(), written.clone())
                    } else if k == "style" {
                        let mut n = 0;
                        let new = recolor_css(&unescaped(v), source, &written, &mut n);
                        if n > 0 {
                            changed = true;
                            count += n;
                            (k.clone(), escape(&new).into_owned())
                        } else {
                            (k.clone(), v.clone())
                        }
                    } else {
                        (k.clone(), v.clone())
                    }
                })
                .collect();
            Action {
                attributes: changed.then_some(attributes),
                ..Action::default()
            }
        },
        |css| {
            let mut n = 0;
            let new = recolor_css(css, source, &written, &mut n);
            style_count += n;
            (n > 0).then_some(new)
        },
    )
    .map_err(|e| MotionError::Invalid(format!("the asset does not parse: {e}")))?;
    Ok((result, count + style_count))
}

/// `svg` with what the text element `id` (`<text>`, `<tspan>`,
/// `<textPath>`, `<title>` or `<desc>`) says replaced by `text`. Its id and
/// its own attributes stay, so motion bound to it still applies; child
/// `<tspan>` elements inside it are replaced along with their words.
pub fn replace_text(svg: &str, id: &str, text: &str) -> Result<String, MotionError> {
    let mut found = None;
    let result = rewrite(
        svg,
        |tag| {
            if tag.id.map(unescaped).as_deref() != Some(id) {
                return Action::default();
            }
            found = Some(tag.local.to_string());
            if !matches!(tag.local, "text" | "tspan" | "textPath" | "title" | "desc") {
                return Action::default();
            }
            Action {
                content: Some(escape(text).into_owned()),
                ..Action::default()
            }
        },
        |_| None,
    )
    .map_err(|e| MotionError::Invalid(format!("the asset does not parse: {e}")))?;
    match found.as_deref() {
        None => Err(MotionError::Invalid(format!(
            "no element has the id {id:?}"
        ))),
        Some("text" | "tspan" | "textPath" | "title" | "desc") => Ok(result),
        Some(other) => Err(MotionError::Invalid(format!(
            "#{id} is a <{other}>, not text"
        ))),
    }
}

/// What [`sanitize`] took out.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Removed {
    pub scripts: usize,
    pub animations: usize,
    pub handlers: usize,
    pub audio: usize,
}

/// `svg` without scripts, event handlers, `javascript:` links, its own SMIL
/// animation and audio code, with `prepend` written as the first children
/// of the elements it names by id (and `""` of the root).
pub(crate) fn sanitize(
    svg: &str,
    prepend: &BTreeMap<String, String>,
) -> Result<(String, Removed), String> {
    let mut removed = Removed::default();
    let out = rewrite(
        svg,
        |tag| {
            if tag.local == "script" {
                removed.scripts += 1;
                return Action {
                    drop: true,
                    ..Action::default()
                };
            }
            if ANIMATION.contains(&tag.local) {
                removed.animations += 1;
                return Action {
                    drop: true,
                    ..Action::default()
                };
            }
            if matches!(tag.local, "cosine" | "band") {
                removed.audio += 1;
                return Action {
                    drop: true,
                    ..Action::default()
                };
            }
            let unsafe_attribute = |(k, v): &(String, String)| {
                is_handler(k)
                    || (matches!(local(k), "href")
                        && unescaped(v)
                            .trim()
                            .to_ascii_lowercase()
                            .starts_with("javascript:"))
            };
            let bad = tag
                .attributes
                .iter()
                .filter(|a| unsafe_attribute(a))
                .count();
            removed.handlers += bad;
            let key = if tag.depth == 0 {
                Some(String::new())
            } else {
                tag.id.map(unescaped)
            };
            let mut text = key.and_then(|k| prepend.get(&k).cloned());
            if tag.depth == 0
                && let Some(id) = tag.id.map(unescaped)
                && let Some(own) = prepend.get(&id)
            {
                text = Some(format!("{}{own}", text.unwrap_or_default()));
            }
            Action {
                attributes: (bad > 0).then(|| {
                    tag.attributes
                        .iter()
                        .filter(|a| !unsafe_attribute(a))
                        .cloned()
                        .collect()
                }),
                prepend: text,
                ..Action::default()
            }
        },
        |_| None,
    )?;
    Ok((out, removed))
}
