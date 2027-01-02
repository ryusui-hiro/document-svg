//! How wide the columns of a Word table are.
//!
//! Word works the widths out anew each time it lays a table out, from the
//! widths that the cells ask for and from their text. The rules were found by
//! comparing with PDFs that Word exported.

use super::layout::{Kind, Layout};
use super::model::{Block, OBJECT, Table, TableCell, TableRow, TableWidth, TextFlow};
use super::table::{cell_margins, edge_margins};

/// How close the widths kept in the file have to be to the ones worked out
/// here to be used in their place. Word has measured them with the real
/// fonts.
const CLOSE: f64 = 2.0;

/// What a column asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Wish {
    /// As much as its text takes.
    #[default]
    Text,
    Points(f64),
    Share(f64),
}

#[derive(Clone, Copy, Debug, Default)]
struct Column {
    wish: Wish,
    /// The width of its longest word.
    least: f64,
    /// The width of its longest line.
    most: f64,
    /// It has a cell of its own.
    alone: bool,
}

/// A cell in the grid.
struct Spot<'t> {
    column: usize,
    span: usize,
    cell: &'t TableCell,
}

impl Layout<'_> {
    /// The widths of a table's columns in a room of `room`, each with its part
    /// of the gaps between the cells.
    pub(super) fn column_widths(&self, table: &Table, room: f64) -> Vec<f64> {
        let mut widths = self.cell_columns(table, room);
        if let Some(gap) = table.spacing {
            for width in &mut widths {
                *width += 2.0 * gap;
            }
            // Twice as much stands between a cell and the table's edge.
            if let Some(first) = widths.first_mut() {
                *first += gap;
            }
            if let Some(last) = widths.last_mut() {
                *last += gap;
            }
        }
        widths
    }

    /// The widths of the columns without the gaps.
    fn cell_columns(&self, table: &Table, room: f64) -> Vec<f64> {
        let count = column_count(table);
        if count == 0 {
            return Vec::new();
        }
        #[allow(clippy::cast_precision_loss)]
        let gaps = table
            .spacing
            .map_or(0.0, |gap| gap * 2.0 * (count + 1) as f64);
        let room = if self.reaches_out(table) {
            room + edge_margins(table).iter().sum::<f64>()
        } else {
            room
        };
        let given = match table.width {
            Some(TableWidth::Points(width)) if width > 0.0 => Some((width - gaps).max(1.0)),
            Some(TableWidth::Share(share)) if share > 0.0 => {
                let room = room - self.line_shift(table) * 2.0;
                Some((share * room - gaps).max(1.0))
            }
            _ => None,
        };
        let room = (room - table.indent.unwrap_or(0.0) - gaps).max(1.0);
        let grid = (table.grid_widths.len() >= count
            && table.grid_widths.iter().take(count).sum::<f64>() > 1.0)
            .then(|| &table.grid_widths[..count]);
        let nested = matches!(self.region.kind, Kind::Cell { .. });
        if table.fixed && !(nested && follows_contents(table)) {
            return fixed_widths(table, count, grid, given, room);
        }
        let rows = table
            .rows
            .iter()
            .map(|row| spots(row, count))
            .collect::<Vec<_>>();
        let columns = self.columns(table, &rows, count, grid, (given, room));
        let widths = share_out(&columns, given, room);
        // Word writes the widths of the columns with their gaps.
        let gap = table.spacing.unwrap_or(0.0);
        let grid = grid.map(|grid| {
            let last = count - 1;
            (grid.iter().enumerate())
                .map(|(column, width)| {
                    let edges = f64::from(u8::from(column == 0) + u8::from(column == last));
                    (width - gap * (2.0 + edges)).max(0.0)
                })
                .collect::<Vec<_>>()
        });
        match grid {
            // What the cells ask for needs no measuring.
            _ if gap > 0.0
                && (columns.iter()).all(|column| matches!(column.wish, Wish::Points(_))) =>
            {
                widths
            }
            Some(mut grid) if is_result(&grid, &widths, &columns, given.unwrap_or(room)) => {
                if let Some(given) = given.filter(|_| gap > 0.0) {
                    // They can add up to some more than the table asks for.
                    let share = given / grid.iter().sum::<f64>().max(1.0);
                    grid.iter_mut().for_each(|width| *width *= share);
                }
                grid
            }
            _ => widths,
        }
    }

    /// What each column asks for.
    fn columns(
        &self,
        table: &Table,
        rows: &[Vec<Spot<'_>>],
        count: usize,
        grid: Option<&[f64]>,
        (given, room): (Option<f64>, f64),
    ) -> Vec<Column> {
        let mut columns = vec![Column::default(); count];
        for spot in rows.iter().flatten().filter(|spot| spot.span == 1) {
            let column = &mut columns[spot.column];
            column.alone = true;
            column.wish = match (column.wish, spot.cell.width) {
                (Wish::Points(one), Some(TableWidth::Points(other))) => {
                    Wish::Points(one.max(other))
                }
                (Wish::Share(one), Some(TableWidth::Share(other))) => Wish::Share(one.max(other)),
                (Wish::Share(one), _) => Wish::Share(one),
                (_, Some(TableWidth::Share(share))) => Wish::Share(share),
                (_, Some(TableWidth::Points(width))) => Wish::Points(width),
                (wish, None) => wish,
            };
        }
        for spot in rows.iter().flatten().filter(|spot| spot.span > 1) {
            widen_wishes(&mut columns, spot, grid, given);
        }
        // Where the cells ask for just the room there is, only a word that is
        // longer than its cell changes anything.
        let asked = columns
            .iter()
            .try_fold(0.0, |sum, column| match column.wish {
                Wish::Points(width) => Some(sum + width),
                _ => None,
            });
        let settled = asked.is_some_and(|asked| match given {
            Some(given) => (given - asked).abs() < 0.5,
            None => asked < room + 0.5,
        });
        // Where they ask for more, none gets what it asks for.
        let crowded = given.is_none() && asked.is_some_and(|asked| asked >= room + 0.5);
        for spot in rows.iter().flatten().filter(|spot| spot.span == 1) {
            if let Some((least, most)) = self.cell_widths(table, spot, &columns, (settled, crowded))
            {
                let column = &mut columns[spot.column];
                column.least = column.least.max(least);
                column.most = column.most.max(most);
            }
        }
        for spot in rows.iter().flatten().filter(|spot| spot.span > 1) {
            if let Some((least, most)) = self.cell_widths(table, spot, &columns, (settled, crowded))
            {
                spread_text(
                    &mut columns[spot.column..spot.column + spot.span],
                    (least, most),
                    given,
                );
            }
        }
        columns
    }

    /// The least width of a cell, and the one of its longest line. `None` where
    /// its columns have room enough and the table is as wide as they ask.
    fn cell_widths(
        &self,
        table: &Table,
        spot: &Spot<'_>,
        columns: &[Column],
        (settled, crowded): (bool, bool),
    ) -> Option<(f64, f64)> {
        let within = &columns[spot.column..spot.column + spot.span];
        // The width of a table that has none hangs on the text of the columns
        // that ask for a share of it.
        let free = within
            .iter()
            .any(|column| !matches!(column.wish, Wish::Points(_)));
        let margins = cell_margins(spot.cell, table);
        let around = margins[1] + margins[3];
        if settled {
            let asked = within
                .iter()
                .map(|column| match column.wish {
                    Wish::Points(width) => width,
                    _ => 0.0,
                })
                .sum::<f64>();
            if spot
                .cell
                .blocks
                .iter()
                .all(|block| short(block, asked - around))
            {
                return None;
            }
        }
        if spot.cell.direction.is_some_and(TextFlow::turned) {
            // Its lines run up or down, and stand side by side.
            let lines = spot
                .cell
                .blocks
                .iter()
                .filter_map(|block| match block {
                    Block::Paragraph(paragraph) => Some(paragraph.mark.line_height(false).0),
                    Block::Table(_) => None,
                })
                .sum::<f64>();
            return Some((lines + around, lines + around));
        }
        if spot.cell.fitted {
            // Its text takes the room there is.
            return Some((around, around));
        }
        let (mut least, most) =
            self.content_widths(&spot.cell.blocks, free || spot.cell.keeps_line);
        if spot.cell.keeps_line {
            least = match spot.cell.width {
                // Though never narrower than its longest word.
                Some(TableWidth::Points(width)) if !crowded => (width - around).max(least),
                _ => most,
            };
        }
        Some((least + around, most.max(least) + around))
    }

    /// The widths of the longest word and, where `lines` asks for it, of the
    /// longest line of what a cell holds.
    fn content_widths(&self, blocks: &[Block], lines: bool) -> (f64, f64) {
        let mut widths = (0.0f64, 0.0f64);
        for block in blocks {
            let (least, most) = match block {
                // The indents of an empty paragraph ask for no room, not even
                // where a number stands in front of it.
                Block::Paragraph(paragraph) if paragraph.runs.is_empty() => (0.0, 0.0),
                Block::Paragraph(paragraph) => (
                    self.widest_word(paragraph),
                    if lines {
                        self.natural_width(paragraph)
                    } else {
                        0.0
                    },
                ),
                Block::Table(table) => self.table_widths(table),
            };
            widths = (widths.0.max(least), widths.1.max(most));
        }
        widths
    }

    /// The least width that a table in a cell can do with, and the width that
    /// it would like.
    fn table_widths(&self, table: &Table) -> (f64, f64) {
        let count = column_count(table);
        #[allow(clippy::cast_precision_loss)]
        let around = table
            .spacing
            .map_or(0.0, |gap| gap * 2.0 * (count + 1) as f64)
            + table.indent.unwrap_or(0.0).max(0.0);
        if table.anchor.is_some() || count == 0 {
            return (0.0, 0.0);
        }
        let grid = (table.grid_widths.len() >= count).then(|| &table.grid_widths[..count]);
        let own = match table.width {
            Some(TableWidth::Points(width)) => Some(width),
            _ => None,
        };
        if table.fixed && !follows_contents(table) {
            let width = own.unwrap_or_else(|| {
                fixed_widths(table, count, grid, None, f64::INFINITY)
                    .iter()
                    .sum()
            });
            return (width + around, width + around);
        }
        let rows = table
            .rows
            .iter()
            .map(|row| spots(row, count))
            .collect::<Vec<_>>();
        let columns = self.columns(table, &rows, count, grid, (own, f64::INFINITY));
        let least = columns.iter().map(|column| column.least).sum::<f64>();
        let most = columns
            .iter()
            .map(|column| match column.wish {
                Wish::Points(width) => width.max(column.least),
                _ => column.most.max(column.least),
            })
            .sum::<f64>();
        match own {
            Some(width) => (width + around, width + around),
            None => (least + around, most + around),
        }
    }
}

