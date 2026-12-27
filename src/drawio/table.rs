//! HTML tables inside a label, laid out the way a browser's automatic table
//! layout sizes them in draw.io: each column as wide as its widest cell,
//! `cellpadding` around the text, `border-spacing` between separate cells and
//! grey rules for `border`, stretched to the label box by `width="100%"` or
//! `height:100%`.

use super::*;

/// The most rows and columns a label table is laid out with; past these the
/// label falls back to plain lines of text.
const MAX_TABLE_ROWS: usize = 500;
const MAX_TABLE_COLUMNS: usize = 64;
/// The colours a browser gives the lines of `border="1"`: the frame's grey,
/// and the inset lines of the cells, which are dark on two sides where the
/// cells stand apart.
const TABLE_FRAME: &str = "#808080";
const COLLAPSED_RULE: &str = "#545454";
const SEPARATE_RULE: &str = "#2A2A2A";
/// How much darker than its colour the dark sides of an inset border are.
const INSET_SHADE: f64 = 0.6;

struct TableCell {
    markup: Markup,
    align: Option<String>,
    vertical_align: Option<String>,
    span: usize,
    background: Option<String>,
    /// The borders of the cell's own, in place of the table's rules: top,
    /// right, bottom and left.
    borders: [Option<Border>; 4],
    /// The CSS `width`, or the older attribute's.
    width: Option<f64>,
    /// The same, given as a percentage of the table's width.
    percent: Option<f64>,
}

/// The opening tag of the cell being read, and where its content starts.
struct OpenCell<'a> {
    tag: &'a str,
    from: usize,
    row_background: Option<String>,
    /// The `<tr>` tag round it, if there is one.
    row: Option<&'a str>,
}

/// One row of a table.
#[derive(Default)]
struct Row {
    cells: Vec<TableCell>,
    /// The CSS border of its `<tr>`. It shows when the borders collapse, and
    /// gives the rules of its cells their colour either way.
    border: Option<Border>,
}

/// A `<table>` read from a label.
pub(super) struct Table {
    rows: Vec<Row>,
    border: f64,
    padding: f64,
    spacing: f64,
    collapse: bool,
    full_width: bool,
    full_height: bool,
    background: Option<String>,
    /// The font the table is set in.
    base: Span,
}

/// The colour a table, row or cell tag gives its box.
fn box_color(attributes: &[(String, String)]) -> Option<String> {
    css_property(attributes, "background-color")
        .or_else(|| css_property(attributes, "background"))
        .or_else(|| attribute_value(attributes, "bgcolor").map(str::to_owned))
        .as_deref()
        .and_then(parse_color)
}

/// Where each table ends: from the index just past its opening tag to that of
/// the closing tag that goes with it. A table never closed has no entry.
pub(super) fn table_ends(html: &str) -> HashMap<usize, usize> {
    let mut ends = HashMap::new();
    let mut open = Vec::new();
    for (index, _) in html.match_indices('<') {
        let named = |name: &str| {
            html.get(index + 1..index + 1 + name.len())
                .is_some_and(|found| found.eq_ignore_ascii_case(name))
        };
        if named("table") {
            open.push(index);
        } else if named("/table")
            && let Some(start) = open.pop()
            && let Some(length) = html[start..index].find('>')
        {
            ends.insert(start + length + 1, index);
        }
    }
    ends
}

