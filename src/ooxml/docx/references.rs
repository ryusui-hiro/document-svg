//! `STYLEREF` in headers and footers: the text of the paragraph or of the
//! characters on the page that have a style.

use std::collections::{HashMap, HashSet};

use super::model::{OBJECT, Paragraph};
use super::run::Run;
use super::{STYLE_FIELD_END, STYLE_FIELD_PART, STYLE_FIELD_START};

/// A `STYLEREF` field being read.
#[derive(Clone, Debug, Default)]
pub(super) struct StyleField {
    /// The id of the style.
    pub(super) style: String,
    /// `\n`, `\r`, `\w`, `\s`: the number of the paragraph, not its text.
    pub(super) number: bool,
    /// `\l`: the last one on the page, not the first.
    pub(super) last: bool,
    /// The text that Word left in the file.
    pub(super) cached: String,
    /// The formatting of that text.
    pub(super) run: Option<Run>,
}

impl StyleField {
    /// Reads `STYLEREF "Heading 1" \n`, with the id for a name from `find`.
    pub(super) fn read(instruction: &str, find: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let instruction = instruction.trim();
        let rest = instruction
            .get(.."STYLEREF".len())
            .filter(|name| name.eq_ignore_ascii_case("STYLEREF"))
            .map(|name| instruction[name.len()..].trim_start())?;
        let quotes = ['"', '“', '”'];
        let (name, switches) = match rest.strip_prefix(quotes) {
            Some(rest) => rest.split_once(quotes)?,
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        let style = find(name.trim())?;
        let mut field = Self {
            style,
            ..Self::default()
        };
        for switch in switches.split_whitespace() {
            match switch.to_ascii_lowercase().as_str() {
                "\\n" | "\\r" | "\\w" | "\\s" => field.number = true,
                "\\l" => field.last = true,
                _ => {}
            }
        }
        Some(field)
    }

    /// The text of a run that stands for the field.
    pub(super) fn marker(&self) -> String {
        let kind = match (self.number, self.last) {
            (false, false) => 't',
            (false, true) => 'T',
            (true, false) => 'n',
            (true, true) => 'N',
        };
        format!(
            "{STYLE_FIELD_START}{kind}{}{STYLE_FIELD_PART}{}{STYLE_FIELD_END}",
            self.style, self.cached
        )
    }
}

/// The text with a style, and the number of its paragraph.
#[derive(Clone, Debug, Default)]
struct Styled {
    text: String,
    number: String,
}

/// The first and the last text with each style on the page, and the last one
/// before it.
#[derive(Debug, Default)]
pub(super) struct StyleTexts {
    /// The styles that some header or footer asks for.
    wanted: HashSet<String>,
    page: HashMap<String, (Styled, Styled)>,
    before: HashMap<String, Styled>,
}

impl StyleTexts {
    pub(super) fn new(wanted: HashSet<String>) -> Self {
        Self {
            wanted,
            ..Self::default()
        }
    }

    pub(super) fn is_wanted(&self) -> bool {
        !self.wanted.is_empty()
    }

    /// Notes what the paragraph holds, which has the number `number`.
    pub(super) fn note(&mut self, paragraph: &Paragraph, number: &str) {
        if self.wanted.contains(&paragraph.style_id) {
            let text = plain(paragraph.runs.iter());
            if !text.is_empty() {
                self.add(&paragraph.style_id, text, number);
            }
        }
        let mut rest = paragraph.runs.as_slice();
        while let Some(style) = rest.first().map(|run| run.style_id.clone()) {
            let count = rest.iter().take_while(|run| run.style_id == style).count();
            let (same, after) = rest.split_at(count);
            // Spaces alone count too: legal texts clear a heading of the
            // header with them.
            if let Some(style) = style.filter(|style| self.wanted.contains(style))
                && same.iter().any(|run| !run.hidden && !run.text.is_empty())
            {
                self.add(&style, plain(same.iter()), number);
            }
            rest = after;
        }
    }

    fn add(&mut self, style: &str, text: String, number: &str) {
        let styled = Styled {
            text,
            number: number.trim().trim_end_matches('.').to_owned(),
        };
        self.page
            .entry(style.to_owned())
            .and_modify(|(_, last)| last.clone_from(&styled))
            .or_insert_with(|| (styled.clone(), styled));
    }

    pub(super) fn end_page(&mut self) {
        for (style, (_, last)) in self.page.drain() {
            self.before.insert(style, last);
        }
    }

    /// Puts the text into `text` where it has the marks of such fields.
    pub(super) fn fill(&self, text: &str) -> String {
        let mut output = String::with_capacity(text.len());
        let mut rest = text;
        while let Some((before, field)) = rest.split_once(STYLE_FIELD_START) {
            output.push_str(before);
            let Some((field, after)) = field.split_once(STYLE_FIELD_END) else {
                return output;
            };
            let (style, cached) = field.split_once(STYLE_FIELD_PART).unwrap_or((field, ""));
            let mut style = style.chars();
            let kind = style.next().unwrap_or('t');
            let style = style.as_str();
            let found = match self.page.get(style) {
                Some((first, _)) if kind.is_lowercase() => Some(first),
                Some((_, last)) => Some(last),
                None => self.before.get(style),
            };
            output.push_str(match found {
                Some(found) if kind.eq_ignore_ascii_case(&'n') => &found.number,
                Some(found) => &found.text,
                None => cached,
            });
            rest = after;
        }
        output.push_str(rest);
        output
    }
}

/// The text of runs without line breaks and the marks of objects and fields.
fn plain<'a>(runs: impl Iterator<Item = &'a Run>) -> String {
    let text = runs
        .filter(|run| !run.hidden)
        .flat_map(|run| run.text.chars())
        .filter(|character| *character != OBJECT)
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect::<String>();
    text.trim().to_owned()
}