fn column_count(table: &Table) -> usize {
    table
        .rows
        .iter()
        .map(|row| {
            row.skipped
                + row
                    .cells
                    .iter()
                    .map(|cell| cell.grid_span.max(1))
                    .sum::<usize>()
        })
        .max()
        .unwrap_or(0)
        .max(table.grid_widths.len())
}

/// Where the cells of a row stand.
fn spots(row: &TableRow, count: usize) -> Vec<Spot<'_>> {
    let mut column = row.skipped;
    let mut spots = Vec::with_capacity(row.cells.len());
    for cell in &row.cells {
        if column >= count {
            break;
        }
        let span = cell.grid_span.max(1).min(count - column);
        spots.push(Spot { column, span, cell });
        column += span;
    }
    spots
}

/// Whether no word of a block can be wider than `width`, as far as the number
/// of its letters shows.
fn short(block: &Block, width: f64) -> bool {
    let Block::Paragraph(paragraph) = block else {
        return matches!(block, Block::Table(table) if table.anchor.is_some());
    };
    let style = &paragraph.style;
    let indents = style.left_indent.unwrap_or(0.0).max(0.0)
        + style.right_indent.unwrap_or(0.0).max(0.0)
        + style.first_line_indent.unwrap_or(0.0).max(0.0);
    let (mut word, mut longest) = (0.0f64, 0.0f64);
    for run in &paragraph.runs {
        if run.text.contains(OBJECT) {
            return false;
        }
        let spacing = run.look.spacing.unwrap_or(0.0).max(0.0);
        let letter = run.font_size * run.look.scale.unwrap_or(1.0).max(1.0) + spacing;
        for character in run.text.chars() {
            if character.is_whitespace() {
                word = 0.0;
            } else {
                word += letter;
                longest = longest.max(word);
            }
        }
    }
    longest + indents <= width
}

