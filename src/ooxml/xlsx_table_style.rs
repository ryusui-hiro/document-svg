//! Tables of a worksheet ("Format as Table") and the looks that their styles
//! give the cells. A cell keeps what its own format says; the style shows
//! where that says nothing.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::error::{Error, Result};
use crate::ooxml::xlsx_cell_look::CellBorder;
use crate::ooxml::xlsx_color::Palette;
use crate::ooxml::{attribute, local_name};

const PRESETS: &str = include_str!("xlsx_table_styles.txt");

/// What a differential format or a part of a table style says of a cell.
#[derive(Clone, Debug, Default)]
pub(super) struct Look {
    pub(super) border: Option<CellBorder>,
    pub(super) text: Option<String>,
    pub(super) fill: Option<String>,
    pub(super) bold: Option<bool>,
    pub(super) italic: Option<bool>,
    pub(super) underline: Option<bool>,
    pub(super) strike: Option<bool>,
}

/// The parts of a table, the ones that show over the others first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Part {
    LastTotal,
    FirstTotal,
    LastHeader,
    FirstHeader,
    Total,
    Header,
    FirstColumn,
    LastColumn,
    FirstRowStripe,
    SecondRowStripe,
    FirstColumnStripe,
    SecondColumnStripe,
    Whole,
}

impl Part {
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "lastTotalCell" => Self::LastTotal,
            "firstTotalCell" => Self::FirstTotal,
            "lastHeaderCell" => Self::LastHeader,
            "firstHeaderCell" => Self::FirstHeader,
            "totalRow" => Self::Total,
            "headerRow" => Self::Header,
            "firstColumn" => Self::FirstColumn,
            "lastColumn" => Self::LastColumn,
            "firstRowStripe" => Self::FirstRowStripe,
            "secondRowStripe" => Self::SecondRowStripe,
            "firstColumnStripe" => Self::FirstColumnStripe,
            "secondColumnStripe" => Self::SecondColumnStripe,
            "wholeTable" => Self::Whole,
            _ => return None,
        })
    }
}

/// A part of a style, with how many rows or columns a stripe has.
#[derive(Clone, Debug)]
struct Element {
    part: Part,
    size: usize,
    look: Look,
}

/// The table styles that a workbook defines itself.
#[derive(Clone, Debug, Default)]
pub(super) struct TableStyles {
    own: Vec<(String, Vec<Element>)>,
}

impl TableStyles {
    /// Reads `<tableStyles>`; `looks` are the differential formats.
    pub(super) fn parse(xml: &[u8], looks: &[Look], max_events: usize) -> Result<Self> {
        let mut styles = Self::default();
        if !xml.windows(11).any(|window| window == b"<tableStyle") {
            return Ok(styles);
        }
        each_element(xml, max_events, |start| {
            match local_name(start.name().as_ref()) {
                b"tableStyle" => styles
                    .own
                    .push((attribute(start, b"name").unwrap_or_default(), Vec::new())),
                b"tableStyleElement" => {
                    let part = attribute(start, b"type").and_then(|name| Part::of(&name));
                    let look = attribute(start, b"dxfId")
                        .and_then(|id| id.parse::<usize>().ok())
                        .and_then(|id| looks.get(id));
                    if let (Some((_, elements)), Some(part), Some(look)) =
                        (styles.own.last_mut(), part, look)
                    {
                        elements.push(Element {
                            part,
                            size: number(start, b"size").unwrap_or(1).max(1),
                            look: look.clone(),
                        });
                    }
                }
                _ => {}
            }
        })?;
        Ok(styles)
    }

    fn named(&self, name: &str, palette: &Palette) -> Option<Vec<Element>> {
        let own = self.own.iter().find(|(own, _)| own == name);
        own.map(|(_, elements)| elements.clone())
            .or_else(|| preset(name, palette))
    }
}

