//! Tables found in a drawing: a run of rectangles that tile a grid, each
//! followed by the text drawn inside it, as docsvg draws a Word table and as
//! many other tools draw one. A target with native tables writes such a run
//! as one table instead of one shape and one text box per cell.

use super::scene::{Bounds, Item, Paint, Shape, ShapeKind, TextBlock, TextLine};

/// How far apart two cell edges may be and still be one grid line, in points.
const EDGE_TOLERANCE: f64 = 0.5;
/// How far outside its cell a line of text may start, in points.
const TEXT_TOLERANCE: f64 = 1.0;
/// PowerPoint does not make a table of more rows or columns than this.
const MAX_GRID: usize = 75;
/// The fewest cells that are worth a table.
const MIN_CELLS: usize = 4;

/// One cell of a [`Grid`], with the rows and columns it spans.
pub(crate) struct GridCell<'a> {
    pub row: usize,
    pub column: usize,
    pub rows: usize,
    pub columns: usize,
    pub shape: &'a Shape,
    /// The cell's lines of text, top to bottom.
    pub lines: Vec<&'a TextLine>,
}

/// A table found at the start of a list of items.
pub(crate) struct Grid<'a> {
    /// Column edges, left to right, in page points.
    pub columns: Vec<f64>,
    /// Row edges, top to bottom, in page points.
    pub rows: Vec<f64>,
    /// Cells in row-major order of their top-left corner.
    pub cells: Vec<GridCell<'a>>,
    /// How many of the items the table stands for.
    pub items: usize,
}

/// A cell rectangle: plain, with a solid or no fill and a plain outline or
/// none, so that a table cell draws it the same.
fn cell_shape(item: &Item) -> Option<&Shape> {
    let Item::Shape(shape) = item else {
        return None;
    };
    let plain_fill = matches!(shape.fill, None | Some(Paint::Solid(_)));
    let plain_stroke = shape.stroke.as_ref().is_none_or(|stroke| {
        matches!(stroke.paint, Paint::Solid(_))
            && stroke.dash.is_empty()
            && !stroke.arrow_start
            && !stroke.arrow_end
    });
    (shape.kind == ShapeKind::Rect
        && shape.shadow.is_none()
        && plain_fill
        && plain_stroke
        && shape.bounds.is_valid()
        && (shape.fill.is_some() || shape.stroke.is_some()))
    .then_some(shape)
}

/// Unrotated text whose every line starts inside `bounds`.
fn text_inside<'a>(item: &'a Item, bounds: &Bounds) -> Option<&'a TextBlock> {
    let Item::Text(text) = item else {
        return None;
    };
    let inside = text.rotation.abs() < 0.01
        && text.lines.iter().all(|line| {
            line.origin.x >= bounds.x0 - TEXT_TOLERANCE
                && line.origin.x <= bounds.x1 + TEXT_TOLERANCE
                && line.origin.y > bounds.y0
                && line.origin.y <= bounds.y1 + TEXT_TOLERANCE
        });
    inside.then_some(text)
}

/// Grid lines from the edges of the cells: edges closer than the tolerance
/// are one line, at their mean.
fn grid_lines(mut values: Vec<f64>) -> Vec<f64> {
    values.sort_by(f64::total_cmp);
    let mut lines: Vec<(f64, usize)> = Vec::new();
    for value in values {
        match lines.last_mut() {
            Some((sum, count)) if value - *sum / *count as f64 <= EDGE_TOLERANCE => {
                *sum += value;
                *count += 1;
            }
            _ => lines.push((value, 1)),
        }
    }
    lines
        .into_iter()
        .map(|(sum, count)| sum / count as f64)
        .collect()
}

fn line_index(lines: &[f64], value: f64) -> Option<usize> {
    lines
        .iter()
        .position(|line| (line - value).abs() <= EDGE_TOLERANCE)
}

/// The table the cells make, if they tile a grid of at least two rows and two
/// columns, every slot covered exactly once.
fn tile<'a>(cells: &[(&'a Shape, Vec<&'a TextLine>)], items: usize) -> Option<Grid<'a>> {
    if cells.len() < MIN_CELLS {
        return None;
    }
    let columns = grid_lines(
        cells
            .iter()
            .flat_map(|(shape, _)| [shape.bounds.x0, shape.bounds.x1])
            .collect(),
    );
    let rows = grid_lines(
        cells
            .iter()
            .flat_map(|(shape, _)| [shape.bounds.y0, shape.bounds.y1])
            .collect(),
    );
    let (width, height) = (columns.len().checked_sub(1)?, rows.len().checked_sub(1)?);
    if !(2..=MAX_GRID).contains(&width) || !(2..=MAX_GRID).contains(&height) {
        return None;
    }
    let mut covered = vec![false; width * height];
    let mut grid = Vec::with_capacity(cells.len());
    for (shape, lines) in cells {
        let bounds = shape.bounds;
        let (column, end_column) = (
            line_index(&columns, bounds.x0)?,
            line_index(&columns, bounds.x1)?,
        );
        let (row, end_row) = (line_index(&rows, bounds.y0)?, line_index(&rows, bounds.y1)?);
        if end_column <= column || end_row <= row {
            return None;
        }
        for slot_row in row..end_row {
            for slot_column in column..end_column {
                let slot = &mut covered[slot_row * width + slot_column];
                if *slot {
                    return None;
                }
                *slot = true;
            }
        }
        grid.push(GridCell {
            row,
            column,
            rows: end_row - row,
            columns: end_column - column,
            shape,
            lines: lines.clone(),
        });
    }
    if !covered.iter().all(|slot| *slot) {
        return None;
    }
    grid.sort_by_key(|cell| (cell.row, cell.column));
    Some(Grid {
        columns,
        rows,
        cells: grid,
        items,
    })
}

