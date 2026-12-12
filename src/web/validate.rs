//! Checks generated HTML and CSS against the structured page: whatever
//! wrote it (the built-in adapter, another adapter or a language model), the
//! text, numbers, links and figures must be there, headings and links must
//! be native and named, no script may run, nothing may be positioned out of
//! the flow or wider than the narrowest viewport, and a button-like part
//! without a behaviour must not become a control.

use std::collections::{BTreeSet, HashSet};

use super::GeneratedFile;
use super::structure::{collapse, page_blocks};
use super::types::{ActionBehavior, Block, Inline, Validation, ValidationIssue, WebPage};

/// One start tag of the document.
#[derive(Debug)]
struct Tag {
    name: String,
    attributes: Vec<(String, String)>,
}

impl Tag {
    fn get(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Default)]
struct Parsed {
    tags: Vec<Tag>,
    /// Visible text, as it reads.
    text: String,
    /// Style sheets in `<style>` elements and `style` attributes.
    styles: Vec<String>,
    scripts: usize,
    /// Links with the text, image alt or label that names them.
    links: Vec<(Option<String>, String)>,
    /// `<button>` labels and `<form>` ids with their submit labels.
    controls: Vec<(String, String)>,
    labels_for: HashSet<String>,
    /// Inputs: (id, whether wrapped in a label).
    inputs: Vec<(Option<String>, bool)>,
    headings: Vec<(u8, String)>,
}

/// Reads tags and text with the leniency of a browser: unknown or unclosed
/// elements do not stop it.
fn parse(html: &str) -> Parsed {
    let mut parsed = Parsed::default();
    let bytes = html.as_bytes();
    let mut index = 0;
    // Open elements whose text is collected: (name, text so far).
    let mut open: Vec<(String, String)> = Vec::new();
    let mut label_depth = 0usize;
    while index < bytes.len() {
        if bytes[index] != b'<' {
            let end = html[index..].find('<').map_or(html.len(), |at| index + at);
            let text = decode_entities(&html[index..end]);
            parsed.text.push_str(&text);
            for (_, collected) in &mut open {
                collected.push_str(&text);
            }
            index = end;
            continue;
        }
        if html[index..].starts_with("<!--") {
            index = html[index..]
                .find("-->")
                .map_or(html.len(), |at| index + at + 3);
            continue;
        }
        let end = tag_end(html, index);
        let inside = &html[index + 1..end.saturating_sub(1).max(index + 1)];
        index = end;
        if inside.starts_with('!') || inside.starts_with('?') {
            continue;
        }
        if let Some(closing) = inside.strip_prefix('/') {
            let name = closing.trim().to_ascii_lowercase();
            if name == "label" {
                label_depth = label_depth.saturating_sub(1);
            }
            if let Some(position) = open.iter().rposition(|(open_name, _)| *open_name == name) {
                let (_, text) = open.remove(position);
                match name.as_str() {
                    "a" => {
                        if let Some(link) =
                            parsed.links.iter_mut().rev().find(|link| link.1 == "\u{0}")
                        {
                            link.1 = collapse(&text);
                        }
                    }
                    "button" => parsed.controls.push(("button".into(), collapse(&text))),
                    _ if name.len() == 2 && name.starts_with('h') => {
                        if let Some(level) =
                            name[1..].parse::<u8>().ok().filter(|l| (1..=6).contains(l))
                        {
                            parsed.headings.push((level, collapse(&text)));
                        }
                    }
                    _ => {}
                }
            }
            parsed.text.push(' ');
            continue;
        }
        let tag = parse_tag(inside);
        if let Some(style) = tag.get("style") {
            parsed.styles.push(style.to_owned());
        }
        match tag.name.as_str() {
            "script" => {
                parsed.scripts += 1;
                index = raw_end(html, index, "script");
            }
            "style" => {
                let close = raw_end(html, index, "style");
                let body_end = html[index..close]
                    .to_ascii_lowercase()
                    .rfind("</style")
                    .map_or(close, |at| index + at);
                parsed.styles.push(html[index..body_end].to_owned());
                index = close;
            }
            "a" => {
                let name = tag.get("aria-label").map(collapse);
                parsed.links.push((
                    tag.get("href").map(str::to_owned),
                    name.unwrap_or_else(|| "\u{0}".into()),
                ));
                open.push(("a".into(), String::new()));
            }
            "img" => {
                if let Some(alt) = tag.get("alt") {
                    // An image's alt names the link it is in.
                    for (_, collected) in &mut open {
                        collected.push_str(alt);
                    }
                }
            }
            "button" => open.push(("button".into(), String::new())),
            "label" => {
                label_depth += 1;
                if let Some(target) = tag.get("for") {
                    parsed.labels_for.insert(target.to_owned());
                }
            }
            "input" | "textarea" | "select" => {
                let hidden = tag
                    .get("type")
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("hidden"));
                let submit = tag.get("type").is_some_and(|kind| {
                    kind.eq_ignore_ascii_case("submit") || kind.eq_ignore_ascii_case("button")
                });
                if submit {
                    parsed.controls.push((
                        "button".into(),
                        collapse(tag.get("value").unwrap_or_default()),
                    ));
                } else if !hidden {
                    parsed.inputs.push((
                        tag.get("id").map(str::to_owned),
                        label_depth > 0 || tag.get("aria-label").is_some(),
                    ));
                }
                if tag.name == "textarea" {
                    index = raw_end(html, index, "textarea");
                }
            }
            "form" => parsed
                .controls
                .push(("form".into(), tag.get("id").unwrap_or_default().to_owned())),
            name if name.len() == 2
                && name.starts_with('h')
                && name[1..].parse::<u8>().is_ok_and(|l| (1..=6).contains(&l)) =>
            {
                open.push((name.to_owned(), String::new()));
            }
            _ => {}
        }
        if is_block(&tag.name) {
            parsed.text.push(' ');
        }
        parsed.tags.push(tag);
    }
    for link in &mut parsed.links {
        if link.1 == "\u{0}" {
            link.1.clear();
        }
    }
    parsed
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "section"
            | "li"
            | "ul"
            | "ol"
            | "br"
            | "figure"
            | "main"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "td"
            | "th"
            | "tr"
            | "header"
            | "footer"
            | "article"
    )
}