/// Makes the columns of a cell over several of them ask for as much as it
/// does. What they lack goes to those that no other cell stands in, or to the
/// last one.
fn widen_wishes(columns: &mut [Column], spot: &Spot<'_>, grid: Option<&[f64]>, given: Option<f64>) {
    let range = spot.column..spot.column + spot.span;
    let within = &mut columns[range.clone()];
    let shares = matches!(spot.cell.width, Some(TableWidth::Share(_)));
    let wanted = match (spot.cell.width, given) {
        (Some(TableWidth::Points(width) | TableWidth::Share(width)), _) => width,
        (None, _) => return,
    };
    // Columns that go by their text stay as they are.
    if within
        .iter()
        .any(|column| column.alone && column.wish == Wish::Text)
    {
        return;
    }
    let mut have = 0.0;
    for column in &*within {
        have += match (column.wish, shares) {
            (Wish::Points(width), false) => width,
            (Wish::Share(share), true) => share,
            (Wish::Text, _) => 0.0,
            // Points and shares cannot be compared.
            _ => return,
        };
    }
    let lacks = wanted - have;
    if lacks <= 0.0 {
        return;
    }
    let wish = |width: f64| {
        if shares {
            Wish::Share(width)
        } else {
            Wish::Points(width)
        }
    };
    let free = (0..within.len())
        .filter(|index| within[*index].wish == Wish::Text)
        .collect::<Vec<_>>();
    if free.is_empty() {
        if let Some(last) = within.last_mut() {
            last.wish = match last.wish {
                Wish::Points(width) | Wish::Share(width) => wish(width + lacks),
                Wish::Text => wish(lacks),
            };
        }
        return;
    }
    let weight = |index: usize| {
        grid.and_then(|grid| grid.get(range.start + index))
            .copied()
            .unwrap_or(1.0)
            .max(0.01)
    };
    let total = free.iter().map(|index| weight(*index)).sum::<f64>();
    for index in free {
        within[index].wish = wish(lacks * weight(index) / total);
    }
}

