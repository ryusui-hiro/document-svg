//! Lays out the tables of a Word document.

mod upright;

use std::collections::HashMap;

use super::layout::{
    Buffer, Counters, Kind, Layout, NARROWEST_GAP, Region, bound_effects, rectangle,
};
use super::model::{
    Anchor, Block, BorderLine, CellAlign, Table, TableBorders, TableCell, TableRow, TextFlow,
    VerticalMerge, Wrap,
};
use super::styles::Shading;
use crate::error::Result;
use crate::ir::{IDENTITY, Node, Paint, SourceMeta, Stroke, TextAnchor};

/// The margins at the left and right of a cell where nothing in the file, not
/// even the style of all tables, names any.
const CELL_MARGIN: f64 = 0.5;
/// The least height of a row.
const LEAST_ROW: f64 = 1.5;
/// Text that runs up or down a cell may be this much longer than the cell is
/// high before it wraps.
const TURNED_SLACK: f64 = 0.6;

/// Where a cell stands, and what goes into it.
#[derive(Clone)]
struct Place<'t> {
    cell: &'t TableCell,
    column: usize,
    span: usize,
    /// From the left edge of the table.
    left: f64,
    width: f64,
    /// How many rows the cell covers, or 0 for a cell merged into the one
    /// above it.
    rows: usize,
    /// The row below goes on with this cell.
    goes_on: bool,
    flow: TextFlow,
    /// Top, left, bottom, right.
    margins: [f64; 4],
    /// Top, right, bottom, left.
    edges: [Option<BorderLine>; 4],
    fill: Option<Shading>,
    /// What `<w:tblCellSpacing>` leaves around the cell: top, left, bottom,
    /// right. The margins and the lines at its sides stand inside.
    gaps: Option<[f64; 4]>,
    text: Buffer,
    /// What was counted before the text of a cell with a table in it, which
    /// is laid out once more where a page ends in the cell.
    counted: Option<Counters>,
}

impl Place<'_> {
    /// The room that the margins leave across the lines of the text.
    fn inner_width(&self) -> f64 {
        (self.width - self.margins[1] - self.margins[3]).max(6.0)
    }

    /// How much room the first piece of `text` takes in the cell, over a line
    /// that stands under the row.
    fn first_part(&self, text: &Buffer, line: f64) -> f64 {
        text.first_room(self.margins[2] + line) + self.padding() + line
    }

    fn padding(&self) -> f64 {
        self.margins[0] + self.margins[2]
    }

    fn turned(&self) -> bool {
        self.flow.turned()
    }

    /// The height of the cell with its text.
    fn natural_height(&self) -> f64 {
        self.text.height + self.padding()
    }
}

#[derive(Clone)]
struct Row<'t> {
    row: &'t TableRow,
    /// The lines of the table.
    outline: &'t TableBorders,
    cells: Vec<Place<'t>>,
    height: f64,
    /// Whether the table stands at a place of its own.
    floating: bool,
}

impl Row<'_> {
    /// How thick the line under the row is.
    fn line_under(&self) -> f64 {
        self.cells
            .iter()
            .filter_map(|cell| cell.edges[2].as_ref())
            .map(BorderLine::extent)
            .fold(0.0, f64::max)
    }

    /// How tall the row is without the end of a block that is merged over it.
    fn own_height(&self) -> f64 {
        self.cells
            .iter()
            .filter(|cell| cell.rows == 1)
            .map(Place::natural_height)
            .fold(self.least_height(), f64::max)
    }

    /// Whether a part of the row stands in `room` at the foot of a page.
    fn starts_in(&self, room: f64, floating: bool) -> bool {
        !self.is_exact()
            && (!self.row.whole || (floating && self.own_height() <= room))
            && room > LEAST_ROW
            && room + 0.05 >= self.least_height()
            && self.cells.iter().all(|cell| {
                !cell.turned()
                    && (cell.rows == 0
                        || cell.text.has_no_pieces()
                        || cell.first_part(&cell.text, self.line_under()) <= room)
            })
    }

    /// The least that a page has to have room for to hold a part of the row,
    /// where that may be split.
    fn least_part(&self, texts: &[Buffer]) -> Option<f64> {
        let splits = !self.is_exact() && !self.row.whole;
        let texts = self.cells.iter().zip(texts);
        splits.then(|| {
            texts
                .filter(|(cell, text)| cell.rows > 0 && !text.has_no_pieces())
                .map(|(cell, text)| cell.first_part(text, self.line_under()))
                .fold(self.least_height(), f64::max)
        })
    }

    fn is_exact(&self) -> bool {
        matches!(self.row.height, Some((_, true)))
    }

    /// How tall the row asks to be at least. The line over the row and the
    /// margins of its cells come on top of the height.
    fn least_height(&self) -> f64 {
        self.row.height.map_or(0.0, |(height, _)| {
            height + self.cells.iter().map(Place::padding).fold(0.0, f64::max)
        })
    }

    /// Makes room for the line under a repeated header row, where that is
    /// wider than the one this row has over it. Returns how much it takes.
    fn stand_under(&mut self, header: &Self) -> f64 {
        let mut taken = 0.0f64;
        for cell in &mut self.cells {
            let line = header
                .cells
                .iter()
                .filter(|above| {
                    above.column < cell.column + cell.span
                        && cell.column < above.column + above.span
                })
                .filter_map(|above| above.edges[2].clone())
                .max_by(|one, other| one.extent().total_cmp(&other.extent()));
            let extent = |line: &Option<BorderLine>| line.as_ref().map_or(0.0, BorderLine::extent);
            let more = extent(&line) - extent(&cell.edges[0]);
            if more > 0.0 {
                cell.margins[0] += more;
                cell.edges[0] = line;
                taken = taken.max(more);
            }
        }
        if self.is_exact() {
            return 0.0;
        }
        self.height += taken;
        taken
    }
}

/// The text of a merged cell that goes on on the next page.
type Carried = HashMap<usize, Buffer>;