/// The end of the tag starting at `start`, after its `>`, past quoted values.
fn tag_end(html: &str, start: usize) -> usize {
    let bytes = html.as_bytes();
    let mut quote = None;
    let mut index = start + 1;
    while index < bytes.len() {
        match (quote, bytes[index]) {
            (None, b'"' | b'\'') => quote = Some(bytes[index]),
            (Some(q), b) if b == q => quote = None,
            (None, b'>') => return index + 1,
            _ => {}
        }
        index += 1;
    }
    bytes.len()
}

/// The end of a raw-text element's closing tag.
fn raw_end(html: &str, from: usize, name: &str) -> usize {
    let lower = html[from..].to_ascii_lowercase();
    match lower.find(&format!("</{name}")) {
        Some(at) => tag_end(html, from + at),
        None => html.len(),
    }
}

fn parse_tag(inside: &str) -> Tag {
    let inside = inside.trim_end_matches('/');
    let name_end = inside
        .find(|c: char| c.is_whitespace() || c == '/')
        .unwrap_or(inside.len());
    let name = inside[..name_end].to_ascii_lowercase();
    let mut attributes = Vec::new();
    let rest = &inside[name_end..];
    let chars = rest.char_indices().collect::<Vec<_>>();
    let mut index = 0;
    while index < chars.len() {
        while index < chars.len() && (chars[index].1.is_whitespace() || chars[index].1 == '/') {
            index += 1;
        }
        let start = index;
        while index < chars.len()
            && !chars[index].1.is_whitespace()
            && chars[index].1 != '='
            && chars[index].1 != '/'
        {
            index += 1;
        }
        if start == index {
            index += 1;
            continue;
        }
        let key = chars[start..index]
            .iter()
            .map(|(_, c)| *c)
            .collect::<String>()
            .to_ascii_lowercase();
        while index < chars.len() && chars[index].1.is_whitespace() {
            index += 1;
        }
        let mut value = String::new();
        if index < chars.len() && chars[index].1 == '=' {
            index += 1;
            while index < chars.len() && chars[index].1.is_whitespace() {
                index += 1;
            }
            if index < chars.len() && (chars[index].1 == '"' || chars[index].1 == '\'') {
                let quote = chars[index].1;
                index += 1;
                while index < chars.len() && chars[index].1 != quote {
                    value.push(chars[index].1);
                    index += 1;
                }
                index += 1;
            } else {
                while index < chars.len() && !chars[index].1.is_whitespace() {
                    value.push(chars[index].1);
                    index += 1;
                }
            }
        }
        attributes.push((key, decode_entities(&value)));
    }
    Tag { name, attributes }
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Text compared without white space or case, so line breaks and inline
/// markup do not matter.
fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn numbers(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut current = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() || (!current.is_empty() && (c == ',' || c == '.' || c == ':')) {
            current.push(c);
        } else if !current.is_empty() {
            out.insert(current.trim_end_matches([',', '.', ':']).to_owned());
            current.clear();
        }
    }
    if !current.is_empty() {
        out.insert(current.trim_end_matches([',', '.', ':']).to_owned());
    }
    out
}

