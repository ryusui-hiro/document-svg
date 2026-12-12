//! The built-in adapter: native, script-free HTML and a mobile-first style
//! sheet whose rows split into columns where they fit.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::code::html_escape;
use crate::error::Result;

use super::layout::{fluid_size, is_inline_action, num};
use super::structure::{BLOCK_GAP, COLUMN_GAP, PAGE_PADDING, PX_PER_PT, ROW_GAP, page_blocks};
use super::types::{ActionBehavior, Block, Inline, TextStyle, WebPage};
use super::{AdapterInput, Generated, GeneratedFile, WebAdapter};

/// Writes `index.html` and `styles.css` from the structured page.
#[derive(Clone, Copy, Debug, Default)]
pub struct HtmlCssAdapter;

impl WebAdapter for HtmlCssAdapter {
    fn name(&self) -> &str {
        "html-css"
    }

    fn generate(&self, input: &AdapterInput<'_>) -> Result<Generated> {
        let narrow = input.viewports.iter().copied().min().unwrap_or(375);
        let wide = input.viewports.iter().copied().max().unwrap_or(1280);
        let mut writer = Writer {
            page: input.page,
            styles: Vec::new(),
            components: BTreeSet::new(),
            narrow,
            wide,
        };
        let html = writer.html(input);
        let css = writer.css(input);
        Ok(Generated {
            files: vec![
                GeneratedFile {
                    path: "index.html".into(),
                    contents: html.into_bytes(),
                },
                GeneratedFile {
                    path: "styles.css".into(),
                    contents: css.into_bytes(),
                },
            ],
            components: writer.components.into_iter().collect(),
        })
    }
}

struct Writer<'a> {
    page: &'a WebPage,
    /// Distinct looks, in order of first use: (declarations, class).
    styles: Vec<(String, String)>,
    components: BTreeSet<String>,
    narrow: u32,
    wide: u32,
}