/// Reads a table from its opening tag and what it holds, or gives `None` when
/// that does not parse as rows. `nesting` counts the tables round it.
pub(super) fn parse_table(tag: &str, body: &str, base: &Span, nesting: usize) -> Option<Table> {
    let table_attributes = html_attributes(tag);
    let border = attribute_value(&table_attributes, "border")
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(0.0)
        .clamp(0.0, 20.0);
    let padding = attribute_value(&table_attributes, "cellpadding")
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(1.0)
        .clamp(0.0, 100.0);
    let collapse =
        css_property(&table_attributes, "border-collapse").as_deref() == Some("collapse");
    let spacing = if collapse {
        0.0
    } else {
        attribute_value(&table_attributes, "cellspacing")
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(2.0)
            .clamp(0.0, 100.0)
    };
    let full_width = attribute_value(&table_attributes, "width") == Some("100%")
        || css_property(&table_attributes, "width").as_deref() == Some("100%");
    let full_height = attribute_value(&table_attributes, "height") == Some("100%")
        || css_property(&table_attributes, "height").as_deref() == Some("100%");

    // The table's own `style` (a font size, say) applies to every cell.
    let mut base = base.clone();
    apply_inline_style(tag, &mut base);
    base.highlight = None;
    let mut rows: Vec<Row> = Vec::new();
    let table_ends = table_ends(body);
    let mut open_cell: Option<OpenCell<'_>> = None;
    let mut row_background: Option<String> = None;
    let mut row_tag: Option<&str> = None;
    let close = |open_cell: &mut Option<OpenCell<'_>>, rows: &mut Vec<Row>, until: usize| {
        let Some(open) = open_cell.take() else {
            return;
        };
        let attributes = html_attributes(open.tag);
        let mut cell_base = base.clone();
        // A row's text style and alignment are those of its cells.
        let row_attributes = open.row.map(html_attributes).unwrap_or_default();
        if let Some(tag) = open.row {
            apply_inline_style(tag, &mut cell_base);
            cell_base.highlight = None;
        }
        cell_base.run.bold |= tag_name(open.tag) == "th";
        cell_base.nowrap |= attributes.iter().any(|(name, _)| name == "nowrap");
        apply_inline_style(open.tag, &mut cell_base);
        if rows.is_empty() {
            rows.push(Row::default());
        }
        let width = css_property(&attributes, "width").or_else(|| {
            attribute_value(&attributes, "width").map(|width| {
                if width.ends_with(|last: char| last.is_ascii_digit()) {
                    format!("{width}px")
                } else {
                    width.to_owned()
                }
            })
        });
        if let Some(row) = rows.last_mut() {
            let align = attribute_value(&attributes, "align")
                .map(str::to_ascii_lowercase)
                .or_else(|| css_property(&attributes, "text-align"))
                .or_else(|| attribute_value(&row_attributes, "align").map(str::to_ascii_lowercase))
                .or_else(|| css_property(&row_attributes, "text-align"));
            let mut markup = html_label_in(&body[open.from..until], &cell_base, nesting + 1);
            if align.as_deref() == Some("justify") {
                // Its paragraphs are spread as wide as the cell.
                for block in &mut markup.blocks {
                    block.align.get_or_insert_with(|| "justify".to_owned());
                }
            }
            row.cells.push(TableCell {
                markup,
                align,
                vertical_align: css_property(&attributes, "vertical-align")
                    .or_else(|| attribute_value(&attributes, "valign").map(str::to_owned))
                    .or_else(|| css_property(&row_attributes, "vertical-align"))
                    .or_else(|| attribute_value(&row_attributes, "valign").map(str::to_owned)),
                span: attribute_value(&attributes, "colspan")
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, MAX_TABLE_COLUMNS),
                background: box_color(&attributes).or(open.row_background),
                borders: css_borders(&attributes, &cell_base),
                width: width
                    .as_deref()
                    .filter(|width| !width.ends_with('%'))
                    .and_then(|width| css_length(width, cell_base.run.font_size))
                    .filter(|width| *width > 0.0),
                percent: width
                    .as_deref()
                    .and_then(|width| width.strip_suffix('%')?.trim().parse::<f64>().ok())
                    .filter(|percent| *percent > 0.0 && percent.is_finite()),
            });
        }
    };
    let mut index = 0usize;
    while let Some(offset) = body[index..].find('<') {
        let tag_start = index + offset;
        let Some(length) = body[tag_start..].find('>') else {
            break;
        };
        let tag = &body[tag_start + 1..tag_start + length];
        let after = tag_start + length + 1;
        let closing = tag.starts_with('/');
        let name = tag_name(tag);
        match name.as_str() {
            "tr" => {
                close(&mut open_cell, &mut rows, tag_start);
                if !closing {
                    if rows.len() >= MAX_TABLE_ROWS {
                        return None;
                    }
                    let attributes = html_attributes(tag);
                    rows.push(Row {
                        border: css_border(&attributes, &base),
                        ..Row::default()
                    });
                    row_background = box_color(&attributes);
                    row_tag = Some(tag);
                }
            }
            "td" | "th" => {
                close(&mut open_cell, &mut rows, tag_start);
                if !closing {
                    open_cell = Some(OpenCell {
                        tag,
                        from: after,
                        row_background: row_background.clone(),
                        row: row_tag,
                    });
                }
            }
            // A table inside a cell is part of that cell.
            "table" if !closing => {
                index = after + table_ends.get(&after)? - after + 1;
                continue;
            }
            "tbody" | "thead" | "tfoot" => close(&mut open_cell, &mut rows, tag_start),
            _ => {}
        }
        index = after;
    }
    close(&mut open_cell, &mut rows, body.len());
    rows.retain(|row| !row.cells.is_empty());
    let columns = rows
        .iter()
        .map(|row| row.cells.iter().map(|cell| cell.span).sum::<usize>())
        .max()?;
    if columns == 0 || columns > MAX_TABLE_COLUMNS {
        return None;
    }
    Some(Table {
        rows,
        border,
        padding,
        spacing,
        collapse,
        full_width,
        full_height,
        background: box_color(&table_attributes),
        base,
    })
}