/// Makes room in the columns of a cell over several of them for its words and
/// its lines.
fn spread_text(within: &mut [Column], (least, most): (f64, f64), given: Option<f64>) {
    let size = |column: &Column| {
        match (column.wish, given) {
            (Wish::Points(width), _) => width.max(column.least),
            (Wish::Share(share), Some(given)) => (share * given).max(column.least),
            _ => column.most.max(column.least),
        }
        .max(0.01)
    };
    let total = within.iter().map(size).sum::<f64>();
    let lacks = least - within.iter().map(|column| column.least).sum::<f64>();
    if lacks > 0.0 {
        // As long as the columns are wide enough together, none has to be
        // wider than it asks to be.
        let words = within.iter().map(|column| column.least).sum::<f64>();
        for column in &mut *within {
            column.least = if total >= least {
                column.least + lacks * (size(column) - column.least) / (total - words)
            } else {
                // Its words count once more beside what it asks for.
                least * (size(column) + column.least) / (total + words)
            };
        }
    }
    let texts = |column: &&Column| column.wish == Wish::Text;
    let lacks = most
        - within
            .iter()
            .map(|column| match column.wish {
                Wish::Points(width) => width.max(column.least),
                _ => column.most.max(column.least),
            })
            .sum::<f64>();
    let total = within.iter().filter(texts).map(size).sum::<f64>();
    if lacks > 0.0 && total > 0.0 {
        for column in within.iter_mut().filter(|column| column.wish == Wish::Text) {
            column.most = size(column) * (1.0 + lacks / total);
        }
    }
}

