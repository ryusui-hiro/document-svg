//! What stands around the plot of a chart: its own box, its title and its
//! legend, at the distances that Office keeps, which are those of the PDF
//! files it writes.

use super::look::{ChartLook, Font, LegendLook, Marker, Place, Shape, Words, style_color};
use super::marks::{Box4, Mark, is_drawn, mark, push_box, text, words_node, wrapped};
use super::{BarGrouping, ChartData, ChartKind, LegendPosition, number, path_node, solid};
use crate::ir::{Node, Paint, Stroke, TextAnchor, TextRun};

/// From the edge of the chart to the text of its title.
const TITLE_TOP: f64 = 7.55;
/// From the title to the room of what is below it.
const TITLE_GAP: f64 = 1.45;
/// Between a legend's text and the edge of the chart.
const LEGEND_BOTTOM: f64 = 9.7;
const LEGEND_TOP: f64 = 8.0;
const LEGEND_SIDE: f64 = 10.0;
/// What a row of a legend is taller than its text.
const LEGEND_ROW: f64 = 5.95;
/// The length of the line that stands for a line series.
const LINE_KEY: f64 = 19.2;
const DASHED_KEY: f64 = 25.2;
/// A legend's row sits this far to the right of the middle.
const LEGEND_SHIFT: f64 = 1.77;