impl Layout<'_> {
    pub(super) fn table(&mut self, table: &Table) -> Result<()> {
        if self.holds_tables_upright() {
            return self.upright_table(table);
        }
        let widths = self.column_widths(table, self.region.width);
        if widths.is_empty() {
            return Ok(());
        }
        if let Some(anchor) = &table.anchor
            && !self.physical.vertical()
            // In a cell, only a table that hangs on the text floats.
            && !(matches!(self.region.kind, Kind::Cell { .. })
                && matches!(anchor.vertical.relative.as_str(), "page" | "margin"))
            && self.floating_table(table, anchor, &widths)?
        {
            return Ok(());
        }
        // What goes past the cell shows only where the table opens it.
        let width = widths.iter().sum::<f64>();
        if matches!(self.region.kind, Kind::Cell { .. })
            && self.past_cell(self.region.left, width)
            && self.y > 0.01
        {
            return self.cut_at_cell(|layout| layout.table_rows(table, &widths, None));
        }
        self.table_rows(table, &widths, None)
    }

    /// `<w:tblpPr>`: a table at a place of its own, with the text beside it.
    /// Returns whether it fits there; a longer one goes into the text.
    fn floating_table(&mut self, table: &Table, anchor: &Anchor, widths: &[f64]) -> Result<bool> {
        let width = widths.iter().sum::<f64>();
        let counters = self.save_counters();
        let region = Region {
            left: 0.0,
            breaks: false,
            ..self.region.clone()
        };
        let buffer = self.capture(region, |layout| layout.table_rows(table, widths, Some(0.0)))?;
        let height = buffer.height;
        let setup = self.setup.clone();
        let (mut x, mut y) = self.float_place(anchor, (width, height), [0.0; 4], &setup, self.y);
        if self.reaches_out(table) && !table.framed && anchor.horizontal.align.is_none() {
            x -= edge_margins(table)[0];
        }
        if anchor.horizontal.align.is_none() {
            x += self.line_shift(table);
        }
        if matches!(self.region.kind, Kind::Cell { .. }) && width > self.region.width + 0.01 {
            // One that is wider than the cell starts at its edge.
            x = self.region.left - self.cell_margin;
        }
        if table.apart {
            let down = self.below_tables([x, y, x + width, y + height]);
            if down > 0.0 {
                y += down;
                if self.settings.compatibility_mode >= 15 {
                    x += anchor.distance[1];
                }
            }
        }
        let hangs = !matches!(anchor.vertical.relative.as_str(), "page" | "margin");
        if hangs && self.region.breaks && y + height > self.bottom() {
            // Where its first rows fit, it goes on over the pages like a table
            // in the text.
            // One that stands higher than its place goes to the next page
            // whole, and is as much higher there.
            let higher = anchor.vertical.offset < 0.0 && height <= self.page_room();
            let wide = !higher && width > self.region.width - NARROWEST_GAP;
            let mark = self.save_counters();
            let top = self.y + anchor.vertical.offset.max(0.0);
            let starts = wide
                || !higher && {
                    let rows = self.lay_out_rows(table, widths)?;
                    top + kept_height(&rows) <= self.bottom()
                };
            self.restore_counters(mark);
            if starts {
                self.restore_counters(counters);
                self.y = top;
                let left = x - self.region.left;
                self.table_rows(table, widths, Some(left))?;
                self.y += anchor.distance[2];
                if !wide {
                    // The text goes on at the top of the last page, beside
                    // the rest of the table.
                    let top = self.column_top;
                    let [_, left, _, right] = anchor.distance;
                    self.exclude_table([x - left, top, x + width + right, self.y]);
                    self.keeps_away(left, right);
                    self.y = top;
                }
                return Ok(true);
            }
            if self.at_page_top() || height > self.page_room() {
                self.restore_counters(counters);
                return Ok(false);
            }
            self.next_column()?;
            y = self.y + anchor.vertical.offset;
        }
        self.place(buffer, x, y);
        self.note_use();
        let [top, left, bottom, right] = anchor.distance;
        let (from, to) = if anchor.wrap == Wrap::TopAndBottom {
            let (from, room) = (self.region.left, self.region.width);
            (from.min(x), (from + room).max(x + width))
        } else {
            (x - left, x + width + right)
        };
        self.exclude_table([from, y - top, to, y + height + bottom]);
        if anchor.wrap != Wrap::TopAndBottom {
            self.keeps_away(left, right);
        }
        self.tell_text_before(
            &anchor.vertical,
            std::ptr::from_ref(&anchor.vertical) as usize,
        );
        Ok(true)
    }

    /// Whether tables reach out of the margins by those of their cells, as up
    /// to Word 2010, though not out of a cell. One in the text does so where
    /// it or its style names an indent, be it none.
    pub(super) fn reaches_out(&self, table: &Table) -> bool {
        (table.indent.is_some() || table.anchor.is_some())
            && self.settings.compatibility_mode < 15
            && !matches!(self.region.kind, Kind::Cell { .. })
    }

    /// From Word 2013 on, the line at the left edge of a table stands inside
    /// of the margin: half of it moves the table to the right.
    pub(super) fn line_shift(&self, table: &Table) -> f64 {
        if self.settings.compatibility_mode < 15 {
            return 0.0;
        }
        let first = table.rows.first().and_then(|row| row.cells.first());
        (first.and_then(|cell| cell.borders.left.as_ref()))
            .or(table.borders.left.as_ref())
            .and_then(Option::as_ref)
            .map_or(0.0, |line| line.extent() / 2.0)
    }

    /// The height that a table needs on a page for the text above to stay
    /// with it.
    pub(super) fn table_start(&mut self, table: &Table) -> Result<f64> {
        let count = table
            .rows
            .iter()
            .take_while(|row| row.stays_with_next())
            .count();
        let head = Table {
            rows: table.rows.iter().take(count + 1).cloned().collect(),
            ..table.clone()
        };
        if self.holds_tables_upright() {
            let room = self.physical.text_width();
            let widths = self.on_the_sheet(|layout| layout.column_widths(table, room));
            return Ok(widths.iter().sum());
        }
        let widths = self.column_widths(table, self.region.width);
        let counters = self.save_counters();
        let rows = self.lay_out_rows(&head, &widths)?;
        let height = kept_height(&rows);
        self.restore_counters(counters);
        Ok(height)
    }

    /// Lays out the rows of a table from where the text is, `left` from the
    /// left edge of its room.
    fn table_rows(&mut self, table: &Table, widths: &[f64], left: Option<f64>) -> Result<()> {
        let total = widths.iter().sum::<f64>();
        let left = left.unwrap_or_else(|| {
            let free = self.region.width - total;
            // Up to Word 2010, the text of the first column stands at the
            // margin and its border outside of it.
            let outside = if self.reaches_out(table) {
                edge_margins(table)[0]
            } else {
                0.0
            };
            if table.right_to_left {
                // Left and right change places.
                return match table.alignment {
                    Some(TextAnchor::Middle) => free / 2.0,
                    Some(TextAnchor::End) => 0.0,
                    _ => free - table.indent.unwrap_or(0.0) + outside,
                };
            }
            match table.alignment {
                Some(TextAnchor::Middle) => free / 2.0,
                Some(TextAnchor::End) => free,
                _ => table.indent.unwrap_or(0.0) - outside + self.line_shift(table),
            }
        });
        let mut rows = self.lay_out_rows(table, widths)?;
        // `<w:tblHeader>` on the table's leading rows repeats them at the top
        // of every page the table continues on. Word repeats only the unbroken
        // run of flagged rows that starts the table; a flagged row after an
        // unflagged one is an ordinary row.
        let header_rows = table.rows.iter().take_while(|row| row.header).count();
        let header_rows = if header_rows == rows.len() {
            0
        } else {
            header_rows
        };
        let mut headers = if self.region.breaks {
            rows[..header_rows].to_vec()
        } else {
            Vec::new()
        };
        for header in &mut headers {
            for place in &mut header.cells {
                place.text.forget_notes();
            }
        }
        if table.anchor.is_none()
            && (self.region.breaks || matches!(self.region.kind, Kind::Story { .. }))
            && let Some(first) = rows.first()
        {
            let from = self.region.left + left;
            self.y = self.clear_of([from, self.y, from + total, self.y + first.height]);
        }
        let mut carried = Carried::new();
        // Where pages end in a table in a cell.
        let mut ends = self.region.cuts.clone();
        for index in 0..rows.len() {
            let mut cuts = vec![Vec::new(); rows[index].cells.len()];
            let mut texts = rows[index]
                .cells
                .iter_mut()
                .map(|place| std::mem::take(&mut place.text))
                .collect::<Vec<_>>();
            let mut height = rows[index].height;
            let mut moved = false;
            // "Keep with next" on a row holds it whole, on the page of the
            // rows after it.
            let kept = if rows[index].row.stays_with_next() {
                kept_height(&rows[index..])
            } else {
                0.0
            };
            let mut pushed = self.region.breaks
                && !self.at_page_top()
                && kept <= self.page_room()
                && self.y + kept > self.bottom() + 0.01;
            loop {
                let mut notes = 0.0;
                if self.region.breaks {
                    for text in &texts {
                        notes += self.notes_room(text)?;
                    }
                }
                ends.retain(|end| *end > self.y);
                let end = ends.first().copied();
                let room = end.unwrap_or(self.bottom()) - self.y - notes;
                let place = &rows[index];
                if height + place.line_under() <= room + 0.01 && !pushed {
                    break;
                }
                // Word splits a row between its lines unless it is told not
                // to, and then only where every cell has a line above.
                let splits = !pushed
                    && !place.is_exact()
                    && (!place.row.whole
                        || height > self.page_room()
                        // Beside a merged block that is cut, a row of a
                        // floating table stays where it fits by itself.
                        || (table.anchor.is_some()
                            && !carried.is_empty()
                            && place.own_height() <= room))
                    && place.cells.iter().all(|cell| !cell.turned());
                // The line under the part on this page stands on it too.
                let line = place.line_under();
                let fits = splits
                    && room > LEAST_ROW
                    // The height that a row asks for has to be there.
                    && (moved || self.at_page_top() || room + 0.05 >= place.least_height())
                    && place.cells.iter().zip(&texts).all(|(cell, text)| {
                        text.is_empty()
                            || cell.rows == 0
                            || cell.first_part(text, line) <= room
                    });
                if fits {
                    let mut above = Vec::with_capacity(texts.len());
                    let mut below = Vec::with_capacity(texts.len());
                    let mut rest = 0.0f64;
                    for ((cell, text), cuts) in place.cells.iter().zip(texts).zip(&mut cuts) {
                        let (first, second) = self.split_cell(
                            cell,
                            text,
                            cuts,
                            room - cell.padding() - line,
                            cell.margins[2] + line,
                        )?;
                        if let Some(second) = &second
                            && cell.rows == 1
                        {
                            rest = rest.max(second.height + cell.padding());
                        }
                        above.push(first.unwrap_or_default());
                        below.push(second.unwrap_or_default());
                    }
                    // The rest of a merged block goes on beside its last row.
                    for cell in place
                        .cells
                        .iter()
                        .filter(|cell| cell.rows == 0 && !cell.goes_on)
                    {
                        if let Some(text) = carried.get(&cell.column) {
                            rest = rest.max(text.height + cell.padding());
                        }
                    }
                    // A row that is as tall as it asks to be goes whole to
                    // the next page.
                    let moves = place.row.height.is_some()
                        && end.is_none()
                        && height <= self.page_room()
                        && !moved
                        && !self.at_page_top();
                    if rest <= 0.0 && moves {
                        texts = above;
                    } else if rest <= 0.0 {
                        // Only the room under the text is over, and the foot
                        // of the page cuts it off.
                        texts = above;
                        height = room;
                        break;
                    } else {
                        // The part on this page ends with its text, and the
                        // rest is as tall as the row asks to be again. A
                        // block merged over several rows goes to the foot.
                        let merged = place.cells.iter().any(|cell| cell.rows != 1);
                        let (part, more) = if merged && !carried.is_empty() {
                            (room, height - room)
                        } else {
                            let part = place
                                .cells
                                .iter()
                                .zip(&above)
                                .map(|(cell, text)| text.height + cell.padding())
                                .fold(0.0, f64::max);
                            let least = place.least_height();
                            (part.max(least).min(room), least)
                        };
                        let top = self.y;
                        self.draw_row(&rows, index, left, part, above, &mut carried);
                        self.y += part;
                        texts = below;
                        height = rest.max(more);
                        if end.is_some() {
                            self.mark(top);
                            ends.remove(0);
                            continue;
                        }
                    }
                } else if self.at_page_top() || moved || !self.region.breaks {
                    break;
                }
                pushed = false;
                self.next_column()?;
                self.clear_continued();
                // A picture of the header may reach into the text.
                if table.anchor.is_none() {
                    let from = self.region.left + left;
                    self.y = self.clear_of([from, self.y, from + total, self.y + LEAST_ROW]);
                }
                // Header rows taller than the page are not repeated, as in
                // Word, so they cannot push every row off its page.
                let header_height = headers.iter().map(|row| row.height).sum::<f64>();
                if index >= header_rows
                    && !headers.is_empty()
                    && self.y + header_height + LEAST_ROW * 8.0 <= self.bottom()
                {
                    for header in 0..headers.len() {
                        let texts = headers[header]
                            .cells
                            .iter()
                            .map(|place| place.text.clone())
                            .collect();
                        let height = headers[header].height;
                        self.draw_row(&headers, header, left, height, texts, &mut Carried::new());
                        self.y += height;
                    }
                    // Word 2013 leaves the row as tall as it was under the row
                    // before it.
                    if let Some(header) = headers
                        .last()
                        .filter(|_| self.settings.compatibility_mode < 15)
                    {
                        height += rows[index].stand_under(header);
                    }
                }
                moved = true;
            }
            let top = self.y;
            let least = rows[index].least_part(&texts);
            self.draw_row(&rows, index, left, height, texts, &mut carried);
            self.y += height;
            self.mark(top);
            self.needs(least);
            self.note_use();
        }
        // The text after a table starts under its bottom border.
        self.y += rows.last().map_or(0.0, |row| {
            row.cells
                .iter()
                .filter(|place| place.gaps.is_none())
                .filter_map(|place| place.edges[2].as_ref())
                .map(BorderLine::extent)
                .fold(0.0, f64::max)
        });
        Ok(())
    }

    /// Lays out the text of the cells, and from it the heights of the rows.
    fn lay_out_rows<'t>(&mut self, table: &'t Table, widths: &[f64]) -> Result<Vec<Row<'t>>> {
        let vertical_section = self.physical.vertical() && self.region.kind.story().is_none();
        if vertical_section
            && let Some(direction) = table
                .rows
                .iter()
                .flat_map(|row| &row.cells)
                .filter_map(|cell| cell.direction)
                .find(|direction| !matches!(direction, TextFlow::Horizontal | TextFlow::Downward))
        {
            self.warn_once(format!(
                "DOCX table cell text direction {} in a vertical tbRl section is laid out top to bottom with the section",
                direction.value()
            ));
        }
        let mut rows = place_cells(table, widths, vertical_section);
        for row in &mut rows {
            // The text of all cells stands between the widest of their top
            // margins and the widest of their bottom ones.
            // Cells that stand apart have their own bottom one.
            let sides: &[usize] = if table.spacing.is_some() {
                &[0]
            } else {
                &[0, 2]
            };
            for &side in sides {
                let widest = row
                    .cells
                    .iter()
                    .map(|place| place.margins[side])
                    .fold(0.0, f64::max);
                for place in &mut row.cells {
                    place.margins[side] = widest;
                }
            }
        }
        let kind = self.cell_kind();
        let longest = self.longest_column();
        let mut lengths = vec![Vec::new(); rows.len()];
        let heights = rows
            .iter()
            .map(|row| row.row.height.is_some())
            .collect::<Vec<_>>();
        for (index, row) in rows.iter_mut().enumerate() {
            for place in &mut row.cells {
                let mut length = 0.0f64;
                let given = heights[index..]
                    .iter()
                    .take(place.rows.max(1))
                    .all(|given| *given);
                if place.rows > 0 && place.turned() && given {
                    // Rows with a height of their own do not grow for lines
                    // that run up or down: the text wraps in that height.
                } else if place.rows > 0 && place.turned() {
                    // A vertical cell is as tall as its longest paragraph set
                    // in one column, up to the height of the page.
                    for block in &place.cell.blocks {
                        if let Block::Paragraph(paragraph) = block {
                            length = length.max(self.natural_width(paragraph));
                        }
                    }
                    length = length.min(longest) + place.margins[0] + place.margins[2] + 0.5;
                } else if place.rows > 0 {
                    let nested = |block: &Block| matches!(block, Block::Table(_));
                    place.counted =
                        (place.cell.blocks.iter().any(nested)).then(|| self.save_counters());
                    place.text = self.cell_text(place, kind.clone(), place.inner_width(), &[])?;
                    length = place.natural_height();
                }
                lengths[index].push(length);
            }
        }
        for (row, lengths) in rows.iter_mut().zip(&lengths) {
            let content = row
                .cells
                .iter()
                .zip(lengths)
                .filter(|(place, _)| place.rows == 1)
                .map(|(_, length)| *length)
                .fold(LEAST_ROW, f64::max);
            row.height = match row.row.height {
                // The bottom margin comes on top of an exact height too, though
                // the top one does not.
                Some((height, true)) if table.spacing.is_none() => {
                    let margins = row.cells.iter().map(|place| place.margins[2]);
                    height + margins.fold(0.0, f64::max)
                }
                Some((height, true)) => height,
                _ => content.max(row.least_height()),
            };
        }
        // Word grows a merged block's last row to fit its text, unless that
        // row's height is exact.
        for index in 0..rows.len() {
            for (cell, length) in lengths[index].iter().enumerate() {
                let covered = rows[index].cells[cell].rows;
                if covered < 2 {
                    continue;
                }
                let last = (index + covered - 1).min(rows.len() - 1);
                let have = rows[index..=last].iter().map(|row| row.height).sum::<f64>();
                if *length > have && !rows[last].is_exact() {
                    rows[last].height += *length - have;
                }
            }
        }
        // A vertical cell's lines are as long as the cell is tall.
        for index in 0..rows.len() {
            for cell in 0..rows[index].cells.len() {
                let place = &rows[index].cells[cell];
                if place.rows == 0 || !place.turned() {
                    continue;
                }
                let last = (index + place.rows).min(rows.len());
                let height = rows[index..last].iter().map(|row| row.height).sum::<f64>();
                let along = (height - place.margins[0] - place.margins[2]).max(6.0);
                let place = place.clone();
                rows[index].cells[cell].text = self.cell_text(&place, kind.clone(), along, &[])?;
            }
        }
        Ok(rows)
    }

    /// Splits the `text` of a cell off at a page end `height` below its top, as
    /// [`Buffer::split_above`] does. A row of a table in the cell splits too:
    /// `cuts` tells where other pages ended in the cell before.
    fn split_cell(
        &mut self,
        place: &Place<'_>,
        text: Buffer,
        cuts: &mut Vec<f64>,
        height: f64,
        margin: f64,
    ) -> Result<(Option<Buffer>, Option<Buffer>)> {
        let Some(counted) = &place.counted else {
            return Ok(text.split_above(height, margin));
        };
        cuts.push(text.offset + height);
        let now = self.save_counters();
        self.restore_counters(counted.clone());
        let kind = self.cell_kind();
        let mut again = self.cell_text(place, kind, place.inner_width(), cuts)?;
        self.restore_counters(now);
        for cut in &cuts[..cuts.len() - 1] {
            let above = cut - again.offset;
            let (_, Some(rest)) = again.split_above(above, margin) else {
                return Ok(text.split_above(height, margin));
            };
            again = rest;
        }
        Ok(again.split_above(height, margin))
    }

    fn cell_kind(&self) -> Kind {
        Kind::Cell {
            story: self.region.kind.story().map(|story| story == "footer"),
        }
    }

    /// Lays out what a cell holds, with lines `along` long.
    fn cell_text(
        &mut self,
        place: &Place<'_>,
        kind: Kind,
        along: f64,
        cuts: &[f64],
    ) -> Result<Buffer> {
        let region = Region {
            left: 0.0,
            width: along,
            kind,
            breaks: false,
            cuts: cuts.to_vec(),
            downward: match place.flow {
                TextFlow::Horizontal => self.region.downward,
                flow => matches!(flow, TextFlow::Downward | TextFlow::DownwardLeftToRight),
            },
            slack: match place.flow {
                TextFlow::Horizontal => 0.0,
                _ => TURNED_SLACK,
            },
        };
        let ground = place
            .fill
            .as_ref()
            .map(|fill| fill.color.clone())
            .or_else(|| self.ground.clone());
        let ground = std::mem::replace(&mut self.ground, ground);
        let fitted;
        let blocks = if place.cell.fitted {
            fitted = self.fitted_blocks(&place.cell.blocks, along);
            &fitted
        } else {
            &place.cell.blocks
        };
        let margin = std::mem::replace(&mut self.cell_margin, place.margins[1]);
        let buffer = self.capture(region, |layout| layout.blocks(blocks));
        self.cell_margin = margin;
        self.ground = ground;
        buffer
    }

    /// `<w:tcFitText>`: the characters are set closer or wider, so that each
    /// paragraph fills its line.
    fn fitted_blocks(&self, blocks: &[Block], width: f64) -> Vec<Block> {
        let mut blocks = blocks.to_vec();
        for block in &mut blocks {
            let Block::Paragraph(paragraph) = block else {
                continue;
            };
            let natural = self.natural_width(paragraph);
            let count = paragraph
                .runs
                .iter()
                .map(|run| run.text.chars().count())
                .sum::<usize>();
            if count == 0 {
                continue;
            }
            #[allow(clippy::cast_precision_loss)]
            let gap = (width - natural) / count as f64;
            for run in &mut paragraph.runs {
                let spacing = run.look.spacing.unwrap_or(0.0);
                run.look.spacing = Some(spacing + gap);
            }
        }
        blocks
    }

    /// Draws a row, or the part of it that is on this page, `height` tall.
    fn draw_row(
        &mut self,
        rows: &[Row<'_>],
        index: usize,
        left: f64,
        height: f64,
        texts: Vec<Buffer>,
        carried: &mut Carried,
    ) {
        let floating = rows[index].floating;
        let story = self.region.kind.story();
        let prefix = story.map_or_else(String::new, |story| format!("{story}-"));
        let row = &rows[index];
        let (x0, y) = (self.region.left + left, self.y);
        let end = row
            .cells
            .iter()
            .map(|place| place.left + place.width)
            .fold(0.0, f64::max);
        // How much of a merged block is on this page, and whether there is
        // more of it on the next.
        let bottom = self.bottom();
        let block_of = |place: &Place<'_>| {
            let mut block = height;
            if place.rows != 1 {
                let below = rows[index + 1..].iter().take_while(|row| {
                    row.cells
                        .iter()
                        .any(|cell| cell.column == place.column && cell.rows == 0)
                });
                for row in below {
                    if y + block + row.height > bottom + 0.05 {
                        let room = bottom - y - block;
                        if row.starts_in(room, floating) {
                            block += room - row.line_under();
                        }
                        return (block, true);
                    }
                    block += row.height;
                }
            }
            (block, false)
        };
        let goes_on = index.checked_sub(1).is_some_and(|above| {
            self.drawn_row
                .is_some_and(|(drawn, end)| drawn == above && (end - y).abs() < 0.01)
        });
        // Two cells share the line between them, and the row above has drawn
        // the one between the rows.
        let above = index
            .checked_sub(1)
            .filter(|above| {
                self.drawn_row
                    .is_some_and(|(drawn, end)| drawn == *above && (end - y).abs() < 0.01)
            })
            .map(|above| &rows[above]);
        let drawn_above = |place: &Place<'_>| {
            above.is_some_and(|row| {
                row.cells.iter().any(|cell| {
                    cell.edges[2].is_some()
                        && !cell.goes_on
                        && cell.left <= place.left + 0.01
                        && cell.left + cell.width >= place.left + place.width - 0.01
                })
            })
        };
        // The top cell of a merged block has painted all of it, and its text
        // stands there.
        let covered = |place: &Place<'_>| place.rows == 0 && goes_on;
        for place in &row.cells {
            let id = self.next_id();
            let source_id = format!("R{}C{}", index + 1, place.column + 1);
            let covered = covered(place);
            let tall = if covered { height } else { block_of(place).0 };
            // A fill reaches a quarter point into the next cell and row,
            // which paint over it, so anti-aliasing leaves no light seam
            // between two shaded cells.
            let over = |inside: bool| if inside { 0.25 } else { 0.0 };
            let fill = match &place.fill {
                Some(shading) if !covered => self.shade(shading),
                _ => Paint::None,
            };
            self.push(Node::Path {
                id: match story {
                    Some(_) => format!("docx-story-table-cell-{id}"),
                    None => format!("docx-table-cell-{id}"),
                },
                d: match place.gaps {
                    Some([top, left, bottom, right]) => rectangle(
                        x0 + place.left + left,
                        y + top,
                        (place.width - left - right).max(0.0),
                        (tall - top - bottom).max(0.0),
                    ),
                    None => {
                        // It starts below the line that the row above has
                        // drawn.
                        let hides = place.fill.is_some() && drawn_above(place);
                        let line = place.edges[0].as_ref().filter(|_| hides);
                        let line = line.map_or(0.0, BorderLine::extent);
                        rectangle(
                            x0 + place.left,
                            y + line,
                            place.width + over(place.left + place.width < end - 0.01),
                            tall - line + over(index + 1 < rows.len()),
                        )
                    }
                },
                fill_rule: "nonzero".into(),
                fill,
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta {
                    kind: format!("{prefix}table-cell"),
                    source_id,
                    semantic_role: if story.is_some() {
                        "repeating-story-cell"
                    } else {
                        "cell"
                    }
                    .into(),
                    ..SourceMeta::default()
                },
            });
        }
        let border_kind = format!("{prefix}table-border");
        if row.cells.iter().any(|place| place.gaps.is_some()) {
            self.spaced_edges(rows, index, [x0, y, end, height], &border_kind);
        }
        let first_left = row
            .cells
            .iter()
            .map(|place| place.left)
            .fold(f64::INFINITY, f64::min);
        for place in row.cells.iter().filter(|place| place.gaps.is_none()) {
            let source_id = format!("R{}C{}", index + 1, place.column + 1);
            let x = x0 + place.left;
            let mut edges = place.edges.clone();
            if place.left > first_left + 0.01 {
                edges[3] = None;
            }
            if drawn_above(place) {
                edges[0] = None;
            }
            // Cells merged down several rows draw no line between them.
            if place.rows == 0 && (goes_on || !self.at_top()) {
                edges[0] = None;
            }
            // The foot of a page closes them.
            let (block, more) = block_of(place);
            let ends_here = more && block <= height + 0.01;
            if place.goes_on && index + 1 < rows.len() && !ends_here {
                edges[2] = None;
            }
            // The lines over and under a row stand below its edges.
            let half =
                |edge: &Option<BorderLine>| edge.as_ref().map_or(0.0, |line| line.extent() / 2.0);
            let (over, under) = (half(&place.edges[0]), half(&edges[2]));
            self.push_edges(
                edges,
                [x, y + over, place.width, height + under - over],
                &border_kind,
                &source_id,
            );
            let borders = &place.cell.borders;
            for (line, ends) in [
                (&borders.falling, (x, y, x + place.width, y + height)),
                (&borders.rising, (x + place.width, y, x, y + height)),
            ] {
                if let Some(Some(line)) = line {
                    self.rule(ends, line, &border_kind, &source_id);
                }
            }
        }
        self.drawn_row = Some((index, y + height));
        for (place, text) in row.cells.iter().zip(texts) {
            let mut text = text;
            if covered(place) {
                // What is left of the text goes on where the next page does.
                continue;
            }
            if place.rows == 0 {
                // Word shows nothing of a cell merged into the one above but
                // the text of that one, where a page starts between them.
                let Some(rest) = carried.remove(&place.column) else {
                    continue;
                };
                text = rest;
            }
            let (block, goes_on) = block_of(place);
            if goes_on && !place.turned() {
                let (first, second) =
                    text.split_above((block - place.padding()).max(0.0), place.margins[2]);
                if let Some(second) = second {
                    carried.insert(place.column, second);
                }
                text = first.unwrap_or_default();
            }
            if !text.is_empty() {
                let (least, exact) = (row.least_height(), row.is_exact());
                self.draw_cell_text(place, text, (x0 + place.left, y), (block, least), exact);
            }
        }
    }

    /// Draws the lines of a row whose cells stand apart: those around each
    /// cell, and the part of the table's outline beside the row.
    fn spaced_edges(
        &mut self,
        rows: &[Row<'_>],
        index: usize,
        [x0, y, end, height]: [f64; 4],
        kind: &str,
    ) {
        let row = &rows[index];
        let outline = row.outline;
        let half = |line: Option<&BorderLine>| line.map_or(0.0, |line| line.extent() / 2.0);
        let source_id = format!("R{}", index + 1);
        let side = |line: &Option<Option<BorderLine>>, shown: bool| {
            line.clone().flatten().filter(|_| shown)
        };
        let edges = [
            side(&outline.top, index == 0),
            side(&outline.right, true),
            side(&outline.bottom, index + 1 == rows.len()),
            side(&outline.left, true),
        ];
        let (over, under) = (half(edges[0].as_ref()), half(edges[2].as_ref()));
        self.push_edges(
            edges,
            [x0, y + over, end, height - over - under],
            kind,
            &source_id,
        );
        for place in row.cells.iter().filter(|place| place.rows > 0) {
            let Some([top, left, bottom, right]) = place.gaps else {
                continue;
            };
            let below = rows[index + 1..]
                .iter()
                .take(place.rows - 1)
                .map(|row| row.height)
                .sum::<f64>();
            let [over, past, under, before] =
                std::array::from_fn(|side| half(place.edges[side].as_ref()));
            let source_id = format!("R{}C{}", index + 1, place.column + 1);
            self.push_edges(
                place.edges.clone(),
                [
                    x0 + place.left + left + before,
                    y + top + over,
                    place.width - left - right - before - past,
                    height + below - top - bottom - over - under,
                ],
                kind,
                &source_id,
            );
        }
    }

    fn draw_cell_text(
        &mut self,
        place: &Place<'_>,
        text: Buffer,
        (x, y): (f64, f64),
        (height, least): (f64, f64),
        exact: bool,
    ) {
        let [top, left, bottom, right] = place.margins;
        let flow = place.flow;
        if !flow.turned() {
            // Of a cell that goes over the page, the first part stands in the
            // height that the row asks for, and the rest at the top.
            let height_to_fill = if text.broken { least } else { height };
            let used = top + bottom + text.height.max(text.reach);
            let free = (height_to_fill - used).max(0.0);
            let offset = match place.cell.vertical_align {
                _ if text.goes_on => 0.0,
                CellAlign::Top => 0.0,
                CellAlign::Center => free / 2.0,
                CellAlign::Bottom => free,
            };
            let place_at = (x + left, y + top + offset);
            let mut text = text;
            bound_effects(&mut text.clips, [-left, -top - offset, place.width, height]);
            if flow == TextFlow::HorizontalTurnedEastAsian {
                text.shift(place_at.0, place_at.1);
                self.place_turned(text, IDENTITY, true);
            } else if exact && text.height + top > height + 0.5 {
                self.place_clipped(text, place_at, [x, y, place.width, height]);
            } else {
                self.place(text, place_at.0, place_at.1);
            }
            return;
        }
        // A vertical cell is laid out in its frame turned on its side: its
        // lines run along the cell's height and stack across its width.
        let (near, far) = match flow {
            TextFlow::Upward | TextFlow::DownwardLeftToRight => (left, right),
            _ => (right, left),
        };
        let free = (place.width - near - far - text.height.max(text.reach)).max(0.0);
        let offset = match place.cell.vertical_align {
            CellAlign::Top => 0.0,
            CellAlign::Center => free / 2.0,
            CellAlign::Bottom => free,
        };
        let start = if flow == TextFlow::Upward {
            bottom
        } else {
            top
        };
        let mut text = text;
        text.shift(start, near + offset);
        if flow.lines_reversed() {
            text = text.reversed(place.width);
        }
        self.place_turned(
            text,
            flow.cell_matrix(x, y, place.width, height),
            flow.turns_east_asian(),
        );
    }
}

