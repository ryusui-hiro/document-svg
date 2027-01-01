//! The notes at the foot of a page. From Word 2013 on they stand in as many
//! columns as the section has, each as high as the others, and the columns of
//! the text all end above them. Up to Word 2010, each column has its own.

use std::collections::{BTreeMap, HashMap};

use super::super::Settings;
use super::super::model::{DocumentModel, NoteNumbers, NoteRestart};
use super::super::styles::format_list_number;
use super::{Buffer, Layout, Mark, NOTE_GOES_ON, NoteReference, past_columns};
use crate::error::Result;

/// The number of each note, and the section that refers to it.
pub(super) type NoteCounts = HashMap<NoteReference, (usize, usize)>;

/// Whether the footnotes of some section are counted anew on each page.
pub(super) fn count_by_page(document: &DocumentModel, settings: &Settings) -> bool {
    let by_page = |numbers: &NoteNumbers| numbers.restart == Some(NoteRestart::Page);
    by_page(&settings.note_numbers[0])
        || document
            .section_ranges
            .iter()
            .any(|section| by_page(&section.setup.note_numbers[0]))
}

/// The left edges and the widths of the columns that notes stand in.
pub(super) type NoteColumns = Vec<(f64, f64)>;

/// A note at the foot of a page, or a part of one.
pub(super) struct FootNote {
    pub(super) note: NoteReference,
    pub(super) buffer: Buffer,
    pub(super) columns: NoteColumns,
    /// It started on a page before.
    pub(super) goes_on: bool,
}

/// About as much as the lines of a note leave empty at the end of a column.
const LOOSE_END: f64 = 12.0;

/// How often a document is laid out to find the room for its notes.
pub(super) const MOST_TRIES: usize = 30;

/// How high notes stand in columns of one height.
fn height_in<'a>(buffers: impl Iterator<Item = &'a Buffer>, columns: usize) -> f64 {
    if columns < 2 {
        return buffers.map(|buffer| buffer.height).sum();
    }
    let (marks, height) = joined_marks(buffers);
    balanced(&marks, height, columns)
}

/// The pieces of some notes below one another, and how high they all are.
fn joined_marks<'a>(buffers: impl Iterator<Item = &'a Buffer>) -> (Vec<Mark>, f64) {
    let (mut marks, mut height) = (Vec::new(), 0.0);
    for buffer in buffers {
        marks.extend(buffer.marks.iter().map(|mark| Mark {
            top: mark.top + height,
            bottom: mark.bottom + height,
            ..*mark
        }));
        height += buffer.height;
    }
    (marks, height)
}

#[allow(clippy::cast_precision_loss)]
fn balanced(marks: &[Mark], height: f64, columns: usize) -> f64 {
    let (mut low, mut high) = (height / columns as f64, height);
    for _ in 0..24 {
        let middle = f64::midpoint(low, high);
        if past_columns(marks, columns, middle, (0.0, false)).is_none() {
            high = middle;
        } else {
            low = middle;
        }
    }
    high
}