/// A cell in its place, from the table's corner.
struct PlacedCell {
    rect: Rect,
    /// The box its lines are aligned in.
    area: Rect,
    layout: Layout,
    align: Option<String>,
    background: Option<String>,
    borders: [Option<Border>; 4],
}

/// The table's own rules round one cell.
struct Rules {
    rect: Rect,
    /// Whether there is one at the top, right, bottom and left.
    sides: [bool; 4],
    /// The colour they take from their row's border.
    color: Option<String>,
}

/// A table with its columns and rows sized.
pub(super) struct TableLayout {
    pub(super) width: f64,
    pub(super) height: f64,
    background: Option<String>,
    /// Whether neighbouring cells share their borders.
    collapse: bool,
    /// The thickness of the frame round separate cells.
    frame: Option<f64>,
    rules: Vec<Rules>,
    /// The borders of the rows.
    outlines: Vec<(Rect, Border)>,
    cells: Vec<PlacedCell>,
}

/// Shares `full` out between columns as a browser does. Every column first
/// gets the width of its longest word. What is left goes to the columns that
/// ask for a percentage, then to those of a set width, then to the others, each
/// kind up to what it asks for, and anything over to the most flexible kind.
fn share_width(
    widths: &mut [f64],
    least: &[f64],
    percents: &[Option<f64>],
    fixed: &[bool],
    full: f64,
) {
    let kind = |column: usize| match percents[column] {
        Some(_) => 0,
        None if fixed[column] => 1,
        None => 2,
    };
    let natural = widths.to_vec();
    let asked = |column: usize| {
        percents[column]
            .map_or(natural[column], |percent| full * percent / 100.0)
            .max(least[column])
    };
    widths.copy_from_slice(least);
    for step in 0..3 {
        let wanted: f64 = (0..widths.len())
            .filter(|&column| kind(column) == step)
            .map(|column| asked(column) - least[column])
            .sum();
        let left = full - widths.iter().sum::<f64>();
        let part = if wanted > 0.0 {
            (left / wanted).clamp(0.0, 1.0)
        } else {
            0.0
        };
        for (column, width) in widths.iter_mut().enumerate() {
            if kind(column) == step {
                *width += (asked(column) - least[column]) * part;
            }
        }
    }
    let left = full - widths.iter().sum::<f64>();
    let flexible = (0..widths.len()).map(kind).max().unwrap_or(0);
    let weight = |column: usize| {
        if kind(column) == flexible {
            percents[column].unwrap_or(natural[column])
        } else {
            0.0
        }
    };
    let whole: f64 = (0..widths.len()).map(weight).sum();
    if left > 0.0 && whole > 0.0 {
        for (column, width) in widths.iter_mut().enumerate() {
            *width += left * weight(column) / whole;
        }
    }
}

/// The percentage of the table's width each column asks for, and which columns
/// have a set width. A cell across several columns hands what its columns do
/// not ask for themselves to those that ask for none.
fn asked_columns(table: &Table, natural: &[f64]) -> (Vec<Option<f64>>, Vec<bool>) {
    let columns = natural.len();
    let mut percents = vec![None::<f64>; columns];
    let mut fixed = vec![false; columns];
    let mut across = Vec::new();
    for row in &table.rows {
        let mut column = 0;
        for cell in &row.cells {
            let end = (column + cell.span).min(columns);
            if cell.span == 1 && column < columns {
                fixed[column] |= cell.width.is_some();
                if cell.percent > percents[column] {
                    percents[column] = cell.percent;
                }
            } else if let Some(percent) = cell.percent
                && column < end
            {
                across.push((column..end, percent));
            }
            column = end;
        }
    }
    across.sort_by_key(|(range, _)| range.len());
    for (range, percent) in across {
        let given: f64 = percents[range.clone()].iter().flatten().sum();
        let open: Vec<usize> = range.filter(|&at| percents[at].is_none()).collect();
        let whole: f64 = open.iter().map(|&at| natural[at]).sum();
        for &at in &open {
            let share = if whole > 0.0 {
                natural[at] / whole
            } else {
                1.0 / open.len() as f64
            };
            percents[at] = Some((percent - given) * share).filter(|percent| *percent > 0.0);
        }
    }
    // Past a hundred per cent nothing is left to ask for.
    let mut left = 100.0;
    for percent in percents.iter_mut().flatten() {
        *percent = percent.min(left);
        left -= *percent;
    }
    (percents, fixed)
}

