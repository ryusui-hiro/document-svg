//! Rich text in cells: the runs of a shared string (`<si><r>`) or an inline
//! string (`<is><r>`), each with the font properties its `<rPr>` changes.

use std::collections::HashMap;
use std::sync::Arc;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::error::{Error, Result};
use crate::ooxml::xlsx::{CellCursor, shown_text};
use crate::ooxml::xlsx_color::Palette;
use crate::ooxml::{attribute, decode_xml_reference, local_name};

/// One run of a rich-text cell. A property left `None` is the cell font's.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct RichRun {
    pub text: String,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub color: Option<String>,
    pub size: Option<f64>,
    pub family: Option<String>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    /// How far it stands above the line, as a share of its size.
    pub raised: Option<f64>,
}

/// How much smaller raised and lowered text is.
pub(super) const RAISED_SIZE: f64 = 2.0 / 3.0;

/// How far a `vertAlign` raises text, as a share of its size.
pub(super) fn raised_by(start: &BytesStart<'_>) -> f64 {
    match attribute(start, b"val").as_deref() {
        Some("superscript") => 0.5,
        Some("subscript") => -0.14,
        _ => 0.0,
    }
}

/// The runs of a text as its `lines` break it, or nothing where the lines
/// hold more than the text does. The spaces and breaks between two lines are
/// in neither.
pub(super) fn runs_of_lines(runs: &[RichRun], lines: &[String]) -> Option<Vec<Vec<RichRun>>> {
    let mut source = runs
        .iter()
        .enumerate()
        .flat_map(|(index, run)| run.text.chars().map(move |character| (index, character)))
        .peekable();
    let mut output = Vec::with_capacity(lines.len());
    for line in lines {
        let mut pieces = Vec::<(usize, String)>::new();
        for (at, wanted) in line.chars().enumerate() {
            let index = loop {
                let (index, character) = source.next()?;
                if character == wanted {
                    break index;
                }
                if at > 0 || !character.is_whitespace() {
                    return None;
                }
            };
            match pieces.last_mut() {
                Some((last, text)) if *last == index => text.push(wanted),
                _ => pieces.push((index, wanted.to_string())),
            }
        }
        output.push(
            pieces
                .into_iter()
                .map(|(index, text)| RichRun {
                    text,
                    ..runs[index].clone()
                })
                .collect(),
        );
    }
    source
        .all(|(_, character)| character.is_whitespace())
        .then_some(output)
}

impl RichRun {
    fn has_look_of(&self, other: &Self) -> bool {
        self.bold == other.bold
            && self.italic == other.italic
            && self.color == other.color
            && self.size == other.size
            && self.family == other.family
            && self.underline == other.underline
            && self.strike == other.strike
            && self.raised == other.raised
    }
}

/// The runs of each rich-text cell, by (row, column).
pub(super) type CellRuns = HashMap<(usize, usize), Arc<Vec<RichRun>>>;

/// Collects the runs of one `<si>` or `<is>`. Phonetic guides (`rPh`) are
/// not part of the text.
#[derive(Default)]
struct RunCollector {
    runs: Vec<RichRun>,
    current: Option<RichRun>,
    in_properties: bool,
    in_text: bool,
    in_phonetic: bool,
}

impl RunCollector {
    fn start(&mut self, name: &[u8], start: &BytesStart<'_>, palette: &Palette) {
        match name {
            b"r" => self.current = Some(RichRun::default()),
            b"rPh" => self.in_phonetic = true,
            b"rPr" => {
                self.in_properties = true;
                // A run with a font of its own has all of it: what it does not
                // name is off, whatever the cell says.
                if let Some(run) = self.current.as_mut() {
                    run.bold = Some(false);
                    run.italic = Some(false);
                    run.underline = Some(false);
                    run.strike = Some(false);
                    run.raised = Some(0.0);
                }
            }
            b"t" if !self.in_phonetic => self.in_text = true,
            _ if self.in_properties => {
                if let Some(run) = self.current.as_mut() {
                    apply_property(run, name, start, palette);
                }
            }
            _ => {}
        }
    }

    fn text(&mut self, value: &str) {
        if !self.in_text {
            return;
        }
        let value = shown_text(value);
        match self.current.as_mut() {
            Some(run) => run.text.push_str(&value),
            // Text outside a run, as `<si><t>` has it, is a plain run.
            None => self.runs.push(RichRun {
                text: value,
                ..RichRun::default()
            }),
        }
    }

    fn end(&mut self, name: &[u8]) {
        match name {
            b"r" => self.runs.extend(self.current.take()),
            b"rPh" => self.in_phonetic = false,
            b"rPr" => self.in_properties = false,
            b"t" => self.in_text = false,
            _ => {}
        }
    }

    /// The runs, if any of them changes the font; plain text is `None`.
    fn finish(&mut self) -> Option<Vec<RichRun>> {
        let mut runs = std::mem::take(&mut self.runs);
        // Generators may write a run per character. Those that look the same
        // are one run.
        runs.dedup_by(|next, run| {
            let same = run.has_look_of(next);
            if same {
                run.text.push_str(&next.text);
            }
            same
        });
        *self = Self::default();
        runs.iter()
            .any(|run| {
                run.bold.is_some()
                    || run.italic.is_some()
                    || run.color.is_some()
                    || run.size.is_some()
                    || run.family.is_some()
                    || run.underline.is_some()
                    || run.strike.is_some()
                    || run.raised.is_some()
            })
            .then_some(runs)
    }
}