/// The margins of the cells of a table: top, left, bottom, right.
pub(super) fn table_margins(table: &Table) -> [f64; 4] {
    std::array::from_fn(|side| {
        table.margins[side]
            .unwrap_or(if side % 2 == 1 { CELL_MARGIN } else { 0.0 })
            .clamp(0.0, 1_000.0)
    })
}

/// How far the text of the first row stands from the edges of its table, which
/// reach out of the text by that much up to Word 2010.
pub(super) fn edge_margins(table: &Table) -> [f64; 2] {
    let margins = table_margins(table);
    let row = table.rows.first().filter(|_| !table.right_to_left);
    let own = |cell: Option<&TableCell>, side: usize| {
        cell.map_or(margins[side], |cell| cell_margins(cell, table)[side])
    };
    let cells = row.map(|row| row.cells.as_slice()).unwrap_or_default();
    [own(cells.first(), 1), own(cells.last(), 3)]
}

/// The margins of a cell, which may have its own.
pub(super) fn cell_margins(cell: &TableCell, table: &Table) -> [f64; 4] {
    let mut margins = table_margins(table);
    for (margin, own) in margins.iter_mut().zip(cell.margins) {
        if let Some(own) = own {
            *margin = own.clamp(0.0, 1_000.0);
        }
    }
    margins
}