/// Sizes a table: its columns as wide as their content, or as `room` makes
/// them.
pub(super) fn lay_out_table(table: &Table, room: Room) -> TableLayout {
    let columns = table
        .rows
        .iter()
        .map(|row| row.cells.iter().map(|cell| cell.span).sum::<usize>())
        .max()
        .unwrap_or(1);
    // A rule between cells: one shared line when the borders collapse, each
    // cell's own line otherwise.
    let cell_rule = if table.border > 0.0 { 1.0 } else { 0.0 };
    let edges = |cell: &TableCell| {
        // A side of its own replaces the rule there.
        let share = if table.collapse { 0.5 } else { 1.0 };
        [0, 1, 2, 3].map(|side| {
            let own = cell.borders[side].as_ref();
            own.map_or(cell_rule, |border| border.width) * share
        })
    };
    // What a cell's padding and borders add to its width and its height.
    let beside = |cell: &TableCell| {
        let [_, right, _, left] = edges(cell);
        2.0 * table.padding + left + right
    };
    let above = |cell: &TableCell| {
        let [top, _, bottom, _] = edges(cell);
        2.0 * table.padding + top + bottom
    };
    // How wide the columns are when each cell takes this much width for its
    // content, a cell spanning several widening them evenly.
    let column_widths = |content: &dyn Fn(&TableCell) -> f64| {
        let mut widths = vec![0.0f64; columns];
        let boxed = |cell: &TableCell| content(cell) + beside(cell);
        for row in &table.rows {
            let mut column = 0;
            for table_cell in &row.cells {
                if table_cell.span == 1 && column < columns {
                    widths[column] = widths[column].max(boxed(table_cell));
                }
                column += table_cell.span;
            }
        }
        for row in &table.rows {
            let mut column = 0;
            for table_cell in &row.cells {
                let end = (column + table_cell.span).min(columns);
                if table_cell.span > 1 && column < end {
                    let have = widths[column..end].iter().sum::<f64>()
                        + table.spacing * (end - column - 1) as f64;
                    let share = (boxed(table_cell) - have) / (end - column) as f64;
                    if share > 0.0 {
                        for width in &mut widths[column..end] {
                            *width += share;
                        }
                    }
                }
                column = end;
            }
        }
        widths
    };
    // A cell would be as wide as its longest line, or as its `width` says.
    let mut widths = column_widths(&|cell| {
        let longest = |width| lay_out(&cell.markup, width).width;
        match cell.width {
            Some(width) => longest(Room::wrapping(0.0)).max(width),
            None => longest(Room::default()),
        }
    });
    let frame = if table.collapse {
        cell_rule / 2.0
    } else {
        table.border
    };
    let gaps = |count: usize| table.spacing * (count as f64 + 1.0) + 2.0 * frame;
    let natural_width = widths.iter().sum::<f64>() + gaps(columns);
    let natural = widths.clone();
    // Where the label wraps and the table is too wide for it, the columns
    // give way as far as their longest words let them, each by its share of
    // what there is to give.
    if let Some(available) = room.wrap
        && natural_width > available
    {
        let least = column_widths(&|cell| lay_out(&cell.markup, Room::wrapping(0.0)).width);
        let slack: f64 = widths
            .iter()
            .zip(&least)
            .map(|(most, least)| most - least)
            .sum();
        if slack > 0.0 {
            let given = ((natural_width - available) / slack).min(1.0);
            for (width, least) in widths.iter_mut().zip(&least) {
                *width -= (*width - least) * given;
            }
        }
    }
    let (percents, fixed) = asked_columns(table, &natural);
    if let Some((full, _)) = room.fill
        && table.full_width
        && (percents.iter().any(Option::is_some) || fixed.contains(&true))
    {
        let least = column_widths(&|cell| lay_out(&cell.markup, Room::wrapping(0.0)).width);
        widths = natural;
        share_width(&mut widths, &least, &percents, &fixed, full - gaps(columns));
    } else if let Some((full, _)) = room.fill
        && table.full_width
        && natural_width < full
        && natural_width > 0.0
    {
        let content: f64 = widths.iter().sum();
        let extra = full - natural_width;
        for width in &mut widths {
            *width += if content > 0.0 {
                extra * *width / content
            } else {
                extra / columns as f64
            };
        }
    }
    // Each cell's lines, broken to the width its columns came to.
    let laid: Vec<Vec<Layout>> = table
        .rows
        .iter()
        .map(|row| {
            let mut column = 0;
            row.cells
                .iter()
                .map(|cell| {
                    let end = (column + cell.span).min(columns);
                    let width = widths[column.min(end)..end].iter().sum::<f64>()
                        + table.spacing * end.saturating_sub(column + 1) as f64
                        - beside(cell);
                    column = end;
                    // The slack keeps rounding from breaking a line that fits.
                    lay_out(
                        &cell.markup,
                        Room {
                            wrap: room.wrap.map(|_| width + 0.01),
                            fill: None,
                        },
                    )
                })
                .collect()
        })
        .collect();
    let empty = table.base.leading.pixels(table.base.run.font_size);
    let mut heights: Vec<f64> = laid
        .iter()
        .zip(&table.rows)
        .map(|(layouts, cells)| {
            layouts
                .iter()
                .zip(&cells.cells)
                .map(|(layout, cell)| {
                    let content = if layout.height > 0.0 {
                        layout.height
                    } else {
                        empty
                    };
                    content + above(cell)
                })
                .fold(0.0, f64::max)
        })
        .collect();
    let natural_height = heights.iter().sum::<f64>() + gaps(heights.len());
    if let Some((_, full)) = room.fill
        && table.full_height
        && natural_height < full
        && !heights.is_empty()
    {
        let extra = (full - natural_height) / heights.len() as f64;
        for height in &mut heights {
            *height += extra;
        }
    }
    let mut placed = TableLayout {
        width: widths.iter().sum::<f64>() + gaps(columns),
        height: heights.iter().sum::<f64>() + gaps(heights.len()),
        background: table.background.clone(),
        collapse: table.collapse,
        frame: (!table.collapse && table.border > 0.0).then_some(table.border),
        rules: Vec::new(),
        outlines: Vec::new(),
        cells: Vec::new(),
    };
    let mut row_top = frame + table.spacing;
    for ((row, cells), row_height) in table.rows.iter().zip(laid).zip(&heights) {
        let mut column = 0usize;
        let mut cell_left = frame + table.spacing;
        for (table_cell, layout) in row.cells.iter().zip(cells) {
            let span_end = (column + table_cell.span).min(columns);
            let width: f64 = widths[column.min(columns)..span_end].iter().sum::<f64>()
                + table.spacing * (span_end.saturating_sub(column + 1)) as f64;
            let rect = Rect {
                x: cell_left,
                y: row_top,
                width,
                height: *row_height,
            };
            let ruled = [0, 1, 2, 3].map(|side| table_cell.borders[side].is_none());
            if cell_rule > 0.0 && ruled.contains(&true) {
                placed.rules.push(Rules {
                    rect: if table.collapse {
                        rect
                    } else {
                        rect.grow(-0.5)
                    },
                    sides: ruled,
                    color: row.border.as_ref().map(|border| border.color.clone()),
                });
            }
            let [top, right, bottom, left] = edges(table_cell).map(|edge| edge + table.padding);
            let inside = Rect {
                x: rect.x + left,
                y: rect.y + top,
                width: rect.width - left - right,
                height: rect.height - top - bottom,
            };
            // Cells centre their content vertically unless they say otherwise,
            // as a browser's do.
            let y = match table_cell.vertical_align.as_deref() {
                Some("top" | "baseline") => inside.y,
                Some("bottom") => inside.bottom() - layout.height,
                _ => inside.center().1 - layout.height / 2.0,
            };
            placed.cells.push(PlacedCell {
                rect,
                area: Rect { y, ..inside },
                layout,
                align: table_cell.align.clone(),
                background: table_cell.background.clone(),
                borders: table_cell.borders.clone(),
            });
            cell_left += width + table.spacing;
            column = span_end;
        }
        if let Some(border) = row.border.as_ref().filter(|_| table.collapse) {
            // The table's edge takes in half of the lines round it.
            let edge = frame.max(border.width / 2.0);
            let top = row_top.max(edge);
            let bottom = (row_top + *row_height).min(placed.height - edge);
            let area = Rect {
                x: edge,
                y: top,
                width: placed.width - 2.0 * edge,
                height: bottom - top,
            };
            placed.outlines.push((area, border.clone()));
        }
        row_top += row_height + table.spacing;
    }
    placed
}