/// One of the styles that come with Excel.
fn preset(name: &str, palette: &Palette) -> Option<Vec<Element>> {
    let mut lines = PRESETS.lines();
    let accent = lines.by_ref().find_map(|line| {
        line.strip_prefix("= ")?.split(' ').find_map(|style| {
            let (style, accent) = style.split_once(':').unwrap_or((style, "1"));
            (style == name).then_some(accent)
        })
    })?;
    let color = |value: &str| {
        let (theme, tint) = value.split_once(',').unwrap_or((value, "0"));
        let theme = if theme == "a" { accent } else { theme };
        palette.theme_color(theme.parse().ok()?, tint.parse().ok()?)
    };
    let elements = lines
        .take_while(|line| !line.starts_with('='))
        .filter_map(|line| {
            let (part, says) = line.split_once(": ")?;
            let mut look = Look::default();
            for item in says.split(" | ") {
                let words = item.split(' ').collect::<Vec<_>>();
                match words[..] {
                    ["b"] => look.bold = Some(true),
                    ["text", value] => look.text = color(value),
                    ["fill", value] => look.fill = color(value),
                    [side, line, value] => {
                        look.border
                            .get_or_insert_default()
                            .set_line(side, line, color(value))
                    }
                    _ => {}
                }
            }
            Some(Element {
                part: Part::of(part)?,
                size: 1,
                look,
            })
        });
    Some(elements.collect())
}

/// A table on a sheet, whose rows and columns count from 0.
#[derive(Clone, Debug, Default)]
pub(super) struct Table {
    /// The first row and column, and the last.
    pub(super) first: (usize, usize),
    pub(super) last: (usize, usize),
    header_rows: usize,
    total_rows: usize,
    first_column: bool,
    last_column: bool,
    row_stripes: bool,
    column_stripes: bool,
    style: Vec<Element>,
    /// Rows that do not show; the stripes pass over them.
    hidden: Vec<usize>,
}

impl Table {
    /// Reads a table part. A table without a style, or with one that is not
    /// known, has nothing to show.
    pub(super) fn parse(
        xml: &[u8],
        styles: &TableStyles,
        palette: &Palette,
        range: impl Fn(&str) -> Option<((usize, usize), (usize, usize))>,
        max_events: usize,
    ) -> Result<Option<Self>> {
        let mut table = None::<Self>;
        each_element(xml, max_events, |start| {
            match local_name(start.name().as_ref()) {
                // An extension at the end has an element of the same name.
                b"table" if table.is_none() => {
                    table = attribute(start, b"ref")
                        .and_then(|value| range(&value))
                        .map(|(first, last)| Self {
                            first,
                            last,
                            header_rows: number(start, b"headerRowCount").unwrap_or(1),
                            total_rows: number(start, b"totalsRowCount").unwrap_or(0),
                            ..Self::default()
                        });
                }
                b"tableStyleInfo" => {
                    let flag = |name: &[u8]| {
                        matches!(attribute(start, name).as_deref(), Some("1" | "true"))
                    };
                    if let Some(table) = &mut table {
                        table.first_column = flag(b"showFirstColumn");
                        table.last_column = flag(b"showLastColumn");
                        table.row_stripes = flag(b"showRowStripes");
                        table.column_stripes = flag(b"showColumnStripes");
                        table.style = attribute(start, b"name")
                            .and_then(|name| styles.named(&name, palette))
                            .unwrap_or_default();
                    }
                }
                _ => {}
            }
        })?;
        Ok(table.filter(|table| !table.style.is_empty()))
    }

    pub(super) fn hide_rows(&mut self, hidden: impl Iterator<Item = usize>) {
        self.hidden = hidden
            .filter(|row| (self.first.0..=self.last.0).contains(row))
            .collect();
        self.hidden.sort_unstable();
    }

    /// What the style says of a cell, or nothing of one outside the table.
    pub(super) fn look(&self, row: usize, column: usize) -> Option<Look> {
        let mut look = self.look_alone(row, column)?;
        // Of two lines in one place, that of the header or the total shows.
        let framed = |row: usize| {
            row < self.first.0 + self.header_rows || row + self.total_rows > self.last.0
        };
        if let Some(border) = &mut look.border
            && !framed(row)
        {
            let neighbour = |row: Option<usize>| {
                row.filter(|row| framed(*row))
                    .and_then(|row| self.look_alone(row, column))
                    .and_then(|look| look.border)
            };
            if neighbour(row.checked_sub(1)).is_some_and(|border| border.has("bottom")) {
                border.clear("top");
            }
            if neighbour(Some(row + 1)).is_some_and(|border| border.has("top")) {
                border.clear("bottom");
            }
        }
        Some(look)
    }