/// The room inside a chart, whose parts keep their distances from it as from
/// the edge of a chart without title and legend.
#[derive(Clone, Copy, Debug)]
pub(super) struct Room {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// What a legend shows before a name.
#[derive(Clone, Debug)]
struct Key {
    fill: Paint,
    line: Stroke,
    /// A line, with its marker, in place of a box.
    drawn: bool,
    mark: Option<Mark>,
}

struct Entry {
    key: Key,
    name: String,
}

/// Draws the chart's box, title and legend, and says what room is left.
pub(super) fn render(
    chart: &ChartData,
    look: &ChartLook,
    frame: Box4,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) -> Room {
    let [x, y, width, height] = frame;
    let mut room = Room {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    };
    push_box(
        &look.area.over(&chart.standard_area),
        frame,
        format!("{id_prefix}-box"),
        "chart-box",
        nodes,
    );
    let words = match &look.title {
        Some(title) => Some(title.clone()),
        None if look.automatic_title => Some(Words {
            lines: Vec::new(),
            font: Font {
                size: look.font.size * 1.2,
                bold: true,
                ..look.font.clone()
            },
            place: None,
            overlay: false,
            shape: Shape::default(),
            turn: None,
        }),
        None => None,
    };
    if let Some(mut words) = words {
        if words.lines.is_empty() {
            words.lines = automatic_title(chart, look)
                .map(|name| vec![vec![(words.font.clone(), name)]])
                .unwrap_or_default();
        }
        if !words.lines.is_empty() {
            let bottom = push_title(&words, frame, id_prefix, nodes);
            if !words.overlay && words.place.is_none_or(|place| place.y.is_none()) {
                room.top = bottom + TITLE_GAP;
            }
        }
    }
    if let Some(legend) = &look.legend
        && chart.legend_visible
        && chart.kind != ChartKind::Unsupported
    {
        push_legend(chart, look, legend, frame, &mut room, id_prefix, nodes);
    }
    room
}

/// The words of a title that the file leaves to the application.
fn automatic_title(chart: &ChartData, look: &ChartLook) -> Option<String> {
    let pie = chart.kind == ChartKind::Pie;
    let name = chart
        .series
        .first()
        .map(|series| series.name.trim().to_owned())
        .filter(|name| !name.is_empty() && (pie || chart.series.len() == 1));
    if name.is_some() || look.title.is_none() {
        return name;
    }
    Some(if look.japanese {
        "グラフ タイトル".into()
    } else {
        "Chart Title".into()
    })
}

/// Breaks the lines of a title where they are too long for the chart.
fn broken(words: &Words, room: f64) -> Vec<Vec<(Font, String)>> {
    let mut lines = Vec::new();
    for line in &words.lines {
        let width = line
            .iter()
            .map(|(font, text)| font.width(text))
            .sum::<f64>();
        match line.as_slice() {
            [(font, text)] if width > room => lines.extend(
                wrapped(text, room, font)
                    .0
                    .into_iter()
                    .map(|line| vec![(font.clone(), line)]),
            ),
            _ => lines.push(line.clone()),
        }
    }
    lines
}

/// Writes the title and returns where it ends.
fn push_title(words: &Words, frame: Box4, id_prefix: &str, nodes: &mut Vec<Node>) -> f64 {
    let [x, y, width, height] = frame;
    let lines = broken(words, width * 0.8);
    let widths = lines
        .iter()
        .map(|line| {
            line.iter()
                .map(|(font, text)| font.width(text))
                .sum::<f64>()
        })
        .collect::<Vec<_>>();
    let widest = widths.iter().copied().fold(0.0, f64::max);
    let mut middle = x + width / 2.0;
    let mut top = y + TITLE_TOP;
    if let Some(place) = words.place {
        // The words stand inside the box that is placed.
        if let Some(share) = place.x {
            let moved = share * width;
            middle = if place.absolute[0] {
                x + moved + 4.0 + widest / 2.0
            } else {
                middle + moved
            };
        }
        if let Some(share) = place.y {
            let moved = share * height;
            top = if place.absolute[1] {
                y + moved + 4.0
            } else {
                top + moved
            };
        }
    }
    let reaches = lines
        .iter()
        .map(|line| {
            line.iter()
                .map(|(font, text)| font.reach(text))
                .fold(None, |most: Option<(f64, f64)>, (up, down)| {
                    Some(most.map_or((up, down), |most| (most.0.max(up), most.1.max(down))))
                })
                .unwrap_or_else(|| words.font.reach(""))
        })
        .collect::<Vec<_>>();
    let tall = reaches.iter().map(|(up, down)| up + down).sum::<f64>();
    push_box(
        &words.shape,
        [middle - widest / 2.0 - 4.0, top - 4.0, widest + 8.0, tall + 8.0],
        format!("{id_prefix}-title-box"),
        "chart-title-box",
        nodes,
    );
    let mut baseline = top;
    for (index, (line, (up, down))) in lines.into_iter().zip(reaches).enumerate() {
        baseline += up;
        let runs = line
            .into_iter()
            .filter(|(_, text)| !text.is_empty())
            .map(|(font, text)| font.run(text))
            .collect::<Vec<_>>();
        if !runs.is_empty() {
            nodes.push(words_node(
                if index == 0 {
                    format!("{id_prefix}-title")
                } else {
                    format!("{id_prefix}-title-{index}")
                },
                (middle, baseline),
                runs,
                TextAnchor::Middle,
                0.0,
                "chart-title",
            ));
        }
        baseline += down;
    }
    top + tall
}

/// The colour of a series that has none of its own.
pub(super) fn series_color(chart: &ChartData, look: &ChartLook, position: usize) -> String {
    let index = look
        .series
        .get(position)
        .map_or(position, |series| series.index);
    style_color(&chart.palette, look.style, index, chart.series.len())
}

/// The fill and line of one point: its own, its series', or the style's.
/// `varied` is the number of points where each has a colour of its own.
pub(super) fn point_shape(
    chart: &ChartData,
    look: &ChartLook,
    position: usize,
    point: usize,
    varied: Option<usize>,
) -> Shape {
    let series = look.series.get(position);
    let own = series
        .and_then(|series| series.points.get(&point))
        .map(|(shape, _)| shape.clone())
        .unwrap_or_default();
    let mut shape = series.map_or_else(|| own.clone(), |series| own.over(&series.shape));
    if shape.fill.is_none() {
        let color = varied.map_or_else(
            || series_color(chart, look, position),
            |count| style_color(&chart.palette, look.style, point, count),
        );
        shape.fill = Some(Paint::solid(color));
    }
    shape
}

/// Whether the group of a series colours each point by itself, and how many
/// points there are.
pub(super) fn varied(chart: &ChartData, position: usize) -> Option<usize> {
    let series = chart.series.get(position)?;
    let group = chart.groups.get(series.group)?;
    let ring = matches!(group.kind, ChartKind::Pie | ChartKind::Doughnut);
    let alone = chart
        .series
        .iter()
        .filter(|other| other.group == series.group)
        .count()
        == 1;
    (ring || (group.vary_colors && alone && group.kind == ChartKind::Bar))
        .then_some(series.values.len())
}

/// The line of a line or scatter series.
pub(super) fn series_line(chart: &ChartData, look: &ChartLook, position: usize) -> Stroke {
    let standard = |width: f64| Stroke {
        line_cap: crate::ir::LineCap::Round,
        line_join: crate::ir::LineJoin::Round,
        ..super::look::plain_stroke(&series_color(chart, look, position), width)
    };
    let Some(shape) = look.series.get(position).map(|series| &series.shape) else {
        return standard(2.25);
    };
    shape
        .line
        .clone()
        .unwrap_or_else(|| standard(shape.line_width.unwrap_or(2.25)))
}

fn solid_color(paint: &Paint) -> Option<String> {
    match paint {
        Paint::Solid { color, .. } => Some(color.clone()),
        _ => None,
    }
}

/// The marker of point `point` of a series, or of the series itself.
pub(super) fn series_mark(
    chart: &ChartData,
    look: &ChartLook,
    position: usize,
    point: Option<usize>,
) -> Option<Mark> {
    let series = look.series.get(position)?;
    let group = chart.series.get(position)?.group;
    let scatter = chart
        .groups
        .get(group)
        .is_some_and(|group| group.kind == ChartKind::Scatter);
    if !scatter
        && series.marker.symbol.is_none()
        && !look.groups.get(group).is_some_and(|group| group.markers)
    {
        return None;
    }
    let line = series_line(chart, look, position);
    let own: Option<&Marker> = point
        .and_then(|point| series.points.get(&point))
        .map(|(_, marker)| marker);
    let color = solid_color(&line.paint).unwrap_or_else(|| series_color(chart, look, position));
    mark(
        own,
        &series.marker,
        series.index,
        &color,
        if is_drawn(&line) { line.width } else { 2.0 },
    )
}

fn entries(chart: &ChartData, look: &ChartLook) -> Vec<Entry> {
    let boxed = |shape: Shape| Key {
        fill: shape.fill.unwrap_or_default(),
        line: shape.line.unwrap_or_default(),
        drawn: false,
        mark: None,
    };
    if chart.kind == ChartKind::Surface || solid::draws(chart) && look.series.is_empty() {
        return super::legend_labels(chart)
            .into_iter()
            .map(|(color, name)| Entry {
                key: boxed(Shape {
                    fill: Some(Paint::solid(color)),
                    ..Shape::default()
                }),
                name,
            })
            .collect();
    }
    if let Some(count) = varied(chart, 0).filter(|_| {
        chart
            .series
            .iter()
            .all(|series| series.group == chart.series[0].group)
    }) {
        let names = chart
            .series
            .iter()
            .map(|series| &series.categories)
            .find(|names| names.iter().any(Option::is_some));
        return (0..count)
            .map(|point| Entry {
                key: boxed(point_shape(chart, look, 0, point, Some(count))),
                name: names
                    .and_then(|names| names.get(point).cloned().flatten())
                    .unwrap_or_else(|| (point + 1).to_string()),
            })
            .collect();
    }
    let mut entries = Vec::new();
    let mut order = (0..chart.series.len()).collect::<Vec<_>>();
    let beside = matches!(
        chart.legend_position,
        LegendPosition::Right | LegendPosition::Left | LegendPosition::TopRight
    );
    // Areas come first, then columns, then lines, as they are drawn. The bars
    // of a cluster are listed from the top down, and so is a stack beside a
    // legend down the side.
    order.sort_by_key(|position| {
        let series = &chart.series[*position];
        let group = chart.groups.get(series.group);
        let kind = group.map_or(chart.kind, |group| group.kind);
        let grouping = group.map_or(chart.grouping, |group| group.grouping);
        let layer = match kind {
            ChartKind::Area => 0,
            ChartKind::Bar => 1,
            _ => 2,
        };
        let stacked = grouping != BarGrouping::Clustered;
        let upwards = match kind {
            ChartKind::Bar if group.is_some_and(|group| group.horizontal_bars) => !stacked,
            ChartKind::Bar | ChartKind::Area => stacked && beside,
            _ => false,
        };
        let place = if upwards {
            chart.series.len() - position
        } else {
            *position
        };
        (layer, series.group, place)
    });
    for position in &order {
        let series = &chart.series[*position];
        let kind = chart
            .groups
            .get(series.group)
            .map_or(chart.kind, |group| group.kind);
        let flat_line = matches!(
            kind,
            ChartKind::Line | ChartKind::Scatter | ChartKind::Stock | ChartKind::Radar
        ) && !chart
            .groups
            .get(series.group)
            .is_some_and(|group| group.solid || group.filled);
        let key = if flat_line {
            Key {
                fill: Paint::None,
                line: series_line(chart, look, *position),
                drawn: true,
                mark: series_mark(chart, look, *position, None),
            }
        } else {
            boxed(point_shape(chart, look, *position, usize::MAX, None))
        };
        entries.push((
            *position,
            Entry {
                key,
                name: if series.name.trim().is_empty() {
                    if look.japanese {
                        format!("系列{}", position + 1)
                    } else {
                        format!("Series{}", position + 1)
                    }
                } else {
                    series.name.clone()
                },
            },
        ));
    }
    let mut count = chart.series.len();
    for (position, series) in look.series.iter().enumerate() {
        for trend in &series.trends {
            let of = chart
                .series
                .get(position)
                .map_or("", |series| series.name.as_str());
            let name = trend.name.clone().unwrap_or_else(|| {
                let kind = match (trend.kind.as_str(), look.japanese) {
                    ("linear", true) => "線形",
                    ("exp", true) => "指数",
                    ("log", true) => "対数",
                    ("power", true) => "累乗",
                    ("poly", true) => "多項式",
                    ("movingAvg", true) => "移動平均",
                    ("exp", _) => "Expon.",
                    ("log", _) => "Log.",
                    ("power", _) => "Power",
                    ("poly", _) => "Poly.",
                    ("movingAvg", _) => "per. Mov. Avg.",
                    _ => "Linear",
                };
                format!("{kind} ({of})")
            });
            entries.push((
                count,
                Entry {
                    key: Key {
                        fill: Paint::None,
                        line: trend.line.clone(),
                        drawn: true,
                        mark: None,
                    },
                    name,
                },
            ));
            count += 1;
        }
    }
    let deleted = look.legend.as_ref().map(|legend| &legend.deleted);
    entries
        .into_iter()
        .filter(|(index, _)| !deleted.is_some_and(|deleted| deleted.contains(index)))
        .map(|(_, entry)| entry)
        .collect()
}

struct Sizes {
    key: f64,
    gap: f64,
    /// The height of a box and how far above the baseline it starts.
    tall: f64,
    between: f64,
    line: f64,
    up: f64,
    down: f64,
}

#[allow(clippy::too_many_lines)]
fn push_legend(
    chart: &ChartData,
    look: &ChartLook,
    legend: &LegendLook,
    [x, y, width, height]: Box4,
    room: &mut Room,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let entries = entries(chart, look);
    if entries.is_empty() {
        return;
    }
    let font = &legend.font;
    let size = font.size;
    let all = entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect::<String>();
    let (up, down) = font.reach(&all);
    let drawn = entries.iter().any(|entry| entry.key.drawn);
    let dashed = entries
        .iter()
        .any(|entry| entry.key.drawn && !entry.key.line.dash_array.is_empty());
    let widths = entries
        .iter()
        .map(|entry| font.width(&entry.name))
        .collect::<Vec<_>>();
    let widest = widths.iter().copied().fold(0.0, f64::max);
    let sizes = Sizes {
        key: if dashed {
            DASHED_KEY
        } else if drawn {
            LINE_KEY
        } else {
            size * 0.61
        },
        gap: if dashed {
            2.8
        } else if drawn {
            2.1
        } else {
            size * 0.27
        },
        tall: size * 0.61,
        between: 5.05 + 0.127 * widest,
        line: up + down,
        up,
        down,
    };
    let lead = sizes.key + sizes.gap;
    let pitch = sizes.line + LEGEND_ROW;
    let beside = matches!(
        chart.legend_position,
        LegendPosition::Right | LegendPosition::TopRight | LegendPosition::Left
    );
    let placed: Option<Place> = legend.place.filter(|place| place.x.is_some());
    let push = |index: usize, lines: &[String], at: (f64, f64), nodes: &mut Vec<Node>| {
        push_entry(&entries[index], index, lines, font, &sizes, at, id_prefix, nodes);
    };
    if let Some(Place {
        x: Some(left),
        y: Some(top),
        width: Some(across),
        height: Some(tall),
        ..
    }) = placed
    {
        // The entries are spread evenly over the box.
        let area = [x + left * width, y + top * height, across * width, tall * height];
        push_box(
            &legend.shape,
            area,
            format!("{id_prefix}-legend-box"),
            "chart-legend-box",
            nodes,
        );
        let entry = lead + widest;
        let most = ((area[2] / (entry + 2.0)).floor().max(1.0)) as usize;
        let rows_fit = ((area[3] / sizes.line).floor().max(1.0)) as usize;
        let columns = (1..=most)
            .find(|columns| {
                entries.len().div_ceil(*columns) <= rows_fit
                    && (beside || entries.len().div_ceil(*columns) * 2 <= rows_fit + 1)
            })
            .unwrap_or(most)
            .min(entries.len());
        let rows = entries.len().div_ceil(columns);
        let (column, row) = (area[2] / columns as f64, area[3] / rows as f64);
        for index in 0..entries.len() {
            let middle = area[1] + row * ((index / columns) as f64 + 0.5);
            let left = area[0] + column * (index % columns) as f64 + (column - entry) / 2.0;
            let lines = wrapped(
                &entries[index].name,
                (area[2] - lead).max(widest.min(area[2])),
                font,
            )
            .0;
            let start = middle - sizes.line * lines.len() as f64 / 2.0 + sizes.up;
            push(index, &lines, (left.max(area[0] + 1.0), start), nodes);
        }
        if legend.overlay {
            return;
        }
        // The plot gives way as it does to a legend in its usual place.
        let mut quiet = Vec::new();
        let plain = LegendLook {
            place: None,
            shape: Shape::default(),
            ..legend.clone()
        };
        push_legend(
            chart,
            look,
            &plain,
            [x, y, width, height],
            room,
            id_prefix,
            &mut quiet,
        );
        return;
    }
    if beside {
        let left_side = chart.legend_position == LegendPosition::Left;
        // Long names are broken, so that the plot keeps its half.
        let most = (width * 0.45 - lead - LEGEND_SIDE).max(size * 2.0);
        let lines = entries
            .iter()
            .map(|entry| wrapped(&entry.name, most, font).0)
            .collect::<Vec<_>>();
        let widest = lines
            .iter()
            .flatten()
            .map(|line| font.width(line))
            .fold(0.0, f64::max)
            .min(most);
        let free = room.bottom - room.top - 8.0;
        let text_height = lines.iter().map(Vec::len).sum::<usize>() as f64 * sizes.line;
        let row_gap = LEGEND_ROW
            .min((free - text_height) / lines.len() as f64)
            .max(0.0);
        let mut shown = lines.len();
        let tall = |count: usize| {
            lines[..count]
                .iter()
                .map(|lines| lines.len() as f64 * sizes.line + row_gap)
                .sum::<f64>()
        };
        while shown > 1 && tall(shown) > free + 1.0 {
            shown -= 1;
        }
        let left = if left_side {
            x + LEGEND_SIDE
        } else {
            x + width - LEGEND_SIDE - widest - lead
        };
        let block = tall(shown);
        let mut top = if chart.legend_position == LegendPosition::TopRight {
            room.top + LEGEND_TOP - LEGEND_ROW / 2.0
        } else {
            y + height / 2.0 - block / 2.0
        }
        .max(room.top + 4.0);
        push_box(
            &legend.shape,
            [left - 3.5, top, lead + widest + 7.0, block],
            format!("{id_prefix}-legend-box"),
            "chart-legend-box",
            nodes,
        );
        for (index, lines) in lines[..shown].iter().enumerate() {
            push(index, lines, (left, top + row_gap / 2.0 + sizes.up), nodes);
            top += lines.len() as f64 * sizes.line + row_gap;
        }
        if !legend.overlay {
            if left_side {
                room.left = left + lead + widest + 5.3;
            } else {
                room.right = left - 5.3;
            }
        }
        return;
    }
    // Rows, as many as the names need.
    let free = width - 16.0;
    let mut rows = vec![Vec::new()];
    let mut used = 0.0;
    for index in 0..entries.len() {
        let entry = lead + widths[index];
        if used > 0.0 && used + sizes.between + entry > free {
            rows.push(Vec::new());
            used = 0.0;
        }
        used += entry + if used > 0.0 { sizes.between } else { 0.0 };
        if let Some(row) = rows.last_mut() {
            row.push(index);
        }
    }
    let on_top = chart.legend_position == LegendPosition::Top;
    let most_rows = ((height * 0.5 / pitch).floor().max(1.0)) as usize;
    rows.truncate(most_rows);
    let block = rows.len() as f64 * pitch - LEGEND_ROW;
    let top = if on_top {
        room.top + LEGEND_TOP
    } else {
        y + height - LEGEND_BOTTOM - block
    };
    // More rows than one stand in columns.
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1);
    let row_width = |row: &[usize]| {
        row.iter().map(|index| lead + widths[*index]).sum::<f64>()
            + sizes.between * (row.len().saturating_sub(1)) as f64
    };
    let widest_row = rows.iter().map(|row| row_width(row)).fold(0.0, f64::max);
    push_box(
        &legend.shape,
        [
            x + width / 2.0 + LEGEND_SHIFT - widest_row / 2.0 - 5.0,
            top - LEGEND_ROW / 2.0,
            widest_row + 10.0,
            block + LEGEND_ROW,
        ],
        format!("{id_prefix}-legend-box"),
        "chart-legend-box",
        nodes,
    );
    for (row_index, row) in rows.iter().enumerate() {
        let baseline = top + row_index as f64 * pitch + sizes.up;
        let in_columns = rows.len() > 1 && columns > 1;
        let column = (lead + widest + sizes.between).min(free / columns as f64);
        let mut left = x + width / 2.0 + LEGEND_SHIFT
            - if in_columns {
                (column * columns as f64 - sizes.between) / 2.0
            } else if rows.len() > 1 {
                widest_row / 2.0
            } else {
                row_width(row) / 2.0
            };
        for index in row {
            push(
                *index,
                std::slice::from_ref(&entries[*index].name),
                (left, baseline),
                nodes,
            );
            left += if in_columns {
                column
            } else {
                lead + widths[*index] + sizes.between
            };
        }
    }
    if !legend.overlay {
        if on_top {
            room.top = top + block + 3.9;
        } else {
            room.bottom = top - 2.15;
        }
    }
    let _ = sizes.down;
}