/// A colour with its channels taken down to `shade` of themselves.
fn shaded(color: &str, shade: f64) -> String {
    let channel = |at: usize| {
        let value = color
            .get(at..at + 2)
            .and_then(|digits| u8::from_str_radix(digits, 16).ok())
            .unwrap_or(0);
        (f64::from(value) * shade).round() as u8
    };
    format!("#{:02X}{:02X}{:02X}", channel(1), channel(3), channel(5))
}

/// The two halves of a line round a box: its left and top sides, and its right
/// and bottom ones.
fn halves(rect: Rect) -> [String; 2] {
    let (left, top, right, bottom) = (rect.x, rect.y, rect.right(), rect.bottom());
    [
        polyline_path(&[(left, bottom), (left, top), (right, top)]),
        polyline_path(&[(right, top), (right, bottom), (left, bottom)]),
    ]
}

/// The chosen sides of a box, of its top, right, bottom and left. Sides that
/// meet are one line.
fn sides_path(rect: Rect, sides: [bool; 4]) -> String {
    let [first, second] = halves(rect);
    let (left, top, right, bottom) = (rect.x, rect.y, rect.right(), rect.bottom());
    match sides {
        [true, true, true, true] => return rectangle_path(rect),
        [true, false, false, true] => return first,
        [false, true, true, false] => return second,
        _ => {}
    }
    [
        ((left, top), (right, top)),
        ((right, top), (right, bottom)),
        ((left, bottom), (right, bottom)),
        ((left, top), (left, bottom)),
    ]
    .into_iter()
    .zip(sides)
    .filter(|(_, shown)| *shown)
    .map(|((from, to), _)| line_path(from, to))
    .collect::<Vec<_>>()
    .join(" ")
}