/// The grid column and the number of columns of each cell of a row, in
/// order. Cells past the last grid column are left out.
fn placed_cells(row: &TableRow, columns: usize) -> Vec<(usize, usize)> {
    let mut placed = Vec::with_capacity(row.cells.len());
    let mut column = row.skipped;
    for cell in &row.cells {
        if column >= columns {
            break;
        }
        let span = cell.grid_span.max(1).min(columns - column);
        placed.push((column, span));
        column += span;
    }
    placed
}

fn place_cells<'t>(table: &'t Table, widths: &[f64], vertical_section: bool) -> Vec<Row<'t>> {
    let placed = table
        .rows
        .iter()
        .map(|row| placed_cells(row, widths.len()))
        .collect::<Vec<_>>();
    let spans = vertical_spans(table, &placed);
    let last_row = table.rows.len().saturating_sub(1);
    let edges = table
        .rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let last = placed[index].len().saturating_sub(1);
            let mut borders = table.borders.clone();
            borders.merge(&row.borders);
            placed[index]
                .iter()
                .zip(&row.cells)
                .enumerate()
                .map(|(cell_index, (_, cell))| {
                    cell_edges(
                        &borders,
                        &cell.borders,
                        index == 0,
                        index == last_row,
                        cell_index == 0,
                        cell_index == last,
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    // Two cells share the line between them; where they differ, the wider
    // one is drawn.
    let facing = |row: Option<usize>, (column, span): (usize, usize), edge: usize| {
        let row = row?;
        placed
            .get(row)?
            .iter()
            .zip(&edges[row])
            .find_map(|(&(start, length), edges)| {
                (start <= column && column + span <= start + length)
                    .then(|| edges[edge].clone())
                    .flatten()
            })
    };
    // A cell without a line may stand under several that have one.
    let line_over = |row: usize, (column, span): (usize, usize)| {
        let Some(above) = row.checked_sub(1) else {
            return 0.0;
        };
        placed[above]
            .iter()
            .zip(&edges[above])
            .filter(|((start, length), _)| *start < column + span && column < start + length)
            .filter_map(|(_, edges)| edges[2].as_ref())
            .map(BorderLine::extent)
            .fold(0.0, f64::max)
    };
    let total = widths.iter().sum::<f64>();
    let mut merged = HashMap::<usize, Option<Shading>>::new();
    table
        .rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let cells = placed[index]
                .iter()
                .zip(&row.cells)
                .enumerate()
                .map(|(cell_index, (&(column, span), cell))| {
                    let mut own = edges[index][cell_index].clone();
                    let place = (column, span);
                    own[0] = wider(own[0].take(), facing(index.checked_sub(1), place, 2));
                    own[2] = wider(own[2].take(), facing(Some(index + 1), place, 0));
                    if let Some(next) = edges[index].get(cell_index + 1) {
                        own[1] = wider(own[1].take(), next[3].clone());
                    }
                    if let Some(before) = cell_index.checked_sub(1) {
                        own[3] = wider(own[3].take(), edges[index][before][1].clone());
                    }
                    let goes_on = placed.get(index + 1).is_some_and(|below| {
                        below
                            .iter()
                            .zip(&spans[index + 1])
                            .any(|(&(start, _), &covered)| start == column && covered == 0)
                    });
                    let mut margins = cell_margins(cell, table);
                    let gaps = table.spacing.map(|gap| {
                        let last = index + spans[index][cell_index].max(1) - 1;
                        // Each cell has lines of its own.
                        own = cell_edges(&table.borders, &cell.borders, false, false, false, false);
                        let side = |at_edge: bool, line: Option<&BorderLine>| {
                            if at_edge {
                                2.0 * gap + line.map_or(0.0, BorderLine::extent)
                            } else {
                                gap
                            }
                        };
                        let outer = |line: &Option<Option<BorderLine>>| line.clone().flatten();
                        [
                            side(index == 0, outer(&table.borders.top).as_ref()),
                            side(column == 0, None),
                            side(last == last_row, outer(&table.borders.bottom).as_ref()),
                            side(column + span == widths.len(), None),
                        ]
                    });
                    if let Some(gaps) = gaps {
                        let lines = [&own[0], &own[3], &own[2], &own[1]];
                        for ((margin, gap), line) in margins.iter_mut().zip(gaps).zip(lines) {
                            *margin += gap + line.as_ref().map_or(0.0, BorderLine::extent);
                        }
                    } else {
                        // The line over a row takes room from it.
                        margins[0] += match &own[0] {
                            Some(line) => line.extent(),
                            None => line_over(index, place),
                        };
                    }
                    // A merged block has the shading of its top cell.
                    let fill = if spans[index][cell_index] == 0 {
                        merged.get(&column).cloned().flatten()
                    } else {
                        let fill = cell.fill.clone().flatten();
                        merged.insert(column, fill.clone());
                        fill
                    };
                    let width = widths[column..column + span].iter().sum::<f64>();
                    let mut left = widths[..column].iter().sum::<f64>();
                    let mut gaps = gaps;
                    if table.right_to_left {
                        if let Some(gaps) = &mut gaps {
                            gaps.swap(1, 3);
                        }
                        left = total - left - width;
                        own.swap(1, 3);
                        margins.swap(1, 3);
                    }
                    Place {
                        cell,
                        column,
                        span,
                        left,
                        width,
                        rows: spans[index][cell_index],
                        goes_on,
                        flow: if vertical_section {
                            TextFlow::Horizontal
                        } else {
                            cell.direction.unwrap_or_default()
                        },
                        margins,
                        edges: own,
                        fill,
                        gaps,
                        text: Buffer::default(),
                        counted: None,
                    }
                })
                .collect();
            Row {
                row,
                outline: &table.borders,
                cells,
                height: 0.0,
                floating: table.anchor.is_some(),
            }
        })
        .collect()
}

