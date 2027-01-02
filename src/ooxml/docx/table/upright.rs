//! Tables in vertical text. Word does not turn them with the page: they hang
//! from the top margin, with their right edge where the text has come to,
//! and the lines go on below them.
//!
//! The text is laid out on a page turned on its side, where "across" runs
//! down the sheet and "down" runs from its right edge to the left.

use super::{Layout, Region, Table};
use crate::error::Result;
use crate::ooxml::docx::layout::{Buffer, Kind};
use crate::ooxml::docx::model::{Anchor, BorderLine, Position};

/// Lines closer than this to what stands beside them still fit.
const TOUCHING: f64 = 0.5;

impl Layout<'_> {
    /// Whether a table here stands upright in vertical text.
    pub(super) fn holds_tables_upright(&self) -> bool {
        self.physical.vertical() && self.region.kind == Kind::Body
    }

    /// Does `lay_out` as on the page itself, and not on the turned one.
    pub(super) fn on_the_sheet<T>(&mut self, lay_out: impl FnOnce(&mut Self) -> T) -> T {
        let mut sheet = self.physical.clone();
        let flow = std::mem::take(&mut self.physical.flow);
        sheet.flow = self.physical.flow;
        let setup = std::mem::replace(&mut self.setup, sheet);
        let result = lay_out(self);
        self.setup = setup;
        self.physical.flow = flow;
        result
    }

    pub(super) fn upright_table(&mut self, table: &Table) -> Result<()> {
        let room = self.physical.text_width();
        let widths = self.on_the_sheet(|layout| layout.column_widths(table, room));
        if widths.is_empty() {
            return Ok(());
        }
        let width = widths.iter().sum::<f64>();
        if let Some(anchor) = table
            .anchor
            .as_ref()
            .filter(|anchor| anchor.horizontal.is_fixed() && anchor.vertical.is_fixed())
        {
            let buffer = self.upright_part(table, &widths)?;
            self.fixed_upright(anchor, width, buffer);
            return Ok(());
        }
        for (index, part) in self.upright_parts(table, &widths)?.iter().enumerate() {
            let buffer = self.upright_part(part, &widths)?;
            if index > 0 || !self.at_top() && self.y + width > self.bottom() + 0.01 {
                self.next_column()?;
            }
            let (mut top, mut bottom) = (self.y, self.y + width);
            let mut across = self.beside_tables(top, bottom);
            if across + buffer.height > self.region.left + self.region.width
                && across > self.region.left
            {
                self.next_column()?;
                (top, bottom) = (self.y, self.y + width);
                across = self.beside_tables(top, bottom);
            }
            let end = across + buffer.height;
            self.place_upright(buffer, self.physical.width - bottom, across);
            self.note_use();
            // The line at its right edge reaches into the line of text
            // before it, which goes below the table too.
            let edge = table.borders.right.as_ref().and_then(Option::as_ref);
            if edge.is_some_and(|line| line.extent() > 0.0) {
                top -= TOUCHING + edge.map_or(0.0, BorderLine::extent) / 2.0;
            }
            self.exclude_table([self.region.left, top, end, bottom]);
            if index == 0 {
                self.tell_text_before(
                    &Position {
                        relative: "page".into(),
                        ..Position::default()
                    },
                    std::ptr::from_ref(table) as usize,
                );
            }
        }
        Ok(())
    }

    /// Puts a table at a place of its own on the sheet.
    fn fixed_upright(&mut self, anchor: &Anchor, width: f64, buffer: Buffer) {
        let height = buffer.height;
        let sheet = self.physical.clone();
        let (x, y) = self.float_place(anchor, (width, height), [0.0; 4], &sheet, 0.0);
        self.place_upright(buffer, x, y);
        self.note_use();
        let [top, left, bottom, right] = anchor.distance;
        self.exclude_table([
            y - top,
            sheet.width - x - width - right,
            y + height + bottom,
            sheet.width - x + left,
        ]);
        self.tell_text_before(
            &anchor.vertical,
            std::ptr::from_ref(&anchor.vertical) as usize,
        );
    }

    /// Where a table between `top` and `bottom` starts, beside the other
    /// tables there.
    pub(super) fn beside_tables(&self, top: f64, bottom: f64) -> f64 {
        self.tables_between(top, bottom)
            .fold(self.region.left, f64::max)
    }

    fn upright_part(&mut self, part: &Table, widths: &[f64]) -> Result<Buffer> {
        let region = Region {
            left: 0.0,
            width: self.physical.text_width(),
            kind: self.region.kind.clone(),
            breaks: false,
            cuts: Vec::new(),
            downward: false,
            slack: 0.0,
        };
        self.on_the_sheet(|layout| {
            layout.capture(region, |layout| layout.table_rows(part, widths, Some(0.0)))
        })
    }

    /// The rows that stand on each page, with the header rows over them.
    fn upright_parts(&mut self, table: &Table, widths: &[f64]) -> Result<Vec<Table>> {
        let counters = self.save_counters();
        let heights = self.on_the_sheet(|layout| {
            let rows = layout.lay_out_rows(table, widths)?;
            Ok::<_, crate::error::Error>(rows.iter().map(|row| row.height).collect::<Vec<_>>())
        })?;
        self.restore_counters(counters);
        let headers = table.rows.iter().take_while(|row| row.header).count();
        let headers = if headers == table.rows.len() {
            0
        } else {
            headers
        };
        let above = heights[..headers].iter().sum::<f64>();
        let room = self.region.width;
        let mut parts = Vec::new();
        let (mut first, mut height) = (0, 0.0);
        for (index, tall) in heights.iter().enumerate() {
            if index > first.max(headers) && height + tall > room {
                parts.push(first..index);
                (first, height) = (index, above);
            }
            height += tall;
        }
        parts.push(first..heights.len());
        Ok(parts
            .into_iter()
            .map(|rows| {
                let repeated = if rows.start > 0 { headers } else { 0 };
                let mut part = table.clone();
                part.rows = [&table.rows[..repeated], &table.rows[rows]].concat();
                part
            })
            .collect())
    }
}