/// The lines of a cell's own borders: one rectangle when all four sides are
/// alike, and a line for each side it has otherwise. Collapsed borders are
/// shared, half on each side of the cell's edge.
fn cell_borders(
    rect: Rect,
    borders: &[Option<Border>; 4],
    collapse: bool,
) -> Vec<(String, Border)> {
    let inset = |border: &Border| if collapse { 0.0 } else { border.width / 2.0 };
    if let [Some(first), rest @ ..] = borders
        && first.width > 0.0
        && rest.iter().all(|side| side.as_ref() == Some(first))
    {
        return vec![(rectangle_path(rect.grow(-inset(first))), first.clone())];
    }
    borders
        .iter()
        .enumerate()
        .filter_map(|(side, border)| {
            let border = border.as_ref().filter(|border| border.width > 0.0)?;
            let inset = inset(border);
            let (from, to) = match side {
                0 => ((rect.x, rect.y + inset), (rect.right(), rect.y + inset)),
                1 => (
                    (rect.right() - inset, rect.y),
                    (rect.right() - inset, rect.bottom()),
                ),
                2 => (
                    (rect.x, rect.bottom() - inset),
                    (rect.right(), rect.bottom() - inset),
                ),
                _ => ((rect.x + inset, rect.y), (rect.x + inset, rect.bottom())),
            };
            Some((line_path(from, to), border.clone()))
        })
        .collect()
}

