//! Bounded previews of plain-text files that have no markup of their own:
//! `.txt` notes, logs, configuration files, SQL scripts, patches and source
//! code.
//!
//! The text is shown exactly as written, in a monospace block, so indentation
//! and characters such as `#`, `*` and `_` are not read as Markdown. Nothing
//! in the file is run, and no file it names is opened.

use std::path::Path;

use crate::convert::{ConvertOptions, PageConsumer, read_limited_file};
use crate::document::html::{HtmlBlock, render_blocks_to_pages};
use crate::error::{Error, Result};

const MAX_TEXT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_TEXT_LINES: usize = 1_000_000;
const MAX_TEXT_LINE_BYTES: usize = 1024 * 1024;

/// File extensions, in lower case, that are read as plain text.
pub(crate) const PLAIN_TEXT_EXTENSIONS: &[&str] = &[
    // Plain text. Markdown is read from `.md`, never from `.txt`, so a memo
    // keeps its line breaks and its `#` and `*`.
    "txt", "text", // Logs, settings and data scripts.
    "log", "ini", "cfg", "conf", "sql", "diff", "patch", // Shell and build scripts.
    "sh", "bash", "zsh", "ps1", "psm1", "bat", "cmd", "cmake", "gradle", // Source code.
    "py", "rs", "js", "mjs", "cjs", "jsx", "tsx", "c", "h", "cc", "cpp", "cxx", "hpp", "hh",
    "java", "kt", "kts", "go", "rb", "php", "swift", "cs", "scala", "lua", "pl", "pm", "dart",
    "groovy", "hs", "ex", "exs", "erl", "jl", "f90", "vhd", "vhdl", "asm", "css", "scss", "less",
    "tf", "hcl",
];

/// File names without an extension that are read as plain text.
pub(crate) const PLAIN_TEXT_FILE_NAMES: &[&str] = &[
    "makefile",
    "dockerfile",
    "gemfile",
    "rakefile",
    ".gitignore",
    ".editorconfig",
];

pub(crate) fn is_plain_text_name(file_name: &str, extension: &str) -> bool {
    PLAIN_TEXT_EXTENSIONS.contains(&extension) || PLAIN_TEXT_FILE_NAMES.contains(&file_name)
}

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let bytes = read_limited_file(
        path,
        options.max_input_bytes.min(MAX_TEXT_BYTES),
        "text file",
    )?;
    let (text, encoding_note) = crate::text_encoding::decode_text_input(bytes, "text file")?;
    if text.contains('\0') {
        return Err(Error::InvalidInput(
            "the file contains NUL bytes, so it looks like a binary file rather than text".into(),
        ));
    }
    let (body, removed_controls) = clean_text(&text)?;
    let title = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Text file".into());
    let mut blocks = vec![HtmlBlock::Heading {
        level: 1,
        text: title.clone(),
    }];
    if body.trim().is_empty() {
        blocks.push(HtmlBlock::Paragraph {
            text: "The file has no text.".into(),
        });
    } else {
        blocks.push(HtmlBlock::CodeBlock { text: body });
    }
    let mut warnings = Vec::new();
    warnings.extend(encoding_note);
    if removed_controls > 0 {
        warnings.push(format!(
            "{removed_controls} control characters were removed from the text"
        ));
    }
    let mut page_sink = TextPageSink {
        inner: sink,
        title,
        warnings: &warnings,
    };
    render_blocks_to_pages(&blocks, &mut page_sink, options)?;
    Ok(warnings)
}

/// Drops a byte order mark, turns CR LF and lone CR into LF, and removes
/// control characters other than tab and line feed (terminal colour codes in
/// logs, form feeds in old sources). Returns the text and how many
/// characters were removed.
fn clean_text(text: &str) -> Result<(String, usize)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut output = String::with_capacity(text.len());
    let mut removed = 0usize;
    let mut lines = 0usize;
    let mut line_bytes = 0usize;
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        let character = match character {
            '\r' => {
                if characters.peek() == Some(&'\n') {
                    characters.next();
                }
                '\n'
            }
            // ANSI escape sequences such as `ESC[31m` colour terminal logs.
            '\u{1b}' if characters.peek() == Some(&'[') => {
                characters.next();
                for next in characters.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
                removed += 1;
                continue;
            }
            '\n' | '\t' => character,
            _ if character.is_control() => {
                removed += 1;
                continue;
            }
            _ => character,
        };
        if character == '\n' {
            lines += 1;
            line_bytes = 0;
            if lines > MAX_TEXT_LINES {
                return Err(Error::LimitExceeded(format!(
                    "text file exceeds {MAX_TEXT_LINES} lines"
                )));
            }
        } else {
            line_bytes += character.len_utf8();
            if line_bytes > MAX_TEXT_LINE_BYTES {
                return Err(Error::LimitExceeded(format!(
                    "text file line exceeds {MAX_TEXT_LINE_BYTES} bytes"
                )));
            }
        }
        output.push(character);
    }
    Ok((output, removed))
}

struct TextPageSink<'a> {
    inner: &'a mut dyn PageConsumer,
    title: String,
    warnings: &'a [String],
}

impl PageConsumer for TextPageSink<'_> {
    fn consume(&mut self, mut page: crate::ir::Page) -> Result<()> {
        page.source_format = "text".into();
        if page.title.is_empty() {
            page.title = self.title.clone();
        }
        for warning in self.warnings {
            page.warn(warning.clone());
        }
        self.inner.consume(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_text_as_written_but_drops_terminal_codes_and_controls() {
        let (text, removed) =
            clean_text("\u{feff}# not a heading\r\n\t*x*\r\u{1b}[31mred\u{1b}[0m\u{c}end").unwrap();
        assert_eq!(text, "# not a heading\n\t*x*\nredend");
        assert_eq!(removed, 3);
    }

    #[test]
    fn recognizes_plain_text_names() {
        assert!(is_plain_text_name("server.log", "log"));
        assert!(is_plain_text_name("main.rs", "rs"));
        assert!(is_plain_text_name("makefile", ""));
        assert!(is_plain_text_name(".gitignore", ""));
        assert!(is_plain_text_name("memo.txt", "txt"));
        assert!(is_plain_text_name("memo.text", "text"));
        assert!(!is_plain_text_name("notes.md", "md"));
        assert!(!is_plain_text_name("clip.ts", "ts"));
    }
}