    fn look_alone(&self, row: usize, column: usize) -> Option<Look> {
        let ((top, left), (bottom, right)) = (self.first, self.last);
        if !(top..=bottom).contains(&row) || !(left..=right).contains(&column) {
            return None;
        }
        let first_data = top + self.header_rows;
        let end_data = (bottom + 1).saturating_sub(self.total_rows);
        let (header, total) = (row < first_data, row >= end_data);
        let mut look = Look::default();
        let mut elements = self.style.iter().collect::<Vec<_>>();
        elements.sort_by_key(|element| element.part as usize);
        for element in &elements {
            let stripes = |first: Part, second: Part| {
                let size = |part| {
                    let own = elements.iter().find(|element| element.part == part);
                    own.map_or(1, |element| element.size)
                };
                (size(first), size(second))
            };
            // Where the part of the table that the cell is in begins and ends.
            let area = match element.part {
                Part::Whole => Some(((top, left), (bottom, right))),
                Part::Header => header.then_some(((top, left), (first_data - 1, right))),
                Part::Total => total.then_some(((end_data, left), (bottom, right))),
                Part::FirstHeader | Part::LastHeader | Part::FirstTotal | Part::LastTotal => {
                    let place = match element.part {
                        Part::FirstHeader => header && self.first_column && column == left,
                        Part::LastHeader => header && self.last_column && column == right,
                        Part::FirstTotal => total && self.first_column && column == left,
                        _ => total && self.last_column && column == right,
                    };
                    place.then_some(((row, column), (row, column)))
                }
                Part::FirstColumn => {
                    (self.first_column && column == left).then_some(((top, left), (bottom, left)))
                }
                Part::LastColumn => {
                    (self.last_column && column == right).then_some(((top, right), (bottom, right)))
                }
                Part::FirstRowStripe | Part::SecondRowStripe
                    if self.row_stripes && !header && !total =>
                {
                    let hidden = |row| self.hidden.partition_point(|hidden| *hidden < row);
                    let index = row - first_data - (hidden(row) - hidden(first_data));
                    let sizes = stripes(Part::FirstRowStripe, Part::SecondRowStripe);
                    stripe(index, sizes, element.part == Part::FirstRowStripe).map(|(at, size)| {
                        let start = row - at;
                        ((start, left), ((start + size).min(end_data) - 1, right))
                    })
                }
                Part::FirstColumnStripe | Part::SecondColumnStripe
                    if self.column_stripes && !header && !total =>
                {
                    let sizes = stripes(Part::FirstColumnStripe, Part::SecondColumnStripe);
                    let first = element.part == Part::FirstColumnStripe;
                    stripe(column - left, sizes, first).map(|(at, size)| {
                        let start = column - at;
                        (
                            (first_data, start),
                            (end_data - 1, (start + size - 1).min(right)),
                        )
                    })
                }
                _ => None,
            };
            if let Some(((top, left), (bottom, right))) = area {
                let edges = [column == left, column == right, row == top, row == bottom];
                look.add(&element.look, edges);
            }
        }
        Some(look)
    }
}

/// Where in its stripe, and in how long a one, a row or column is, if that is
/// a first or a second one as asked.
fn stripe(index: usize, (first, second): (usize, usize), is_first: bool) -> Option<(usize, usize)> {
    let at = index % (first + second);
    match is_first {
        true => (at < first).then_some((at, first)),
        false => (at >= first).then(|| (at - first, second)),
    }
}

impl Look {
    /// Adds what another part says where this one says nothing. `edges` tell
    /// whether the cell is at the left, right, top and bottom of that part.
    fn add(&mut self, other: &Self, edges: [bool; 4]) {
        let fill = |mine: &mut Option<String>, theirs: &Option<String>| {
            if mine.is_none() {
                mine.clone_from(theirs);
            }
        };
        fill(&mut self.text, &other.text);
        fill(&mut self.fill, &other.fill);
        self.bold = self.bold.or(other.bold);
        self.italic = self.italic.or(other.italic);
        self.underline = self.underline.or(other.underline);
        self.strike = self.strike.or(other.strike);
        if let Some(border) = &other.border {
            self.border
                .get_or_insert_default()
                .add(&border.of_cell(edges));
        }
    }
}

fn number(start: &BytesStart<'_>, name: &[u8]) -> Option<usize> {
    attribute(start, name)?.trim().parse().ok()
}

fn each_element(
    xml: &[u8],
    max_events: usize,
    mut read: impl FnMut(&BytesStart<'_>),
) -> Result<()> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    for _ in 0..max_events {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start) => read(&start),
            Event::Eof => return Ok(()),
            _ => {}
        }
        buffer.clear();
    }
    Err(Error::LimitExceeded(
        "XLSX table event limit exceeded".into(),
    ))
}
