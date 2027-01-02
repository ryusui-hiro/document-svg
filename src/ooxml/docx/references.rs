//! The fields in headers and footers that Word works out for each page:
//! `STYLEREF`, the text of the paragraph or of the characters on the page that
//! have a style, `DOCPROPERTY`, and `IF` about them and about page numbers.

use std::cmp::Ordering;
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
    /// A `DOCPROPERTY`: what it shows.
    value: Option<String>,
    /// An `IF`: its code, with marks for the fields in it.
    condition: Option<String>,
    /// The text that Word left in the file.
    pub(super) cached: String,
    /// The formatting of that text.
    pub(super) run: Option<Run>,
}

impl StyleField {
    /// Reads `STYLEREF "Heading 1" \n`, with the id for a name from `find`.
    /// The same for `DOCPROPERTY` and `IF`.
    pub(super) fn read(
        instruction: &str,
        find: impl Fn(&str) -> Option<String>,
        properties: &HashMap<String, String>,
    ) -> Option<Self> {
        let instruction = instruction.trim();
        let (kind, rest) = instruction.split_once(char::is_whitespace)?;
        let rest = rest.trim_start();
        match kind.to_ascii_uppercase().as_str() {
            "STYLEREF" => {}
            "DOCPROPERTY" => {
                let name = operands(rest).into_iter().next()?;
                // Only `\\* Upper` and its like would change the text.
                let changed = operands(rest).windows(2).any(|pair| {
                    pair[0] == "\\*"
                        && !matches!(
                            pair[1].to_ascii_uppercase().as_str(),
                            "MERGEFORMAT" | "CHARFORMAT"
                        )
                });
                let value = properties.get(&name.to_lowercase()).filter(|_| !changed)?;
                return Some(Self {
                    value: Some(value.clone()),
                    ..Self::default()
                });
            }
            "IF" => {
                return Some(Self {
                    condition: Some(rest.to_owned()),
                    ..Self::default()
                });
            }
            _ => return None,
        }
        let quotes = ['"', '“', '”'];
        let (name, switches) = match rest.strip_prefix(quotes) {
            Some(rest) => rest.split_once(quotes)?,
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        // Word writes the other names of a style behind its own.
        let style =
            find(name.trim()).or_else(|| name.split(',').find_map(|name| find(name.trim())))?;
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
        let special = match (&self.value, &self.condition) {
            (Some(value), _) => Some(('v', value)),
            (None, Some(condition)) => Some(('i', condition)),
            (None, None) => None,
        };
        if let Some((kind, content)) = special {
            return format!(
                "{STYLE_FIELD_START}{kind}{content}{STYLE_FIELD_PART}{}{STYLE_FIELD_END}",
                self.cached
            );
        }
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
    /// The text of the page is set, and with it what its header shows.
    pub(super) settled: bool,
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
            // The mark of the paragraph is text with the style too.
            let marked = after.is_empty() && paragraph.mark.style_id == style;
            // Spaces alone count too: legal texts clear a heading of the
            // header with them.
            if let Some(style) = style.filter(|style| self.wanted.contains(style))
                && same.iter().any(|run| !run.hidden && !run.text.is_empty())
            {
                // A space that does not break a line comes out as one that does.
                let mut text = plain(same.iter()).replace('\u{a0}', " ");
                if marked {
                    text.push('\n');
                }
                self.add(&style, text, number);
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
            let Some((content, cached, after)) = split_field(field) else {
                return output;
            };
            output.push_str(&self.value(content, cached));
            rest = after;
        }
        output.push_str(rest);
        output
    }

    fn value(&self, content: &str, cached: &str) -> String {
        let mut style = content.chars();
        let kind = style.next().unwrap_or('t');
        let style = style.as_str();
        if kind == 'v' {
            return style.to_owned();
        }
        if kind == 'i' {
            let operands = operands(style)
                .into_iter()
                .map(|operand| self.fill(&operand))
                .collect::<Vec<_>>();
            return choice(&operands).map_or_else(|| cached.to_owned(), str::to_owned);
        }
        let found = match self.page.get(style) {
            Some((first, _)) if kind.is_lowercase() => Some(first),
            Some((_, last)) => Some(last),
            None => self.before.get(style),
        };
        match found {
            // Until then, a header is as tall as without the mark, as most
            // pages start with a text that changes it.
            Some(found) if !self.settled && kind.eq_ignore_ascii_case(&'t') => {
                found.text.trim_end_matches('\n').to_owned()
            }
            // Word counts a paragraph without a number as 0.
            Some(found) if kind.eq_ignore_ascii_case(&'n') && found.number.is_empty() => "0".into(),
            Some(found) if kind.eq_ignore_ascii_case(&'n') => found.number.clone(),
            Some(found) => found.text.clone(),
            None => cached.to_owned(),
        }
    }
}

/// Splits what follows the start of a field into its content, the text that
/// Word left and what comes after it. Fields nest.
fn split_field(field: &str) -> Option<(&str, &str, &str)> {
    let (mut depth, mut part) = (0usize, None);
    for (index, character) in field.char_indices() {
        match character {
            STYLE_FIELD_START => depth += 1,
            STYLE_FIELD_PART if depth == 0 => part = part.or(Some(index)),
            STYLE_FIELD_END if depth == 0 => {
                let after = &field[index + character.len_utf8()..];
                let part = part.unwrap_or(index);
                let cached = field[part..index].trim_start_matches(STYLE_FIELD_PART);
                return Some((&field[..part], cached, after));
            }
            STYLE_FIELD_END => depth -= 1,
            _ => {}
        }
    }
    None
}

/// The words of a field code: what stands in quotes is one, and so is a
/// field in it.
fn operands(code: &str) -> Vec<String> {
    let is_operator = |character| matches!(character, '=' | '<' | '>');
    let mut words = Vec::new();
    let mut characters = code.chars().peekable();
    loop {
        while characters
            .next_if(|character| character.is_whitespace())
            .is_some()
        {}
        let Some(&first) = characters.peek() else {
            return words;
        };
        let quoted = matches!(first, '"' | '“' | '”');
        if quoted {
            characters.next();
        }
        let operator = !quoted && is_operator(first);
        let (mut word, mut depth) = (String::new(), 0usize);
        while let Some(&character) = characters.peek() {
            let ends = depth == 0
                && if quoted {
                    matches!(character, '"' | '“' | '”')
                } else {
                    character.is_whitespace() || is_operator(character) != operator
                };
            if ends {
                if quoted {
                    characters.next();
                }
                break;
            }
            match character {
                STYLE_FIELD_START => depth += 1,
                STYLE_FIELD_END => depth = depth.saturating_sub(1),
                _ => {}
            }
            word.push(character);
            characters.next();
        }
        words.push(word);
    }
}

/// What an `IF` of these words shows.
fn choice(words: &[String]) -> Option<&str> {
    let [left, operator, right, rest @ ..] = words else {
        return None;
    };
    let order = match (left.trim().parse::<f64>(), right.trim().parse::<f64>()) {
        (Ok(left), Ok(right)) => left.partial_cmp(&right)?,
        _ if right.contains(['*', '?']) && matches!(operator.as_str(), "=" | "<>") => {
            if fits(left, right) {
                Ordering::Equal
            } else {
                Ordering::Less
            }
        }
        _ => left.cmp(right),
    };
    let holds = match operator.as_str() {
        "=" => order == Ordering::Equal,
        "<>" => order != Ordering::Equal,
        "<" => order == Ordering::Less,
        ">" => order == Ordering::Greater,
        "<=" => order != Ordering::Greater,
        ">=" => order != Ordering::Less,
        _ => return None,
    };
    let text = rest.get(usize::from(!holds)).map_or("", String::as_str);
    // A switch is no text.
    Some(if text.starts_with('\\') { "" } else { text })
}

/// Whether `text` is as `pattern` says, in which `*` stands for any text and
/// `?` for any character.
fn fits(text: &str, pattern: &str) -> bool {
    let text = text.chars().collect::<Vec<_>>();
    let mut reached = vec![false; text.len() + 1];
    reached[0] = true;
    for sign in pattern.chars() {
        if sign == '*' {
            let first = reached.iter().position(|reached| *reached);
            for (index, reached) in reached.iter_mut().enumerate() {
                *reached = first.is_some_and(|first| index >= first);
            }
            continue;
        }
        for index in (0..text.len()).rev() {
            reached[index + 1] = reached[index] && (sign == '?' || sign == text[index]);
        }
        reached[0] = false;
    }
    reached[text.len()]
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