impl Writer<'_> {
    fn class_for(&mut self, declarations: String, prefix: &str) -> String {
        if let Some((_, class)) = self
            .styles
            .iter()
            .find(|(existing, class)| *existing == declarations && class.starts_with(prefix))
        {
            return class.clone();
        }
        let count = self
            .styles
            .iter()
            .filter(|(_, class)| class.starts_with(prefix))
            .count();
        let class = format!("{prefix}{}", count + 1);
        self.styles.push((declarations, class.clone()));
        class
    }

    fn text_class(&mut self, style: &TextStyle, heading: bool) -> String {
        let mut declarations = String::new();
        if let Some(color) = &style.color
            && *color != self.page.theme.text_color
        {
            let _ = write!(declarations, "color: {};", css_color(color));
        }
        let size = fluid_size(
            style.size_pt,
            self.page.theme.body_size_pt,
            self.narrow,
            self.wide,
        );
        let _ = write!(declarations, " font-size: {};", size.css());
        if heading || style.bold {
            let _ = write!(
                declarations,
                " font-weight: {};",
                if style.bold { 700 } else { 400 }
            );
        }
        if style.italic {
            declarations.push_str(" font-style: italic;");
        }
        if let Some(align) = &style.align {
            let _ = write!(declarations, " text-align: {align};");
        }
        self.class_for(declarations.trim().to_owned(), "t")
    }

    fn html(&mut self, input: &AdapterInput<'_>) -> String {
        let page = self.page;
        let mut out = String::new();
        let _ = writeln!(out, "<!DOCTYPE html>");
        let _ = writeln!(out, "<html lang=\"{}\">", html_escape(&page.lang));
        out.push_str("<head>\n<meta charset=\"utf-8\">\n");
        out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
        let _ = writeln!(
            out,
            "<meta name=\"generator\" content=\"document-svg {} (docsvg web) from {}, page {}\">",
            env!("CARGO_PKG_VERSION"),
            html_escape(&input.source.file),
            input.source.page
        );
        let _ = writeln!(out, "<title>{}</title>", html_escape(&page.title));
        out.push_str("<link rel=\"stylesheet\" href=\"styles.css\">\n</head>\n<body>\n");
        out.push_str("<main class=\"page\">\n");
        let has_h1 =
            page_blocks(page).any(|block| matches!(block, Block::Heading { level: 1, .. }));
        if !has_h1 {
            let _ = writeln!(
                out,
                "<h1 class=\"visually-hidden\">{}</h1>",
                html_escape(&page.title)
            );
        }
        for row in &page.rows {
            let _ = writeln!(
                out,
                "<div class=\"row {}\" id=\"{}\">",
                html_escape(&row.id),
                html_escape(&row.id)
            );
            for column in &row.columns {
                let _ = writeln!(
                    out,
                    "<div class=\"column\" id=\"{}\">",
                    html_escape(&column.id)
                );
                self.blocks(&mut out, &column.blocks);
                out.push_str("</div>\n");
            }
            out.push_str("</div>\n");
        }
        out.push_str("</main>\n</body>\n</html>\n");
        out
    }

    fn blocks(&mut self, out: &mut String, blocks: &[Block]) {
        let mut index = 0;
        while index < blocks.len() {
            if is_inline_action(&blocks[index]) {
                let mut end = index;
                while end < blocks.len() && is_inline_action(&blocks[end]) {
                    end += 1;
                }
                out.push_str("<div class=\"actions\">\n");
                for block in &blocks[index..end] {
                    self.block(out, block);
                }
                out.push_str("</div>\n");
                index = end;
                continue;
            }
            self.block(out, &blocks[index]);
            index += 1;
        }
    }

    fn block(&mut self, out: &mut String, block: &Block) {
        match block {
            Block::Heading {
                id,
                level,
                inlines,
                style,
                ..
            } => {
                self.components.insert("heading".into());
                let class = self.text_class(style, true);
                let _ = writeln!(
                    out,
                    "<h{level} id=\"{}\" class=\"{class}\">{}</h{level}>",
                    html_escape(id),
                    self.inlines(inlines)
                );
            }
            Block::Paragraph {
                id, inlines, style, ..
            } => {
                self.components.insert("paragraph".into());
                let class = self.text_class(style, false);
                let _ = writeln!(
                    out,
                    "<p id=\"{}\" class=\"{class}\">{}</p>",
                    html_escape(id),
                    self.inlines(inlines)
                );
            }
            Block::List {
                id,
                ordered,
                entries,
                style,
                ..
            } => {
                self.components.insert("list".into());
                let class = self.text_class(style, false);
                let tag = if *ordered { "ol" } else { "ul" };
                let _ = writeln!(out, "<{tag} id=\"{}\" class=\"{class}\">", html_escape(id));
                for entry in entries {
                    let _ = writeln!(out, "<li>{}</li>", self.inlines(entry));
                }
                let _ = writeln!(out, "</{tag}>");
            }
            Block::Figure {
                id,
                asset,
                alt,
                width_pt,
                height_pt,
                link,
                ..
            } => {
                if asset.is_empty() {
                    self.components.insert("missing-figure".into());
                    let _ = writeln!(
                        out,
                        "<figure id=\"{}\" class=\"figure figure-missing\"><p>{}</p></figure>",
                        html_escape(id),
                        html_escape(if alt.is_empty() {
                            "Picture not available"
                        } else {
                            alt
                        })
                    );
                    return;
                }
                self.components.insert("figure".into());
                let width = (width_pt * PX_PER_PT).round().max(1.0);
                let height = (height_pt * PX_PER_PT).round().max(1.0);
                let image = format!(
                    "<img src=\"{}\" alt=\"{}\" width=\"{}\" height=\"{}\" decoding=\"async\">",
                    html_escape(asset),
                    html_escape(alt),
                    num(width),
                    num(height)
                );
                match link {
                    Some(href) => {
                        self.components.insert("link".into());
                        let label = if alt.trim().is_empty() {
                            format!(" aria-label=\"{}\"", html_escape(href))
                        } else {
                            String::new()
                        };
                        let _ = writeln!(
                            out,
                            "<figure id=\"{}\" class=\"figure\"><a href=\"{}\"{label}>{image}</a></figure>",
                            html_escape(id),
                            html_escape(href)
                        );
                    }
                    None => {
                        let _ = writeln!(
                            out,
                            "<figure id=\"{}\" class=\"figure\">{image}</figure>",
                            html_escape(id)
                        );
                    }
                }
            }
            Block::Action {
                id,
                label,
                style,
                background,
                behavior,
                ..
            } => self.action(out, id, label, style, background.as_deref(), behavior),
            Block::Panel {
                id,
                background,
                blocks,
                ..
            } => {
                self.components.insert("panel".into());
                let class = self.class_for(format!("background: {};", css_color(background)), "p");
                let heading = blocks.first().and_then(|block| match block {
                    Block::Heading { id, .. } => Some(id.clone()),
                    _ => None,
                });
                match heading {
                    Some(heading) => {
                        let _ = writeln!(
                            out,
                            "<section id=\"{}\" class=\"panel {class}\" aria-labelledby=\"{}\">",
                            html_escape(id),
                            html_escape(&heading)
                        );
                        self.blocks(out, blocks);
                        out.push_str("</section>\n");
                    }
                    None => {
                        let _ = writeln!(
                            out,
                            "<div id=\"{}\" class=\"panel {class}\">",
                            html_escape(id)
                        );
                        self.blocks(out, blocks);
                        out.push_str("</div>\n");
                    }
                }
            }
        }
    }

    fn action(
        &mut self,
        out: &mut String,
        id: &str,
        label: &str,
        style: &TextStyle,
        background: Option<&str>,
        behavior: &ActionBehavior,
    ) {
        let look = |writer: &mut Self| {
            let mut declarations = String::new();
            if let Some(background) = background {
                let _ = write!(declarations, "background: {};", css_color(background));
            }
            if let Some(color) = &style.color {
                let _ = write!(declarations, " color: {};", css_color(color));
            }
            let size = fluid_size(
                style.size_pt,
                writer.page.theme.body_size_pt,
                writer.narrow,
                writer.wide,
            );
            let _ = write!(declarations, " font-size: {};", size.css());
            writer.class_for(declarations.trim().to_owned(), "a")
        };
        match behavior {
            ActionBehavior::Unimplemented => {
                self.components.insert("placeholder".into());
                let _ = writeln!(
                    out,
                    "<p id=\"{}\" class=\"placeholder\" data-behavior=\"unimplemented\">{}</p>",
                    html_escape(id),
                    html_escape(label)
                );
            }
            ActionBehavior::Link { href, .. } => {
                self.components.insert("action-link".into());
                let class = look(self);
                let _ = writeln!(
                    out,
                    "<a id=\"{}\" class=\"action {class}\" href=\"{}\">{}</a>",
                    html_escape(id),
                    html_escape(href),
                    html_escape(label)
                );
            }
            ActionBehavior::Button { event } => {
                self.components.insert("button".into());
                let class = look(self);
                let _ = writeln!(
                    out,
                    "<button id=\"{}\" class=\"action {class}\" type=\"button\" data-event=\"{}\">{}</button>",
                    html_escape(id),
                    html_escape(event),
                    html_escape(label)
                );
            }
            ActionBehavior::Form {
                action,
                method,
                fields,
                submit_label,
            } => {
                self.components.insert("form".into());
                let class = look(self);
                let method = if method.eq_ignore_ascii_case("get") {
                    "get"
                } else {
                    "post"
                };
                let _ = writeln!(
                    out,
                    "<form id=\"{}\" class=\"action-form\" action=\"{}\" method=\"{method}\">",
                    html_escape(id),
                    html_escape(action)
                );
                for field in fields {
                    let field_id = format!("{id}-{}", field.name);
                    let required = if field.required { " required" } else { "" };
                    let _ = writeln!(
                        out,
                        "<div class=\"field\"><label for=\"{}\">{}</label>",
                        html_escape(&field_id),
                        html_escape(&field.label)
                    );
                    if field.kind == "textarea" {
                        let _ = writeln!(
                            out,
                            "<textarea id=\"{}\" name=\"{}\"{required}></textarea></div>",
                            html_escape(&field_id),
                            html_escape(&field.name)
                        );
                    } else {
                        let kind = match field.kind.as_str() {
                            "email" | "tel" | "number" | "date" | "url" => field.kind.as_str(),
                            _ => "text",
                        };
                        let autocomplete = match kind {
                            "email" => " autocomplete=\"email\"",
                            "tel" => " autocomplete=\"tel\"",
                            _ => "",
                        };
                        let _ = writeln!(
                            out,
                            "<input id=\"{}\" name=\"{}\" type=\"{kind}\"{autocomplete}{required}></div>",
                            html_escape(&field_id),
                            html_escape(&field.name)
                        );
                    }
                }
                let _ = writeln!(
                    out,
                    "<button class=\"action {class}\" type=\"submit\">{}</button>\n</form>",
                    html_escape(submit_label.as_deref().unwrap_or(label))
                );
            }
        }
    }

    fn inlines(&mut self, inlines: &[Inline]) -> String {
        let mut out = String::new();
        for inline in inlines {
            let (text, bold, italic) = match inline {
                Inline::Text { text, bold, italic }
                | Inline::Link {
                    text, bold, italic, ..
                } => (text, *bold, *italic),
            };
            let mut piece = html_escape(text);
            if italic {
                piece = format!("<em>{piece}</em>");
            }
            if bold {
                piece = format!("<strong>{piece}</strong>");
            }
            if let Inline::Link { href, .. } = inline {
                self.components.insert("link".into());
                piece = format!("<a href=\"{}\">{piece}</a>", html_escape(href));
            }
            out.push_str(&piece);
        }
        out
    }

    fn css(&self, input: &AdapterInput<'_>) -> String {
        let theme = &self.page.theme;
        let mut out = String::new();
        let _ = writeln!(
            out,
            "/* docsvg web: {}, page {}. Mobile first: each row is one column and\n   splits into columns from the width its media query names. No script. */",
            css_comment(&input.source.file),
            input.source.page
        );
        let rule = |out: &mut String, selector: &str, body: &str| {
            let _ = writeln!(out, "{selector} {{ {body} }}");
        };
        rule(
            &mut out,
            "*, *::before, *::after",
            "box-sizing: border-box;",
        );
        rule(
            &mut out,
            "html",
            "-webkit-text-size-adjust: 100%; text-size-adjust: 100%;",
        );
        rule(
            &mut out,
            "body",
            &format!(
                "margin: 0; background: {}; color: {}; font-family: {}; font-size: 100%; line-height: 1.5; overflow-wrap: anywhere;",
                css_color(&theme.background),
                css_color(&theme.text_color),
                theme.font_family
            ),
        );
        rule(
            &mut out,
            ".page",
            &format!(
                "max-width: {}px; margin: 0 auto; padding: {}px;",
                num(theme.max_width_px),
                num(PAGE_PADDING)
            ),
        );
        rule(
            &mut out,
            ".row",
            &format!(
                "display: grid; grid-template-columns: minmax(0, 1fr); gap: {}px; margin: 0 0 {}px;",
                num(COLUMN_GAP),
                num(ROW_GAP)
            ),
        );
        rule(&mut out, ".row:last-child", "margin-bottom: 0;");
        rule(&mut out, ".column", "min-width: 0;");
        rule(
            &mut out,
            ".column > * + *, .panel > * + *",
            &format!("margin-top: {}px;", num(BLOCK_GAP)),
        );
        rule(
            &mut out,
            "h1, h2, h3, h4, h5, h6, p, ul, ol, figure",
            "margin: 0;",
        );
        rule(&mut out, "h1, h2, h3, h4, h5, h6", "line-height: 1.25;");
        rule(&mut out, "ul, ol", "padding-left: 1.5rem;");
        rule(&mut out, "li + li", "margin-top: 0.25rem;");
        rule(
            &mut out,
            "img",
            "display: block; max-width: 100%; height: auto;",
        );
        rule(
            &mut out,
            "a",
            &format!(
                "color: {}; text-underline-offset: 0.15em;",
                css_color(&theme.link_color)
            ),
        );
        rule(
            &mut out,
            ":focus-visible",
            &format!(
                "outline: 3px solid {}; outline-offset: 2px;",
                css_color(&theme.text_color)
            ),
        );
        rule(
            &mut out,
            ".actions",
            "display: flex; flex-wrap: wrap; gap: 0.75rem;",
        );
        rule(
            &mut out,
            ".action",
            "display: inline-block; min-height: 2.75rem; padding: 0.6em 1.2em; border: 0; border-radius: 0.375rem; font-family: inherit; font-weight: 700; line-height: 1.5; text-decoration: none; cursor: pointer;",
        );
        rule(&mut out, ".placeholder", "font-weight: 700;");
        rule(&mut out, ".panel", "padding: 1rem; border-radius: 0.5rem;");
        rule(
            &mut out,
            ".action-form, .field",
            "display: grid; gap: 0.25rem;",
        );
        rule(
            &mut out,
            ".field input, .field textarea",
            "font: inherit; min-height: 2.75rem; max-width: 100%; padding: 0.5rem; border: 1px solid currentColor; border-radius: 0.25rem;",
        );
        rule(
            &mut out,
            ".figure-missing",
            "padding: 1rem; border: 1px dashed currentColor;",
        );
        rule(
            &mut out,
            ".visually-hidden",
            "clip-path: inset(50%); width: 1px; height: 1px; overflow: hidden; white-space: nowrap;",
        );
        for (declarations, class) in &self.styles {
            rule(&mut out, &format!(".{class}"), declarations);
        }
        // Rows split into columns where every column has room.
        let mut queries: Vec<(f64, Vec<String>)> = Vec::new();
        for row in &self.page.rows {
            let Some(min) = row.min_width_px.filter(|_| row.columns.len() > 1) else {
                continue;
            };
            let template = row
                .columns
                .iter()
                .map(|column| format!("minmax(0, {}fr)", num(column.weight)))
                .collect::<Vec<_>>()
                .join(" ");
            let line = format!(".{} {{ grid-template-columns: {template}; }}", row.id);
            match queries.iter_mut().find(|(width, _)| *width == min) {
                Some((_, lines)) => lines.push(line),
                None => queries.push((min, vec![line])),
            }
        }
        queries.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (width, lines) in queries {
            let _ = writeln!(out, "@media (min-width: {}px) {{", num(width));
            for line in lines {
                let _ = writeln!(out, "  {line}");
            }
            out.push_str("}\n");
        }
        out
    }
}

/// A colour as CSS takes it: hex and named colours pass, anything else is
/// replaced, so a value from the document cannot break out of the rule.
fn css_color(color: &str) -> String {
    let trimmed = color.trim();
    let hex = trimmed.strip_prefix('#').is_some_and(|hex| {
        matches!(hex.len(), 3 | 4 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit())
    });
    let named = !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_alphabetic());
    let functional = (trimmed.starts_with("rgb(") || trimmed.starts_with("rgba("))
        && trimmed.ends_with(')')
        && trimmed[..trimmed.len() - 1]
            .chars()
            .skip_while(|c| *c != '(')
            .skip(1)
            .all(|c| c.is_ascii_digit() || " ,.%".contains(c));
    if hex || named || functional {
        trimmed.to_owned()
    } else {
        "currentColor".into()
    }
}

fn css_comment(text: &str) -> String {
    text.replace("*/", "* /")
}