impl Layout<'_> {
    /// What is said about the numbers of a kind of note here.
    fn numbers_of(&self, kind: char) -> Option<(NoteRestart, Option<usize>, &str)> {
        let (at, usual) = match kind {
            'F' => (0, "decimal"),
            'E' => (1, "lowerRoman"),
            _ => return None,
        };
        let all = &self.settings.note_numbers[at];
        let own = &self.physical.note_numbers[at];
        let format = own.format.as_ref().or(all.format.as_ref());
        Some((
            own.restart.or(all.restart).unwrap_or_default(),
            own.start.or(all.start),
            // Word has no bullets there.
            match format.map_or(usual, String::as_str) {
                "bullet" | "" => "decimal",
                format => format,
            },
        ))
    }

    /// The number of a note where the text refers to it, and in front of it.
    pub(super) fn note_label(&mut self, note: &NoteReference) -> String {
        let (restart, start, format) =
            self.numbers_of(note.kind)
                .unwrap_or((NoteRestart::Never, None, "decimal"));
        let format = format.to_owned();
        let section = self.page_sections.last().copied().unwrap_or(0);
        let count = self
            .note_numbers
            .iter()
            .filter(|(known, (_, other))| {
                known.kind == note.kind && (restart != NoteRestart::Section || *other == section)
            })
            .count();
        let number = self
            .note_numbers
            .entry(note.clone())
            .or_insert((count + start.unwrap_or(1), section))
            .0;
        let number = match self.totals.numbers.get(note) {
            Some(number) if restart == NoteRestart::Page => *number,
            _ => number,
        };
        format_list_number(number, &format)
    }

    /// What the document has Word say below a part of a note that goes on on
    /// the next page.
    pub(super) fn continuation_notice(&mut self) -> Option<Buffer> {
        if !self.settings.own_separators.0 || !self.notes.footnotes.contains_key(NOTE_GOES_ON) {
            return None;
        }
        let notice = NoteReference {
            kind: 'F',
            id: NOTE_GOES_ON.into(),
        };
        let buffer = self.note_buffer(&notice).ok().flatten()?;
        (!buffer.nodes.is_empty()).then_some(buffer)
    }

    /// Splits a note as [`Buffer::split`] does, with the notice that it goes on
    /// below its first part.
    pub(super) fn split_note(
        &mut self,
        buffer: Buffer,
        room: f64,
    ) -> (Option<Buffer>, Option<Buffer>) {
        let Some(notice) = self.continuation_notice() else {
            return buffer.split(room);
        };
        let (mut first, rest) = buffer.split(room - notice.height);
        if let (Some(first), Some(_)) = (&mut first, &rest) {
            first.append(notice);
        }
        (first, rest)
    }

    /// Counts a note that the text on this page refers to, where each page
    /// starts anew.
    pub(super) fn number_on_page(&mut self, note: &NoteReference) {
        if note.kind != 'F'
            || self
                .numbers_of('F')
                .is_none_or(|(restart, ..)| restart != NoteRestart::Page)
        {
            return;
        }
        let number = self
            .page_notes
            .iter()
            .filter(|known| !known.goes_on)
            .count()
            + 1;
        self.counts.numbers.insert(note.clone(), number);
    }

    /// The columns of the notes that the text here refers to.
    pub(super) fn note_columns(&self) -> NoteColumns {
        let all = (self.setup.margin_left, self.setup.text_width());
        let count = self.physical.note_columns;
        if count > 0 && count != self.columns.len() && !self.physical.vertical() {
            let space = self.physical.columns.space;
            #[allow(clippy::cast_precision_loss)]
            let step = (all.1 + space) / count as f64;
            #[allow(clippy::cast_precision_loss)]
            return (0..count)
                .map(|column| (all.0 + step * column as f64, (step - space).max(12.0)))
                .collect();
        }
        if self.columns.len() > 1 && self.settings.compatibility_mode >= 15 {
            return self.columns.clone();
        }
        vec![self.columns.get(self.column).copied().unwrap_or(all)]
    }

    /// Whether notes in `columns` stand below the column of the text here.
    fn stand_below(&self, columns: &NoteColumns) -> bool {
        let (left, right) = (self.region.left, self.region.left + self.region.width);
        columns
            .iter()
            .any(|(from, width)| *from < right - 0.5 && from + width > left + 0.5)
    }

    /// How much room the notes of the page take at the foot of this column
    /// together with some `more`.
    pub(super) fn foot(&self, more: &[Buffer]) -> f64 {
        let own = self.note_columns();
        let mut notes = self
            .page_notes
            .iter()
            .filter(|note| self.stand_below(&note.columns))
            .map(|note| (&note.columns, &note.buffer))
            .chain(more.iter().map(|buffer| (&own, buffer)))
            .peekable();
        let known = self.totals.feet.get(&self.page.number);
        let known = known.filter(|_| own.len() > 1).copied().unwrap_or(0.0);
        if notes.peek().is_none() {
            return known;
        }
        let mut height = self.separator_room(false).0;
        while let Some((columns, first)) = notes.next() {
            let mut group = vec![first];
            while let Some((_, buffer)) = notes.next_if(|(other, _)| *other == columns) {
                group.push(buffer);
            }
            height += height_in(group.into_iter(), columns.len());
        }
        height.max(known)
    }

    /// How much of the last note that lines refer to, of those in
    /// `references`, has room where the foot of the page may grow by `left`.
    /// The notes of all of them would need `all` more.
    pub(super) fn room_for_last(
        &mut self,
        references: &[NoteReference],
        (all, left): (f64, f64),
        last: &Buffer,
    ) -> Result<f64> {
        let columns = self.note_columns();
        if columns.len() < 2 {
            return Ok(left - (all - last.height));
        }
        let mut others = self
            .page_notes
            .iter()
            .map(|note| note.buffer.height)
            .sum::<f64>();
        for note in references {
            if !self.page_notes.iter().any(|known| known.note == *note)
                && let Some(buffer) = self.note_buffer(note)?
            {
                others += buffer.height;
            }
        }
        others -= last.height;
        let height = self.foot(&[]) + left - self.separator_room(false).0;
        Ok(filled(height, columns.len()) - others)
    }

    /// Tells where the text of a page goes on below the top of its notes,
    /// because what refers to them stands in a later column.
    pub(super) fn tell_crowded_foot(&mut self) {
        if self.page_notes.iter().all(|note| note.columns.len() < 2) {
            return;
        }
        let foot = self.foot(&[]);
        let page = self.page.number;
        let known = self.totals.feet.get(&page).copied().unwrap_or(0.0);
        if foot > known + 0.05 && self.deepest.max(self.y) > self.body.1 - foot + 0.05 {
            self.counts.crowded.push((page, foot));
        }
    }

    pub(super) fn add_page_notes(&mut self) {
        let (room, rule) = self.separator_room(false);
        let mut notes = std::mem::take(&mut self.page_notes);
        // From the last ones up: what stands there, and how high it reaches.
        let mut tops = Vec::<(f64, f64, f64)>::new();
        while let Some(last) = notes.pop() {
            let columns = last.columns;
            let mut group = vec![last.buffer];
            while notes.last().is_some_and(|note| note.columns == columns) {
                group.extend(notes.pop().map(|note| note.buffer));
            }
            group.reverse();
            let (Some(first), Some(end)) = (columns.first(), columns.last()) else {
                continue;
            };
            let (from, to) = (first.0, end.0 + end.1);
            let height = height_in(group.iter(), columns.len());
            let foot = tops
                .iter()
                .filter(|(left, right, _)| *left < to - 0.5 && *right > from + 0.5)
                .map(|(_, _, top)| *top)
                .fold(self.body.1, f64::min);
            let top = (foot - height).max(self.body.0);
            tops.push((from, to, top));
            let below = |notes: &[FootNote]| {
                notes.iter().any(|note| {
                    note.columns
                        .iter()
                        .any(|(left, width)| *left < to - 0.5 && left + width > from + 0.5)
                })
            };
            // In vertical text, they go on below a table.
            let down = if self.physical.vertical() {
                self.tables_between(top - room, self.body.1)
                    .fold(from, f64::max)
                    - from
            } else {
                0.0
            };
            if !below(&notes) {
                self.note_separator(from + down, first.1, top - room + rule);
            }
            self.place_notes(group, &columns, (down, top, height));
        }
    }

    /// Puts notes into `columns` that start at `top`.
    fn place_notes(
        &mut self,
        notes: Vec<Buffer>,
        columns: &NoteColumns,
        (down, top, height): (f64, f64, f64),
    ) {
        let mut column = 0;
        let mut y = top;
        let bottom = top + height;
        for buffer in notes {
            let mut rest = Some(buffer);
            while let Some(buffer) = rest.take() {
                let left = columns[column].0 + down;
                if column + 1 == columns.len() {
                    let height = buffer.height;
                    self.place(buffer, left, y);
                    y += height;
                    break;
                }
                let (first, more) = buffer.split(bottom - y);
                if let Some(first) = first {
                    let height = first.height;
                    self.place(first, left, y);
                    y += height;
                }
                if more.is_some() {
                    column += 1;
                    y = top;
                }
                rest = more;
            }
        }
    }
}

/// How high a note may be to fill `columns` columns of one height.
#[allow(clippy::cast_precision_loss)]
pub(super) fn filled(height: f64, columns: usize) -> f64 {
    height * columns as f64 - LOOSE_END * (columns as f64 - 1.0)
}

/// Takes over the room that the notes of a page were found to need. What
/// comes after the first such page is not settled yet.
pub(super) fn learn(known: &mut BTreeMap<usize, f64>, crowded: &[(usize, f64)]) {
    if let Some((first, _)) = crowded.first() {
        known.retain(|page, _| page <= first);
    }
    for (page, foot) in crowded {
        let room = known.entry(*page).or_default();
        *room = room.max(*foot);
    }
}
