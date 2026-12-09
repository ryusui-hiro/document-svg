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
/// The colour a browser gives the rules of `border="1"`.
const TABLE_RULE: &str = "#808080";

struct TableCell {
    runs: Vec<TextRun>,
    aligns: Vec<Option<String>>,
    align: Option<String>,
    span: usize,
}

/// A cell's lines with their own alignment, and its natural width and height.
type LaidCell = (Vec<(Vec<TextRun>, Option<String>)>, f64, f64);

struct Table {
    rows: Vec<Vec<TableCell>>,
    border: f64,
    padding: f64,
    spacing: f64,
    collapse: bool,
    full_width: bool,
    full_height: bool,
}

/// The value of a CSS property in a tag's `style` attribute.
fn css_property(attributes: &[(String, String)], property: &str) -> Option<String> {
    let style = attributes
        .iter()
        .find(|(name, _)| name == "style")
        .map(|(_, value)| value.as_str())?;
    style.split(';').find_map(|declaration| {
        let (name, value) = declaration.split_once(':')?;
        (name.trim().eq_ignore_ascii_case(property)).then(|| value.trim().to_ascii_lowercase())
    })
}

fn attribute_value<'a>(attributes: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attributes
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.trim())
}

fn tag_name(tag: &str) -> String {
    tag.trim_start_matches('/')
        .split(|character: char| character.is_whitespace() || character == '/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// The one table a label consists of, or `None` when the label holds text
/// outside it, a table inside a table, or nothing that parses as rows.
fn parse_table(label: &str, base: &TextRun) -> Option<Table> {
    let lower = label.to_ascii_lowercase();
    let start = lower.find("<table")?;
    let end = lower.rfind("</table>")?;
    if lower[start + 6..]
        .find("<table")
        .is_some_and(|nested| start + 6 + nested < end)
    {
        return None;
    }
    let outside = format!("{}{}", &label[..start], &label[end + 8..]);
    let (outside_runs, _) = html_label(&outside, base);
    if outside_runs.iter().any(|run| !run.text.trim().is_empty()) {
        return None;
    }
    let open_end = start + label[start..].find('>')?;
    let table_attributes = html_attributes(&label[start + 1..open_end]);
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
    let mut table_base = base.clone();
    apply_inline_style(&label[start + 1..open_end], &mut table_base);
    let base = &table_base;
    let body = &label[open_end + 1..end];
    let mut rows: Vec<Vec<TableCell>> = Vec::new();
    // The cell being read: its opening tag's facts and where its HTML starts.
    let mut open_cell: Option<(bool, Option<String>, usize, usize, usize)> = None;
    let close = |open_cell: &mut Option<(bool, Option<String>, usize, usize, usize)>,
                 rows: &mut Vec<Vec<TableCell>>,
                 until: usize| {
        if let Some((header, align, span, from, tag_end)) = open_cell.take() {
            let mut cell_base = base.clone();
            if header {
                cell_base.bold = true;
            }
            apply_inline_style(
                &body[tag_end..from.saturating_sub(1).max(tag_end)],
                &mut cell_base,
            );
            let (runs, aligns) = html_label(&body[from..until], &cell_base);
            if rows.is_empty() {
                rows.push(Vec::new());
            }
            if let Some(row) = rows.last_mut() {
                row.push(TableCell {
                    runs,
                    aligns,
                    align,
                    span,
                });
            }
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
                    rows.push(Vec::new());
                }
            }
            "td" | "th" => {
                close(&mut open_cell, &mut rows, tag_start);
                if !closing {
                    let attributes = html_attributes(tag);
                    let align = attribute_value(&attributes, "align")
                        .map(str::to_ascii_lowercase)
                        .or_else(|| css_property(&attributes, "text-align"));
                    let span = attribute_value(&attributes, "colspan")
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, MAX_TABLE_COLUMNS);
                    open_cell = Some((name == "th", align, span, after, tag_start + 1));
                }
            }
            "tbody" | "thead" | "tfoot" => close(&mut open_cell, &mut rows, tag_start),
            _ => {}
        }
        index = after;
    }
    close(&mut open_cell, &mut rows, body.len());
    rows.retain(|row| !row.is_empty());
    let columns = rows
        .iter()
        .map(|row| row.iter().map(|cell| cell.span).sum::<usize>())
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
    })
}