/// Whether the widths kept in the file can be the ones that Word came to. They
/// are better than the ones worked out here, since Word has measured the words
/// with the real fonts.
fn is_result(grid: &[f64], widths: &[f64], columns: &[Column], total: f64) -> bool {
    let close = grid
        .iter()
        .zip(widths)
        .all(|(kept, width)| (width - kept).abs() <= CLOSE.max(width * 0.02));
    // A table with too little room takes from its columns, and gives none
    // more than it asks for.
    let sum = widths.iter().sum::<f64>().min(total);
    // Where the words alone are too wide, Word breaks one of them.
    let crowded = columns.iter().map(|column| column.least).sum::<f64>() > total + 0.5;
    let shrunk = (grid.iter().sum::<f64>() - sum).abs() <= CLOSE.max(sum * 0.01)
        && grid
            .iter()
            .zip(columns)
            .all(|(kept, column)| match column.wish {
                Wish::Points(width) => {
                    *kept <= width.max(column.least) + CLOSE
                        && (crowded || *kept >= column.least - CLOSE)
                }
                // Its text wraps.
                Wish::Text => {
                    !crowded && *kept >= column.least - CLOSE && *kept <= column.most + CLOSE
                }
                Wish::Share(_) => false,
            });
    close || shrunk
}

/// Gives each column its width: what it asks for, made to fit the table.
fn share_out(columns: &[Column], given: Option<f64>, room: f64) -> Vec<f64> {
    let has_shares = columns
        .iter()
        .any(|column| matches!(column.wish, Wish::Share(_)));
    let total = given.unwrap_or_else(|| {
        if has_shares {
            shared_total(columns, room)
        } else {
            room
        }
    });
    // Shares count only up to the whole, and less of them is the whole where
    // no column asks for anything else.
    let asked = columns
        .iter()
        .map(|column| match column.wish {
            Wish::Share(share) => share,
            _ => 1.0,
        })
        .sum::<f64>();
    let whole = if asked > 0.0 { asked.min(1.0) } else { 1.0 };
    let mut rest = 1.0f64;
    let mut widths = columns
        .iter()
        .map(|column| {
            match column.wish {
                Wish::Text => column.most,
                Wish::Points(width) => width,
                Wish::Share(share) => {
                    let share = (share / whole).min(rest);
                    rest -= share;
                    share * total
                }
            }
            .max(column.least)
        })
        .collect::<Vec<_>>();
    let sum = widths.iter().sum::<f64>();
    if sum <= 0.0 {
        #[allow(clippy::cast_precision_loss)]
        return vec![total / columns.len() as f64; columns.len()];
    }
    let is_share = |index: usize| matches!(columns[index].wish, Wish::Share(_));
    if sum < total {
        if given.is_none() && !has_shares {
            return widths;
        }
        // The columns that ask for nothing grow, or else those that ask for
        // points.
        let of = |test: &dyn Fn(usize) -> bool| {
            let list = (0..columns.len())
                .filter(|index| test(*index))
                .collect::<Vec<_>>();
            (!list.is_empty()).then_some(list)
        };
        let growing = of(&|index| columns[index].wish == Wish::Text)
            .or_else(|| of(&|index| !is_share(index)))
            .unwrap_or_else(|| (0..columns.len()).collect());
        let have = growing.iter().map(|index| widths[*index]).sum::<f64>();
        for index in growing {
            #[allow(clippy::cast_precision_loss)]
            let part = if have > 0.0 {
                widths[index] / have
            } else {
                1.0 / columns.len() as f64
            };
            widths[index] += (total - sum) * part;
        }
        return widths;
    }
    // First the columns that ask for nothing shrink, then those that ask for
    // points, each by its part of what they can do without.
    let mut over = sum - total;
    let slack = |index: usize, widths: &[f64]| (widths[index] - columns[index].least).max(0.0);
    for texts in [true, false] {
        let shrinks =
            |index: &usize| !is_share(*index) && (columns[*index].wish == Wish::Text) == texts;
        let loose = (0..columns.len())
            .filter(shrinks)
            .map(|index| slack(index, &widths))
            .sum::<f64>();
        if loose > 0.0 && over > 0.0 {
            let part = (over / loose).min(1.0);
            for index in (0..columns.len()).filter(shrinks) {
                widths[index] -= slack(index, &widths) * part;
            }
            over -= loose * part;
        }
    }
    // Then the others, all by as much.
    while over > 0.01 {
        let open = (0..columns.len())
            .filter(|index| is_share(*index) && slack(*index, &widths) > 0.01)
            .collect::<Vec<_>>();
        if open.is_empty() {
            break;
        }
        #[allow(clippy::cast_precision_loss)]
        let each = over / open.len() as f64;
        for index in open {
            let taken = slack(index, &widths).min(each);
            widths[index] -= taken;
            over -= taken;
        }
    }
    widths
}