/// The table at the start of `items`, if the items there are cell
/// rectangles, each followed by the text inside it, that tile a grid. Items
/// after the table are left alone; if the run of cells does not tile a grid,
/// the longest start of it that does is taken.
pub(crate) fn find(items: &[Item]) -> Option<Grid<'_>> {
    let mut cells: Vec<(&Shape, Vec<&TextLine>)> = Vec::new();
    // The item count after each cell and its text.
    let mut ends = Vec::new();
    let mut index = 0;
    while index < items.len() && cells.len() < MAX_GRID * MAX_GRID {
        let Some(shape) = cell_shape(&items[index]) else {
            break;
        };
        index += 1;
        let mut lines = Vec::new();
        while let Some(text) = items
            .get(index)
            .and_then(|item| text_inside(item, &shape.bounds))
        {
            lines.extend(text.lines.iter());
            index += 1;
        }
        lines.sort_by(|a, b| a.origin.y.total_cmp(&b.origin.y));
        cells.push((shape, lines));
        ends.push(index);
    }
    // Cells that tile their bounds cover its area exactly, which rules most
    // starts out before the grid is worked out.
    let mut bounds = Bounds::EMPTY;
    let mut area = 0.0;
    let mut slack = 0.0;
    let mut candidates = Vec::new();
    for (count, (shape, _)) in cells.iter().enumerate() {
        bounds.union(&shape.bounds);
        area += shape.bounds.width() * shape.bounds.height();
        slack += EDGE_TOLERANCE * 2.0 * (shape.bounds.width() + shape.bounds.height());
        if (bounds.width() * bounds.height() - area).abs() <= slack {
            candidates.push(count + 1);
        }
    }
    candidates
        .into_iter()
        .rev()
        .filter(|count| *count >= MIN_CELLS)
        .find_map(|count| tile(&cells[..count], ends[count - 1]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reverse::scene::{Anchor, Point, Rgba, Segment, Shift, TextRun};

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Item {
        Item::Shape(Shape {
            id: None,
            kind: ShapeKind::Rect,
            segments: vec![
                Segment::Move(Point { x: x0, y: y0 }),
                Segment::Line(Point { x: x1, y: y0 }),
                Segment::Line(Point { x: x1, y: y1 }),
                Segment::Line(Point { x: x0, y: y1 }),
                Segment::Close,
            ],
            bounds: Bounds { x0, y0, x1, y1 },
            fill: Some(Paint::Solid(Rgba {
                r: 255,
                g: 255,
                b: 255,
                a: 1.0,
            })),
            stroke: None,
            shadow: None,
        })
    }

    fn text(x: f64, y: f64, value: &str) -> Item {
        Item::Text(TextBlock {
            id: None,
            lines: vec![TextLine {
                origin: Point { x, y },
                anchor: Anchor::Start,
                runs: vec![TextRun {
                    text: value.into(),
                    family: "Arial".into(),
                    size: 10.0,
                    bold: false,
                    italic: false,
                    underline: false,
                    strike: false,
                    color: Rgba {
                        r: 0,
                        g: 0,
                        b: 0,
                        a: 1.0,
                    },
                    shift: Shift::Baseline,
                }],
            }],
            rotation: 0.0,
            source: 0..0,
        })
    }

    #[test]
    fn finds_a_grid_of_cells_with_their_text_and_stops_after_it() {
        let items = vec![
            rect(0.0, 0.0, 50.0, 20.0),
            text(4.0, 14.0, "a"),
            rect(50.0, 0.0, 120.0, 20.0),
            text(54.0, 14.0, "b"),
            rect(0.0, 20.0, 120.0, 40.0),
            text(4.0, 34.0, "merged"),
            rect(0.0, 40.0, 50.0, 60.0),
            rect(50.2, 40.0, 120.0, 60.0),
            text(54.0, 54.0, "d"),
            // A box after the table, apart from it.
            rect(200.0, 0.0, 260.0, 30.0),
            text(204.0, 14.0, "later"),
        ];
        let grid = find(&items).expect("a table");
        assert_eq!(grid.items, 9);
        assert_eq!(grid.columns.len(), 3);
        assert_eq!(grid.rows.len(), 4);
        let merged = &grid.cells[2];
        assert_eq!((merged.row, merged.column, merged.columns), (1, 0, 2));
        assert_eq!(merged.lines[0].runs[0].text, "merged");
        assert!(grid.cells[3].lines.is_empty());
    }

    #[test]
    fn leaves_boxes_that_do_not_tile_a_grid() {
        let items = vec![
            rect(0.0, 0.0, 50.0, 20.0),
            rect(60.0, 0.0, 110.0, 20.0),
            rect(0.0, 30.0, 50.0, 50.0),
            rect(60.0, 30.0, 110.0, 50.0),
        ];
        assert!(find(&items).is_none());
        let one_row = vec![
            rect(0.0, 0.0, 50.0, 20.0),
            rect(50.0, 0.0, 100.0, 20.0),
            rect(100.0, 0.0, 150.0, 20.0),
            rect(150.0, 0.0, 200.0, 20.0),
        ];
        assert!(find(&one_row).is_none());
    }
}