/// How much of a page some rows take that start with ones to keep with the
/// next: up to the first line of the first other one.
fn kept_height(rows: &[Row<'_>]) -> f64 {
    let mut height = 0.0;
    for row in rows {
        let whole = row.row.stays_with_next()
            || row.row.whole
            || row.is_exact()
            || row.cells.iter().any(Place::turned);
        if whole {
            height += if row.floating && !row.is_exact() {
                row.own_height()
            } else {
                row.height
            };
        } else {
            height += row
                .cells
                .iter()
                .filter(|place| place.rows > 0 && !place.text.has_no_pieces())
                .map(|place| place.first_part(&place.text, 0.0))
                .fold(row.least_height(), f64::max)
                .min(row.height);
        }
        if !row.row.stays_with_next() {
            break;
        }
    }
    height
}

fn wider(one: Option<BorderLine>, other: Option<BorderLine>) -> Option<BorderLine> {
    match (one, other) {
        (Some(one), Some(other)) => Some(if other.extent() > one.extent() {
            other
        } else {
            one
        }),
        (one, other) => one.or(other),
    }
}

/// The top, right, bottom and left edges of a cell: its own, or else the
/// table's outer or inner ones.
fn cell_edges(
    table: &TableBorders,
    cell: &TableBorders,
    first_row: bool,
    last_row: bool,
    first_column: bool,
    last_column: bool,
) -> [Option<BorderLine>; 4] {
    let pick = |own: &Option<Option<BorderLine>>,
                outer: &Option<Option<BorderLine>>,
                inside: &Option<Option<BorderLine>>,
                at_edge: bool| {
        own.as_ref()
            .or(if at_edge {
                outer.as_ref()
            } else {
                inside.as_ref()
            })
            .cloned()
            .flatten()
    };
    [
        pick(&cell.top, &table.top, &table.inside_horizontal, first_row),
        pick(
            &cell.right,
            &table.right,
            &table.inside_vertical,
            last_column,
        ),
        pick(
            &cell.bottom,
            &table.bottom,
            &table.inside_horizontal,
            last_row,
        ),
        pick(
            &cell.left,
            &table.left,
            &table.inside_vertical,
            first_column,
        ),
    ]
}

/// How many rows each cell covers: 1 for a plain cell, more for the top of
/// a `w:vMerge` block, and 0 for a cell merged into the one above it.
fn vertical_spans(table: &Table, placed: &[Vec<(usize, usize)>]) -> Vec<Vec<usize>> {
    let continues = |row_index: usize, column: usize| {
        table.rows.get(row_index).is_some_and(|row| {
            placed[row_index]
                .iter()
                .zip(&row.cells)
                .any(|(&(start, _), cell)| {
                    start == column && cell.vertical_merge == Some(VerticalMerge::Continue)
                })
        })
    };
    table
        .rows
        .iter()
        .enumerate()
        .map(|(row_index, row)| {
            placed[row_index]
                .iter()
                .zip(&row.cells)
                .map(|(&(column, _), cell)| match cell.vertical_merge {
                    // A continuing cell with nothing above it to join stays
                    // a cell of its own.
                    Some(VerticalMerge::Continue)
                        if row_index > 0
                            && placed[row_index - 1]
                                .iter()
                                .any(|&(start, _)| start == column) =>
                    {
                        0
                    }
                    _ => {
                        let mut span = 1;
                        while continues(row_index + span, column) {
                            span += 1;
                        }
                        span
                    }
                })
                .collect()
        })
        .collect()
}