/// How wide a table has to be for its columns to have the shares they ask for.
fn shared_total(columns: &[Column], room: f64) -> f64 {
    let (mut shares, mut others, mut total) = (0.0f64, 0.0f64, 0.0f64);
    for column in columns {
        match column.wish {
            Wish::Share(share) if share > 0.0 => {
                shares += share;
                total = total.max(column.most.max(column.least) / share);
            }
            Wish::Points(width) => others += width.max(column.least),
            _ => others += column.most.max(column.least),
        }
    }
    if others > 0.0 {
        total = total.max(if shares < 1.0 {
            others / (1.0 - shares)
        } else {
            room
        });
    }
    total.min(room)
}

/// A table in a cell that is a share of a width not known yet, with cells
/// that ask for none: for Word it is as wide as its contents need, though its
/// columns are fixed.
fn follows_contents(table: &Table) -> bool {
    matches!(table.width, Some(TableWidth::Share(_)))
        && table
            .rows
            .iter()
            .flat_map(|row| &row.cells)
            .all(|cell| cell.width.is_none())
}

/// The columns of a table with `<w:tblLayout w:type="fixed">`.
fn fixed_widths(
    table: &Table,
    count: usize,
    grid: Option<&[f64]>,
    given: Option<f64>,
    room: f64,
) -> Vec<f64> {
    let mut asked = vec![None::<TableWidth>; count];
    let mut settled = true;
    for row in &table.rows {
        for spot in spots(row, count) {
            if spot.span != 1 {
                continue;
            }
            match (asked[spot.column], spot.cell.width) {
                (None, width) => asked[spot.column] = width,
                (Some(TableWidth::Points(one)), Some(TableWidth::Points(other)))
                    if (one - other).abs() > 3.0 =>
                {
                    settled = false;
                }
                _ => {}
            }
        }
    }
    if let Some(grid) = grid
        && !settled
    {
        return grid.to_vec();
    }
    #[allow(clippy::cast_precision_loss)]
    let even = given.unwrap_or(if room.is_finite() { room } else { 1.0 }) / count as f64;
    let share_of = given.unwrap_or(if room.is_finite() { room } else { 0.0 });
    let mut widths = (0..count)
        .map(|index| match asked[index] {
            Some(TableWidth::Points(width)) => width,
            Some(TableWidth::Share(share)) => share * share_of,
            None => grid.map_or(even, |grid| grid[index]),
        })
        .collect::<Vec<_>>();
    let is_share = |index: usize| matches!(asked[index], Some(TableWidth::Share(_)));
    let Some(given) = given else {
        return widths;
    };
    let (mut shares, mut others) = (0.0, 0.0);
    for (index, width) in widths.iter().enumerate() {
        *(if is_share(index) {
            &mut shares
        } else {
            &mut others
        }) += width;
    }
    if others > 0.0 && given > shares {
        for (index, width) in widths.iter_mut().enumerate() {
            if !is_share(index) {
                *width *= (given - shares) / others;
            }
        }
    } else if shares > 0.0 {
        for width in &mut widths {
            *width *= given / (shares + others);
        }
    }
    widths
}