fn apply_property(run: &mut RichRun, name: &[u8], start: &BytesStart<'_>, palette: &Palette) {
    let on = || attribute(start, b"val").is_none_or(|value| value != "0" && value != "false");
    match name {
        b"b" => run.bold = Some(on()),
        b"i" => run.italic = Some(on()),
        // Every underline but `none`: single, double and the accounting ones.
        b"u" => run.underline = Some(attribute(start, b"val").as_deref() != Some("none")),
        b"strike" => run.strike = Some(on()),
        b"vertAlign" => run.raised = Some(raised_by(start)),
        b"sz" => run.size = attribute(start, b"val").and_then(|value| value.parse().ok()),
        b"rFont" => {
            run.family = attribute(start, b"val")
                .map(|name| crate::ooxml::font_metrics::with_fallback(&name));
        }
        b"color" => run.color = palette.color(start),
        _ => {}
    }
}

fn decode_text(event: &Event<'_>) -> Result<Option<String>> {
    Ok(match event {
        Event::Text(text) => Some(
            text.decode()
                .map_err(|error| Error::InvalidInput(format!("invalid rich text: {error}")))?
                .into_owned(),
        ),
        Event::GeneralRef(reference) => Some(decode_xml_reference(reference, "rich text")?),
        _ => None,
    })
}

/// The runs of every rich shared string, by its index in `sharedStrings.xml`.
/// The cells that use a string share its runs.
pub(super) fn parse_shared_rich_runs(
    xml: &[u8],
    palette: &Palette,
    max_events: usize,
) -> Result<HashMap<usize, Arc<Vec<RichRun>>>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut collector = RunCollector::default();
    let mut index = 0usize;
    let mut output = HashMap::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "sharedStrings.xml event limit exceeded".into(),
            ));
        }
        let event = reader.read_event_into(&mut buffer)?;
        match &event {
            Event::Start(start) | Event::Empty(start) => {
                collector.start(local_name(start.name().as_ref()), start, palette)
            }
            Event::End(end) => {
                let qualified = end.name();
                let name = local_name(qualified.as_ref());
                collector.end(name);
                if name == b"si" {
                    if let Some(runs) = collector.finish() {
                        output.insert(index, Arc::new(runs));
                    }
                    index += 1;
                }
            }
            Event::Eof => break,
            other => {
                if let Some(text) = decode_text(other)? {
                    collector.text(&text);
                }
            }
        }
        buffer.clear();
    }
    Ok(output)
}

/// The runs of every rich-text cell of a sheet, by (row, column): inline
/// strings read here, shared strings looked up in `shared`.
pub(super) fn parse_rich_cells(
    xml: &[u8],
    shared: &HashMap<usize, Arc<Vec<RichRun>>>,
    palette: &Palette,
    max_events: usize,
) -> Result<CellRuns> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut collector = RunCollector::default();
    let mut cursor = CellCursor::default();
    let mut cell = None::<((usize, usize), String)>;
    let mut in_inline = false;
    let mut in_value = false;
    let mut value = String::new();
    let mut output = HashMap::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "worksheet rich-text event limit exceeded".into(),
            ));
        }
        let event = reader.read_event_into(&mut buffer)?;
        match &event {
            Event::Start(start) => match local_name(start.name().as_ref()) {
                b"row" => {
                    cursor.start_row(start);
                }
                b"c" => {
                    cell = cursor
                        .cell(start)
                        .map(|position| (position, attribute(start, b"t").unwrap_or_default()));
                }
                b"is" if cell.is_some() => in_inline = true,
                b"v" if cell.is_some() => {
                    in_value = true;
                    value.clear();
                }
                name if in_inline => collector.start(name, start, palette),
                _ => {}
            },
            Event::Empty(start) if in_inline => {
                collector.start(local_name(start.name().as_ref()), start, palette)
            }
            Event::Empty(start) => match local_name(start.name().as_ref()) {
                b"row" => {
                    cursor.start_row(start);
                }
                b"c" => {
                    cursor.cell(start);
                }
                _ => {}
            },
            Event::End(end) => match local_name(end.name().as_ref()) {
                b"is" => {
                    in_inline = false;
                    if let Some(((row, column), _)) = cell.as_ref()
                        && let Some(runs) = collector.finish()
                    {
                        output.insert((*row, *column), Arc::new(runs));
                    }
                }
                b"v" => {
                    in_value = false;
                    if let Some(((row, column), kind)) = cell.as_ref()
                        && kind == "s"
                        && let Ok(index) = value.trim().parse::<usize>()
                        && let Some(runs) = shared.get(&index)
                    {
                        output.insert((*row, *column), Arc::clone(runs));
                    }
                }
                b"c" => cell = None,
                name if in_inline => collector.end(name),
                _ => {}
            },
            Event::Eof => break,
            other => {
                if let Some(text) = decode_text(other)? {
                    if in_inline {
                        collector.text(&text);
                    } else if in_value {
                        value.push_str(&text);
                    }
                }
            }
        }
        buffer.clear();
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_runs_that_change_the_font_and_skips_plain_strings() {
        let xml = br#"<sst><si><t>Plain</t></si><si><r><t xml:space="preserve">Status: </t></r><r><rPr><b/><color rgb="FF00B050"/><sz val="12"/></rPr><t>paid</t></r><rPh><t>x</t></rPh></si></sst>"#;
        let runs = parse_shared_rich_runs(xml, &Palette::default(), 1_000).unwrap();
        assert_eq!(runs.len(), 1);
        let rich = &runs[&1];
        assert_eq!(rich.len(), 2);
        assert_eq!(rich[0].text, "Status: ");
        assert_eq!(rich[1].bold, Some(true));
        assert_eq!(rich[1].color.as_deref(), Some("#00B050"));
        assert_eq!(rich[1].size, Some(12.0));
    }
}