/// Draws a sized table with its corner at that of the placement's area.
pub(super) fn draw_table(
    table: TableLayout,
    placement: &Placement<'_>,
    count: &mut Count,
    nodes: &mut Vec<Node>,
) {
    let (left, top) = (placement.area.x, placement.area.y);
    let moved = |rect: Rect| Rect {
        x: rect.x + left,
        y: rect.y + top,
        ..rect
    };
    let block = moved(Rect {
        width: table.width,
        height: table.height,
        ..Rect::default()
    });
    // The first table of a label has the plain name.
    let name = match count.tables {
        0 => "label-table".to_owned(),
        number => format!("label-table-{number}"),
    };
    count.tables += 1;
    let path = |part: &str, d: String, fill: Paint, stroke: Stroke| Node::Path {
        id: format!("drawio-{}-{name}{part}", placement.cell.id),
        d,
        fill_rule: "nonzero".into(),
        fill,
        stroke,
        transform: placement.transform,
        clip_id: placement.clip.clone(),
        meta: SourceMeta {
            kind: "drawio-label-table".into(),
            source_id: placement.cell.id.clone(),
            ..SourceMeta::default()
        },
    };
    let rule = |color: &str, width: f64| Stroke {
        paint: Paint::solid(color),
        width,
        ..Stroke::default()
    };
    if let Some(color) = table.background {
        nodes.push(path(
            "-fill",
            rectangle_path(block),
            Paint::solid(color),
            Stroke::default(),
        ));
    }
    if let Some(border) = table.frame {
        // The frame is raised: light at the left and top.
        let [first, second] = halves(block.grow(-border / 2.0));
        nodes.push(path(
            "-frame",
            first,
            Paint::None,
            rule(TABLE_FRAME, border),
        ));
        nodes.push(path(
            "-frame-1",
            second,
            Paint::None,
            rule(SEPARATE_RULE, border),
        ));
    }
    for (index, cell) in table.cells.iter().enumerate() {
        if let Some(color) = &cell.background {
            nodes.push(path(
                &format!("-cell-{index}"),
                rectangle_path(moved(cell.rect)),
                Paint::solid(color.clone()),
                Stroke::default(),
            ));
        }
    }
    // Where borders are shared, a row's wins over the table's rules, and a
    // cell's own over both. Each rule is inset: where the cells stand apart its
    // left and top are dark and the other two sides light, and where they meet
    // the two run together.
    let mut lines: Vec<(String, Vec<String>)> = Vec::new();
    for rules in &table.rules {
        let rect = moved(rules.rect);
        let color = rules.color.as_deref();
        let parts = if table.collapse {
            let color = color.map_or_else(
                || COLLAPSED_RULE.to_owned(),
                |color| shaded(color, (1.0 + INSET_SHADE) / 2.0),
            );
            vec![(color, sides_path(rect, rules.sides))]
        } else {
            let (dark, light) = match color {
                Some(color) => (shaded(color, INSET_SHADE), color.to_owned()),
                None => (SEPARATE_RULE.to_owned(), TABLE_FRAME.to_owned()),
            };
            let [top, right, bottom, left] = rules.sides;
            vec![
                (dark, sides_path(rect, [top, false, false, left])),
                (light, sides_path(rect, [false, right, bottom, false])),
            ]
        };
        for (color, d) in parts.into_iter().filter(|(_, d)| !d.is_empty()) {
            match lines.iter_mut().find(|(known, _)| *known == color) {
                Some((_, paths)) => paths.push(d),
                None => lines.push((color, vec![d])),
            }
        }
    }
    for (index, (color, paths)) in lines.into_iter().enumerate() {
        let part = match index {
            0 => String::new(),
            _ => format!("-rule-{index}"),
        };
        nodes.push(path(&part, paths.join(" "), Paint::None, rule(&color, 1.0)));
    }
    for (index, (rect, border)) in table.outlines.iter().enumerate() {
        nodes.push(path(
            &format!("-row-{index}"),
            rectangle_path(moved(*rect)),
            Paint::None,
            rule(&border.color, border.width),
        ));
    }
    for (index, cell) in table.cells.iter().enumerate() {
        for (part, (d, border)) in cell_borders(moved(cell.rect), &cell.borders, table.collapse)
            .into_iter()
            .enumerate()
        {
            let id = match part {
                0 => format!("-border-{index}"),
                _ => format!("-border-{index}-{part}"),
            };
            nodes.push(path(&id, d, Paint::None, rule(&border.color, border.width)));
        }
    }
    for cell in table.cells {
        draw_lines(
            cell.layout,
            &Placement {
                area: moved(cell.area),
                // A cell without an alignment of its own takes the label's:
                // draw.io sets `text-align` on the label, and a browser's
                // header cells only centre when nothing around them aligns.
                align: cell.align.as_deref().unwrap_or(placement.align),
                clip: placement.clip.clone(),
                ..*placement
            },
            count,
            nodes,
        );
    }
}