#[allow(clippy::too_many_arguments)]
fn push_entry(
    entry: &Entry,
    index: usize,
    lines: &[String],
    font: &Font,
    sizes: &Sizes,
    (left, baseline): (f64, f64),
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let id = format!("{id_prefix}-legend-swatch-{index}");
    if entry.key.drawn {
        let middle = baseline - font.size * 0.3;
        if is_drawn(&entry.key.line) {
            nodes.push(path_node(
                id.clone(),
                format!(
                    "M {} {} H {}",
                    number(left),
                    number(middle),
                    number(left + sizes.key)
                ),
                Paint::None,
                entry.key.line.clone(),
                "chart-legend-swatch",
            ));
        }
        if let Some(mark) = &entry.key.mark {
            let mark = Mark {
                size: mark.size.min(font.size * 0.49),
                ..mark.clone()
            };
            nodes.push(mark.node(
                format!("{id}-marker"),
                (left + sizes.key / 2.0, middle),
                "chart-legend-swatch",
            ));
        }
    } else {
        push_box(
            &Shape {
                fill: Some(entry.key.fill.clone()),
                line: Some(entry.key.line.clone()),
                line_width: None,
            },
            [left, baseline - sizes.tall, sizes.key, sizes.tall],
            id,
            "chart-legend-swatch",
            nodes,
        );
    }
    for (line, name) in lines.iter().enumerate() {
        nodes.push(text(
            if line == 0 {
                format!("{id_prefix}-legend-label-{index}")
            } else {
                format!("{id_prefix}-legend-label-{index}-{line}")
            },
            (
                left + sizes.key + sizes.gap,
                baseline + line as f64 * sizes.line,
            ),
            name.clone(),
            font,
            TextAnchor::Start,
            "chart-legend-label",
        ));
    }
}

/// Gives the words of a part drawn by itself the font of the chart.
pub(super) fn dress(node: &mut Node, font: &Font) {
    if let Node::Text { runs, .. } = node {
        for run in runs {
            let plain = TextRun::default();
            if run.font_family == plain.font_family {
                run.font_family.clone_from(&font.family);
            }
            if run.fill == plain.fill {
                run.fill = font.fill.clone();
            }
        }
    }
}