/// Checks `files` (the generated project's code, by relative path) against
/// `page`. `assets` lists the asset paths the project has.
pub fn validate(
    page: &WebPage,
    files: &[GeneratedFile],
    assets: &[String],
    narrowest: u32,
) -> Validation {
    let mut issues = Vec::new();
    let mut issue = |code: &str, message: String| {
        issues.push(ValidationIssue {
            code: code.into(),
            message,
        });
    };
    let Some(entry) = files.iter().find(|file| file.path == "index.html") else {
        issue("no-entry", "the project has no index.html".into());
        return Validation {
            passed: false,
            issues,
            ..Validation::default()
        };
    };
    let html = String::from_utf8_lossy(&entry.contents).into_owned();
    let parsed = parse(&html);
    let mut styles = parsed.styles.clone();
    for file in files {
        if file.path.ends_with(".css") {
            styles.push(String::from_utf8_lossy(&file.contents).into_owned());
        }
        if file.path.ends_with(".js") || file.path.ends_with(".mjs") {
            issue(
                "script",
                format!("{} is a script; the page must work without one", file.path),
            );
        }
    }
    let stylesheets_linked = parsed
        .tags
        .iter()
        .filter(|tag| tag.name == "link")
        .filter_map(|tag| tag.get("href"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    // Safety: no script, no handlers, no script URLs, nothing fetched from
    // elsewhere or embedded.
    if parsed.scripts > 0 {
        issue(
            "script",
            format!("the HTML has {} <script> element(s)", parsed.scripts),
        );
    }
    for tag in &parsed.tags {
        for (key, value) in &tag.attributes {
            let lower = value.trim().to_ascii_lowercase();
            if key.starts_with("on") {
                issue(
                    "script",
                    format!("<{}> has the event handler {key}", tag.name),
                );
            } else if matches!(
                key.as_str(),
                "href" | "src" | "action" | "formaction" | "data"
            ) && (lower.starts_with("javascript:")
                || lower.starts_with("vbscript:")
                || lower.starts_with("data:text/html"))
            {
                issue(
                    "script",
                    format!("<{}> {key} runs script: {value}", tag.name),
                );
            } else if (matches!(key.as_str(), "src" | "data")
                || (key == "href" && tag.name == "link"))
                && (lower.starts_with("http:")
                    || lower.starts_with("https:")
                    || lower.starts_with("//"))
            {
                issue(
                    "external-resource",
                    format!("<{}> loads {value} from another site", tag.name),
                );
            }
        }
        if matches!(tag.name.as_str(), "iframe" | "object" | "embed" | "frame") {
            issue(
                "embedded-content",
                format!("the HTML embeds content with <{}>", tag.name),
            );
        }
    }
    for (index, sheet) in styles.iter().enumerate() {
        let lower = sheet.to_ascii_lowercase();
        if lower.contains("expression(") || lower.contains("javascript:") {
            issue("script", format!("style sheet {} runs script", index + 1));
        }
        if lower.contains("@import") {
            issue(
                "external-resource",
                format!("style sheet {} imports another", index + 1),
            );
        }
        for position in ["absolute", "fixed"] {
            let compact = lower.split_whitespace().collect::<String>();
            if compact.contains(&format!("position:{position}")) {
                issue(
                    "absolute-position",
                    format!(
                        "style sheet {} positions content with position: {position}; text must stay in the flow so it can reflow",
                        index + 1
                    ),
                );
            }
        }
        for (property, value) in fixed_widths(&lower) {
            if value > f64::from(narrowest) {
                issue(
                    "fixed-width",
                    format!(
                        "{property}: {value}px is wider than the narrowest viewport ({narrowest}px)"
                    ),
                );
            }
        }
    }
    // Document basics.
    let has_viewport = parsed.tags.iter().any(|tag| {
        tag.name == "meta"
            && tag
                .get("name")
                .is_some_and(|name| name.eq_ignore_ascii_case("viewport"))
            && tag
                .get("content")
                .is_some_and(|content| content.contains("width=device-width"))
    });
    if !has_viewport {
        issue(
            "no-viewport",
            "the HTML has no <meta name=\"viewport\" content=\"width=device-width\">".into(),
        );
    }
    let lang = parsed
        .tags
        .iter()
        .find(|tag| tag.name == "html")
        .and_then(|tag| tag.get("lang"))
        .unwrap_or_default();
    if lang.trim().is_empty() {
        issue("no-lang", "<html> has no lang".into());
    }
    for sheet in stylesheets_linked {
        if !sheet.starts_with("http") && !files.iter().any(|file| file.path == sheet) {
            issue(
                "missing-file",
                format!("index.html links {sheet}, which the project does not have"),
            );
        }
    }
    // Headings.
    let ones = parsed
        .headings
        .iter()
        .filter(|(level, _)| *level == 1)
        .count();
    if ones == 0 {
        issue("no-h1", "the page has no level-one heading".into());
    } else if ones > 1 {
        issue(
            "multiple-h1",
            format!("the page has {ones} level-one headings"),
        );
    }
    let mut previous = 0u8;
    for (level, text) in &parsed.headings {
        if *level > previous + 1 {
            issue(
                "heading-skip",
                format!("heading {text:?} is level {level} after level {previous}"),
            );
        }
        if text.trim().is_empty() {
            issue(
                "empty-heading",
                format!("a level-{level} heading has no text"),
            );
        }
        previous = *level;
    }
    // Links and pictures.
    for (href, name) in &parsed.links {
        match href {
            None => issue(
                "link-without-href",
                format!("link {name:?} has no href and cannot be reached by keyboard"),
            ),
            Some(_) if name.trim().is_empty() => issue(
                "link-without-name",
                format!(
                    "link to {} has no text or label",
                    href.as_deref().unwrap_or_default()
                ),
            ),
            _ => {}
        }
    }
    for tag in parsed.tags.iter().filter(|tag| tag.name == "img") {
        if tag.get("alt").is_none() {
            issue(
                "img-without-alt",
                format!(
                    "<img src=\"{}\"> has no alt",
                    tag.get("src").unwrap_or_default()
                ),
            );
        }
    }
    for (id, wrapped) in &parsed.inputs {
        let labelled = *wrapped || id.as_ref().is_some_and(|id| parsed.labels_for.contains(id));
        if !labelled {
            issue(
                "input-without-label",
                format!(
                    "an input ({}) has no label",
                    id.as_deref().unwrap_or("no id")
                ),
            );
        }
    }
    // Controls only where the behaviour is known.
    let placeholders = page
        .unimplemented
        .iter()
        .map(|item| squash(&item.label))
        .collect::<HashSet<_>>();
    let mut allowed_buttons = HashSet::new();
    let mut allowed_forms = HashSet::new();
    for block in page_blocks(page) {
        if let Block::Action {
            id,
            label,
            behavior,
            ..
        } = block
        {
            match behavior {
                ActionBehavior::Button { .. } => {
                    allowed_buttons.insert(squash(label));
                }
                ActionBehavior::Form { submit_label, .. } => {
                    allowed_forms.insert(id.clone());
                    allowed_buttons.insert(squash(submit_label.as_deref().unwrap_or(label)));
                }
                _ => {}
            }
        }
    }
    for (kind, label) in &parsed.controls {
        let key = squash(label);
        if kind == "button" && placeholders.contains(&key) {
            issue(
                "unimplemented-control",
                format!(
                    "{label:?} is a button, but nothing says what it does; show it as text and list it as unimplemented"
                ),
            );
        } else if kind == "button" && !allowed_buttons.contains(&key) {
            issue(
                "unspecified-control",
                format!("button {label:?} has no behaviour in the specification"),
            );
        } else if kind == "form" && !allowed_forms.contains(label) {
            issue(
                "unspecified-control",
                format!("form {label:?} has no behaviour in the specification"),
            );
        }
    }
    // What the page says must all be there.
    let visible = squash(&parsed.text);
    let mut texts = Vec::new();
    collect_texts(&page.rows, &mut texts);
    let mut found = 0usize;
    for text in &texts {
        if visible.contains(&squash(text)) {
            found += 1;
        } else {
            issue("missing-text", format!("{text:?} is not in the page"));
        }
    }
    let wanted_numbers = texts
        .iter()
        .flat_map(|text| numbers(text))
        .collect::<BTreeSet<_>>();
    let shown_numbers = numbers(&parsed.text);
    for number in wanted_numbers.difference(&shown_numbers) {
        if !visible.contains(&squash(number)) {
            issue(
                "missing-number",
                format!("the number {number} is not in the page"),
            );
        }
    }
    let hrefs = parsed
        .links
        .iter()
        .filter_map(|(href, _)| href.clone())
        .chain(
            parsed
                .tags
                .iter()
                .filter(|tag| tag.name == "form")
                .filter_map(|tag| tag.get("action").map(str::to_owned)),
        )
        .collect::<HashSet<_>>();
    let mut wanted_links = BTreeSet::new();
    for block in page_blocks(page) {
        match block {
            Block::Heading { inlines, .. } | Block::Paragraph { inlines, .. } => {
                links_of(inlines, &mut wanted_links);
            }
            Block::List { entries, .. } => {
                for entry in entries {
                    links_of(entry, &mut wanted_links);
                }
            }
            Block::Figure {
                link: Some(href), ..
            } => {
                wanted_links.insert(href.clone());
            }
            Block::Action {
                behavior: ActionBehavior::Link { href, .. },
                ..
            } => {
                wanted_links.insert(href.clone());
            }
            Block::Action {
                behavior: ActionBehavior::Form { action, .. },
                ..
            } => {
                wanted_links.insert(action.clone());
            }
            _ => {}
        }
    }
    let mut links_found = 0;
    for href in &wanted_links {
        if hrefs.contains(href) {
            links_found += 1;
        } else {
            issue("missing-link", format!("no link goes to {href}"));
        }
    }
    let sources = parsed
        .tags
        .iter()
        .filter_map(|tag| tag.get("src").or_else(|| tag.get("data")))
        .map(str::to_owned)
        .collect::<HashSet<_>>();
    let all_styles = styles.join("\n");
    let mut figures = 0;
    let mut figures_found = 0;
    for block in page_blocks(page) {
        if let Block::Figure { id, asset, .. } = block {
            if asset.is_empty() {
                continue;
            }
            figures += 1;
            if sources.contains(asset) || all_styles.contains(asset.as_str()) {
                figures_found += 1;
            } else {
                issue("missing-figure", format!("{id} ({asset}) is not shown"));
            }
            if !assets.iter().any(|path| path == asset) {
                issue("missing-asset", format!("{asset} is not in the project"));
            }
        }
    }
    let ratio = |found: usize, total: usize| {
        if total == 0 {
            1.0
        } else {
            ((found as f64 / total as f64) * 1000.0).round() / 1000.0
        }
    };
    Validation {
        passed: issues.is_empty(),
        text_coverage: ratio(found, texts.len()),
        link_coverage: ratio(links_found, wanted_links.len()),
        figure_coverage: ratio(figures_found, figures),
        issues,
    }
}

fn links_of(inlines: &[Inline], out: &mut BTreeSet<String>) {
    for inline in inlines {
        if let Inline::Link { href, .. } = inline {
            out.insert(href.clone());
        }
    }
}

fn collect_texts(rows: &[super::types::Row], out: &mut Vec<String>) {
    fn walk(blocks: &[Block], out: &mut Vec<String>) {
        for block in blocks {
            match block {
                Block::Panel { blocks, .. } => walk(blocks, out),
                Block::Figure { .. } => {}
                Block::List { entries, .. } => {
                    for entry in entries {
                        out.push(entry.iter().map(Inline::text).collect());
                    }
                }
                other => {
                    let text = other.plain_text();
                    if !text.trim().is_empty() {
                        out.push(text);
                    }
                }
            }
        }
    }
    for row in rows {
        for column in &row.columns {
            walk(&column.blocks, out);
        }
    }
}

/// `width` and `min-width` declarations in pixels, outside media queries'
/// conditions.
fn fixed_widths(css: &str) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    for property in ["min-width", "width"] {
        let mut from = 0;
        while let Some(at) = css[from..].find(property) {
            let start = from + at;
            from = start + property.len();
            let before = css[..start].chars().rev().find(|c| !c.is_whitespace());
            let previous = css[..start].chars().last();
            // `max-width` and `min-width` contain `width`; conditions sit in
            // parentheses.
            if previous.is_some_and(|c| c == '-' || c.is_ascii_alphanumeric())
                || !matches!(before, Some('{' | ';') | None)
            {
                continue;
            }
            let rest = css[from..].trim_start();
            let Some(rest) = rest.strip_prefix(':') else {
                continue;
            };
            let value = rest
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect::<String>();
            let unit_start = rest.trim_start()[value.len()..].to_owned();
            if unit_start.starts_with("px")
                && let Ok(number) = value.parse::<f64>()
            {
                out.push((property.to_owned(), number));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_links_headings_and_text() {
        let parsed = parse(
            "<html lang=en><h1>Title &amp; more</h1><p>See <a href=\"https://x.org\">the <b>spec</b></a>.</p><a href=\"/y\"><img src=a.png alt=\"Logo\"></a><a href=\"/z\"></a><script>alert(1)</script>",
        );
        assert_eq!(parsed.headings, [(1, "Title & more".into())]);
        assert_eq!(
            parsed.links,
            [
                (Some("https://x.org".into()), "the spec".into()),
                (Some("/y".into()), "Logo".into()),
                (Some("/z".into()), String::new())
            ]
        );
        assert_eq!(parsed.scripts, 1);
        assert!(!parsed.text.contains("alert"));
    }

    #[test]
    fn finds_fixed_widths_outside_media_conditions() {
        let found = fixed_widths(
            "@media (min-width: 900px) { .a { width: 800px; max-width: 2000px; } } .b{min-width:300px}",
        );
        assert_eq!(
            found,
            [("min-width".into(), 300.0), ("width".into(), 800.0)]
        );
    }

    #[test]
    fn numbers_keep_separators() {
        assert_eq!(
            numbers("¥12,800 on 14 March 2026, 18:00."),
            ["12,800", "14", "18:00", "2026"]
                .into_iter()
                .map(String::from)
                .collect()
        );
    }
}