/// Draws a label that is one HTML table. Returns false, drawing nothing,
/// when the label is not one the table layout handles.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_table_label(
    cell: &Cell,
    base: &TextRun,
    box_rect: Rect,
    insets: (f64, f64, f64, f64),
    rotation: f64,
    nodes: &mut Vec<Node>,
    bounds: &mut Option<Rect>,
) -> bool {
    let Some(table) = parse_table(&cell.label, base) else {
        return false;
    };
    let style = &cell.style;
    let (left, right, top, bottom) = insets;
    // Each cell's lines, unwrapped: a cell is as wide as its longest line.
    let laid: Vec<Vec<LaidCell>> = table
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| {
                    let lines: Vec<_> = wrap_paragraphs(&cell.runs, f64::MAX, false)
                        .into_iter()
                        .filter(|(line, _)| !line.is_empty())
                        .map(|(line, paragraph)| {
                            let align = cell.aligns.get(paragraph).cloned().flatten();
                            (line, align)
                        })
                        .collect();
                    let width = lines
                        .iter()
                        .map(|(line, _)| line_width(line))
                        .fold(0.0, f64::max);
                    let height = if lines.is_empty() {
                        base.font_size * LINE_HEIGHT
                    } else {
                        lines
                            .iter()
                            .map(|(line, _)| line_height(line, base.font_size) * LINE_HEIGHT)
                            .sum()
                    };
                    (lines, width, height)
                })
                .collect()
        })
        .collect();
    let columns = table
        .rows
        .iter()
        .map(|row| row.iter().map(|cell| cell.span).sum::<usize>())
        .max()
        .unwrap_or(1);
    // A rule between cells: one shared line when the borders collapse, each
    // cell's own line otherwise.
    let cell_rule = if table.border > 0.0 { 1.0 } else { 0.0 };
    let edge = if table.collapse {
        cell_rule / 2.0
    } else {
        cell_rule
    };
    let mut widths = vec![0.0f64; columns];
    for (row, sizes) in table.rows.iter().zip(&laid) {
        let mut column = 0;
        for (table_cell, (_, width, _)) in row.iter().zip(sizes) {
            if table_cell.span == 1 && column < columns {
                widths[column] = widths[column].max(width + 2.0 * (table.padding + edge));
            }
            column += table_cell.span;
        }
    }
    // A cell spanning several columns widens them evenly when they are too
    // narrow for it together.
    for (row, sizes) in table.rows.iter().zip(&laid) {
        let mut column = 0;
        for (table_cell, (_, width, _)) in row.iter().zip(sizes) {
            let end = (column + table_cell.span).min(columns);
            if table_cell.span > 1 && column < end {
                let needed = width + 2.0 * (table.padding + edge);
                let have = widths[column..end].iter().sum::<f64>()
                    + table.spacing * (end - column - 1) as f64;
                if needed > have {
                    let share = (needed - have) / (end - column) as f64;
                    for width in &mut widths[column..end] {
                        *width += share;
                    }
                }
            }
            column = end;
        }
    }
    let mut heights: Vec<f64> = laid
        .iter()
        .map(|sizes| {
            sizes
                .iter()
                .map(|(_, _, height)| height + 2.0 * (table.padding + edge))
                .fold(0.0, f64::max)
        })
        .collect();
    let frame = if table.collapse {
        cell_rule / 2.0
    } else {
        table.border
    };
    let gaps = |count: usize| table.spacing * (count as f64 + 1.0) + 2.0 * frame;
    // The box a full-size table fills, a pixel out from the text inset, as
    // draw.io's label box is.
    let area = Rect {
        x: box_rect.x + left - 1.0,
        y: box_rect.y + top - 1.0,
        width: (box_rect.width - left - right + 2.0).max(1.0),
        height: (box_rect.height - top - bottom + 2.0).max(1.0),
    };
    let natural_width = widths.iter().sum::<f64>() + gaps(columns);
    if table.full_width && natural_width < area.width && natural_width > 0.0 {
        let content: f64 = widths.iter().sum();
        let extra = area.width - natural_width;
        for width in &mut widths {
            *width += if content > 0.0 {
                extra * *width / content
            } else {
                extra / columns as f64
            };
        }
    }
    let natural_height = heights.iter().sum::<f64>() + gaps(heights.len());
    if table.full_height && natural_height < area.height && !heights.is_empty() {
        let extra = (area.height - natural_height) / heights.len() as f64;
        for height in &mut heights {
            *height += extra;
        }
    }
    let table_width = widths.iter().sum::<f64>() + gaps(columns);
    let table_height = heights.iter().sum::<f64>() + gaps(heights.len());
    // A table filling the label's box starts at its corner; otherwise it is
    // placed as a block of text would be.
    let fills = style.text("overflow", "visible") == "fill";
    let x = if fills || table.full_width {
        area.x
    } else {
        match style.text("align", "center").as_str() {
            "left" => box_rect.x + left,
            "right" => box_rect.right() - right - table_width,
            _ => box_rect.center().0 - table_width / 2.0,
        }
    };
    let y = if fills || table.full_height {
        area.y
    } else {
        match style.text("verticalalign", "middle").as_str() {
            "top" => box_rect.y + top + 5.0,
            "bottom" => box_rect.bottom() - bottom - table_height,
            _ => box_rect.center().1 - table_height / 2.0,
        }
    };
    let block = Rect {
        x,
        y,
        width: table_width,
        height: table_height,
    };
    let transform = shape_transform(block, rotation, false, false);
    let mut rules = String::new();
    let mut push_rect = |rect: Rect| {
        if !rules.is_empty() {
            rules.push(' ');
        }
        rules.push_str(&rectangle_path(rect));
    };
    if !table.collapse && table.border > 0.0 {
        nodes.push(Node::Path {
            id: format!("drawio-{}-label-table-frame", cell.id),
            d: rectangle_path(Rect {
                x: x + table.border / 2.0,
                y: y + table.border / 2.0,
                width: table_width - table.border,
                height: table_height - table.border,
            }),
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint: Paint::solid(TABLE_RULE),
                width: table.border,
                ..Stroke::default()
            },
            transform,
            clip_id: None,
            meta: SourceMeta {
                kind: "drawio-label-table".into(),
                source_id: cell.id.clone(),
                ..SourceMeta::default()
            },
        });
    }
    let label_align = style.text("align", "center");
    let mut text_index = 0usize;
    let mut row_top = y + frame + table.spacing;
    for ((row, sizes), row_height) in table.rows.iter().zip(&laid).zip(&heights) {
        let mut column = 0usize;
        let mut cell_left = x + frame + table.spacing;
        for (table_cell, (lines, _, content_height)) in row.iter().zip(sizes) {
            let span_end = (column + table_cell.span).min(columns);
            let width: f64 = widths[column.min(columns)..span_end].iter().sum::<f64>()
                + table.spacing * (span_end.saturating_sub(column + 1)) as f64;
            let rect = Rect {
                x: cell_left,
                y: row_top,
                width,
                height: *row_height,
            };
            if cell_rule > 0.0 {
                push_rect(if table.collapse {
                    rect
                } else {
                    Rect {
                        x: rect.x + 0.5,
                        y: rect.y + 0.5,
                        width: (rect.width - 1.0).max(0.0),
                        height: (rect.height - 1.0).max(0.0),
                    }
                });
            }
            let inner_left = rect.x + table.padding + edge;
            let inner_right = rect.right() - table.padding - edge;
            // Cells centre their content vertically, as `vertical-align:
            // middle` does.
            let mut line_top = rect.center().1 - content_height / 2.0;
            for (line, own_align) in lines {
                let size = line_height(line, base.font_size);
                let baseline = line_top + size * (LINE_HEIGHT - 1.0) / 2.0 + size * 0.8;
                line_top += size * LINE_HEIGHT;
                // A cell without an alignment of its own takes the label's:
                // draw.io sets `text-align` on the label, and a browser's
                // header cells only centre when nothing around them aligns.
                let align = own_align
                    .clone()
                    .or_else(|| table_cell.align.clone())
                    .unwrap_or_else(|| label_align.clone());
                let (anchor, text_x) = match align.as_str() {
                    "center" => (TextAnchor::Middle, (inner_left + inner_right) / 2.0),
                    "right" | "end" => (TextAnchor::End, inner_right),
                    _ => (TextAnchor::Start, inner_left),
                };
                nodes.push(Node::Text {
                    id: format!("drawio-{}-label-{text_index}", cell.id),
                    x: text_x,
                    y: baseline,
                    runs: line.clone(),
                    anchor,
                    transform,
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: None,
                    meta: SourceMeta {
                        kind: "drawio-label".into(),
                        source_id: cell.id.clone(),
                        ..SourceMeta::default()
                    },
                });
                text_index += 1;
            }
            cell_left += width + table.spacing;
            column = span_end;
        }
        row_top += row_height + table.spacing;
    }
    if !rules.is_empty() {
        nodes.push(Node::Path {
            id: format!("drawio-{}-label-table", cell.id),
            d: rules,
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint: Paint::solid(TABLE_RULE),
                width: 1.0,
                ..Stroke::default()
            },
            transform,
            clip_id: None,
            meta: SourceMeta {
                kind: "drawio-label-table".into(),
                source_id: cell.id.clone(),
                ..SourceMeta::default()
            },
        });
    }
    extend(bounds, turned_bounds(block, transform));
    true
}
