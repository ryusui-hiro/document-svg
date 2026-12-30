//! The plot of a chart with axes: columns, bars, lines, areas, points and
//! bubbles, with the axes at the distances from the edges of the chart that
//! Office keeps.

use super::axes::{Scale, find_axis, scale_for, scale_of_shares, tick_text};
use super::frame::{Room, outline, point_shape, series_key, series_line, series_mark, varied};
use super::look::{
    AxisLook, ChartLook, Crossing, Font, Gaps, LabelSide, Shape, TableLook, Tick, Words,
};
use super::marks::{
    Box4, Key, LabelSettings, Toward, formatted, is_drawn, paint_over, push_box, text, words_node,
    wrapped,
};
use super::{
    BarGrouping, ChartAxis, ChartData, ChartGroup, ChartKind, ScatterStyle, number, path_node,
    rectangle, solid, trend,
};
use crate::ir::{Node, Paint, Stroke, TextAnchor};

/// From the edge of the chart to a plot with nothing beside it, to tick
/// labels, and to the title of an axis.
const PLOT_EDGE: f64 = 11.0;
/// Beyond the names of the series beside a chart with depth.
const ROWS_EDGE: f64 = 1.0;
const LABEL_EDGE: f64 = 6.5;
const TITLE_EDGE: f64 = 12.5;
/// From the edge to the text of a label that stands at the end of an axis.
const END_EDGE: f64 = 5.0;
/// Between an axis title and the tick labels.
const TITLE_GAP: f64 = 3.0;
/// The length of a tick mark.
const TICK: f64 = 2.85;
/// How many lines of text the ticks of an upright axis are apart at least.
const TICK_LINES: f64 = 1.5;
const MAX_POINTS: usize = 100_000;

/// The side of the plot that an axis or its labels are on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// Where values fall along an axis.
#[derive(Clone, Copy, Debug)]
struct Ruler {
    scale: Scale,
    log: Option<f64>,
    reversed: bool,
}

impl Ruler {
    /// How far along the axis `value` is, from 0 to 1.
    fn share(&self, value: f64) -> f64 {
        let share = if self.log.is_some() {
            let (low, high) = (self.scale.minimum.ln(), self.scale.maximum.ln());
            (value.max(1e-300).ln() - low) / (high - low).max(1e-12)
        } else {
            (value - self.scale.minimum) / (self.scale.maximum - self.scale.minimum).max(1e-300)
        };
        if self.reversed { 1.0 - share } else { share }
    }

    fn held(&self, value: f64) -> f64 {
        self.share(value.clamp(self.scale.minimum, self.scale.maximum))
    }

    fn ticks(&self) -> Vec<f64> {
        match self.log {
            Some(base) => {
                let mut ticks = vec![self.scale.minimum];
                while let Some(last) = ticks.last()
                    && *last * base <= self.scale.maximum * 1.000_001
                    && ticks.len() < 60
                {
                    ticks.push(last * base);
                }
                ticks
            }
            None => self.scale.ticks(),
        }
    }

    fn minor(&self, step: Option<f64>) -> Vec<f64> {
        if let Some(base) = self.log {
            return self
                .ticks()
                .iter()
                .flat_map(|tick| (2..base.min(20.0) as usize).map(move |times| tick * times as f64))
                .filter(|value| *value <= self.scale.maximum)
                .collect();
        }
        let step = step
            .unwrap_or(self.scale.step / 5.0)
            .max(self.scale.step / 50.0);
        Scale { step, ..self.scale }.ticks()
    }
}

/// How the categories lie along their axis.
#[derive(Clone, Debug)]
struct Slots {
    /// The slot of each category.
    places: Vec<f64>,
    count: f64,
    /// Points sit on the edges of the slots, not in their middles.
    on_edges: bool,
    reversed: bool,
    /// The labels: the slot, and what it says.
    names: Vec<(usize, f64, String)>,
    marks: Vec<f64>,
    /// The slots are days, months or years.
    dates: bool,
}

impl Slots {
    fn slot(&self) -> f64 {
        if self.on_edges {
            1.0 / (self.count - 1.0).max(1.0)
        } else {
            1.0 / self.count.max(1.0)
        }
    }

    fn turned(&self, share: f64) -> f64 {
        if self.reversed { 1.0 - share } else { share }
    }

    /// The middle of slot `place`, from 0 to 1.
    fn at(&self, place: f64) -> f64 {
        self.turned(if self.on_edges {
            if self.count <= 1.0 {
                0.5
            } else {
                place / (self.count - 1.0)
            }
        } else {
            (place + 0.5) / self.count.max(1.0)
        })
    }

    fn of(&self, index: usize) -> f64 {
        self.at(self.places.get(index).copied().unwrap_or(index as f64))
    }
}

#[derive(Clone, Debug)]
enum Across {
    Slots(Slots),
    Numbers(Ruler),
}

/// The groups that share a pair of axes.
struct Pair<'a> {
    groups: Vec<usize>,
    across: Option<(&'a ChartAxis, &'a AxisLook)>,
    up: Option<(&'a ChartAxis, &'a AxisLook)>,
    raw: (f64, f64),
    raw_across: (f64, f64),
    percent: bool,
}

/// The numbers a group draws: each point from its foot to its top.
struct Values {
    position: usize,
    spans: Vec<Option<(f64, f64)>>,
}

struct Canvas<'a> {
    chart: &'a ChartData,
    look: &'a ChartLook,
    frame: Box4,
    horizontal: bool,
    /// The chart has depth and is drawn by [`solid`].
    depth: bool,
}

/// The lines a set of category labels takes.
struct Names {
    lines: Vec<(f64, Vec<String>)>,
    /// Degrees clockwise.
    turn: f64,
    thickness: f64,
}

/// The names of the categories: those of the first series that has any.
pub(super) fn names(chart: &ChartData) -> Option<&[Option<String>]> {
    chart
        .series
        .iter()
        .map(|series| series.categories.as_slice())
        .find(|names| names.iter().any(Option::is_some))
}

fn group_of(chart: &ChartData, index: usize) -> &ChartGroup {
    &chart.groups[index]
}

fn is_numeric(kind: ChartKind) -> bool {
    matches!(kind, ChartKind::Scatter | ChartKind::Bubble)
}

/// Stacks the values of a group.
fn values_of(chart: &ChartData, look: &ChartLook, group_index: usize) -> Vec<Values> {
    let group = group_of(chart, group_index);
    let members = chart
        .series
        .iter()
        .enumerate()
        .filter(|(_, series)| series.group == group_index)
        .collect::<Vec<_>>();
    let stacked = group.grouping != BarGrouping::Clustered && !is_numeric(group.kind);
    let zeros = look.gaps == Gaps::Zero && matches!(group.kind, ChartKind::Line)
        || group.kind == ChartKind::Area;
    let count = members
        .iter()
        .map(|(_, series)| {
            if zeros {
                series.values.len().max(series.categories.len())
            } else {
                series.values.len()
            }
        })
        .max()
        .unwrap_or(0)
        .min(MAX_POINTS);
    // Bars above zero and below it are stacked by themselves; lines and areas
    // are added up.
    let apart = group.kind == ChartKind::Bar;
    let totals = (0..count)
        .map(|point| {
            members
                .iter()
                .filter_map(|(_, series)| series.values.get(point).copied().flatten())
                .map(f64::abs)
                .sum::<f64>()
        })
        .collect::<Vec<_>>();
    let mut above = vec![0.0; count];
    let mut below = vec![0.0; count];
    members
        .into_iter()
        .map(|(position, series)| {
            let spans = (0..count)
                .map(|point| {
                    let value = series
                        .values
                        .get(point)
                        .copied()
                        .flatten()
                        .or(zeros.then_some(0.0))?;
                    if !stacked {
                        return Some((0.0, value));
                    }
                    let value = if group.grouping == BarGrouping::PercentStacked {
                        if totals[point] > 0.0 {
                            value / totals[point]
                        } else {
                            0.0
                        }
                    } else {
                        value
                    };
                    let foot = if apart && value < 0.0 {
                        &mut below[point]
                    } else {
                        &mut above[point]
                    };
                    let from = *foot;
                    *foot += value;
                    Some((from, *foot))
                })
                .collect();
            Values { position, spans }
        })
        .collect()
}

fn merge((low, high): (f64, f64), value: f64) -> (f64, f64) {
    (low.min(value), high.max(value))
}

const NOTHING: (f64, f64) = (f64::INFINITY, f64::NEG_INFINITY);

/// The days before 1 March of year 0, and so the date of a serial number.
fn date_of(serial: f64, date_1904: bool) -> (i64, i64, i64) {
    #[allow(clippy::cast_possible_truncation)]
    let days = serial.floor().clamp(-1e7, 1e7) as i64 + if date_1904 { 1462 } else { 0 };
    // 1 January 1970 is 25569; `civil_from_days` counts from there.
    let z = days - 25_569 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        yoe + era * 400 + i64::from(month <= 2),
        month,
        doy - (153 * mp + 2) / 5 + 1,
    )
}

fn serial_of(year: i64, month: i64, day: i64, date_1904: bool) -> f64 {
    let (year, month) = (
        year + (month - 1).div_euclid(12),
        (month - 1).rem_euclid(12) + 1,
    );
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468 + 25_569 - if date_1904 { 1462 } else { 0 }) as f64
}

impl<'a> Canvas<'a> {
    fn axis(&self, id: Option<&String>) -> Option<(&'a ChartAxis, &'a AxisLook)> {
        let axis = find_axis(self.chart, id)?;
        Some((axis, self.look.axes.get(&axis.id)?))
    }

    fn pairs(&self, values: &[Vec<Values>]) -> Vec<Pair<'a>> {
        let mut pairs: Vec<Pair<'a>> = Vec::new();
        for (index, group) in self.chart.groups.iter().enumerate() {
            if values[index].is_empty() {
                continue;
            }
            let ids = (group.axis_ids.first(), group.axis_ids.get(1));
            let known = pairs.iter().position(|pair| {
                let other = group_of(self.chart, pair.groups[0]);
                // A second value axis over the same categories is its own.
                ids.1.is_none() || other.axis_ids.get(1) == ids.1
            });
            let place = known.unwrap_or_else(|| {
                pairs.push(Pair {
                    groups: Vec::new(),
                    across: self.axis(ids.0),
                    up: self.axis(ids.1),
                    raw: NOTHING,
                    raw_across: NOTHING,
                    percent: false,
                });
                pairs.len() - 1
            });
            let pair = &mut pairs[place];
            pair.groups.push(index);
            pair.percent |=
                group.grouping == BarGrouping::PercentStacked && !is_numeric(group.kind);
            let from_zero = matches!(group.kind, ChartKind::Bar | ChartKind::Area);
            for series in &values[index] {
                let xs = &self.chart.series[series.position].x_values;
                for (point, span) in series.spans.iter().enumerate() {
                    let Some((foot, top)) = span else { continue };
                    pair.raw = merge(pair.raw, *top);
                    if from_zero || *foot != 0.0 {
                        pair.raw = merge(pair.raw, *foot);
                    }
                    if is_numeric(group.kind) {
                        let x = xs
                            .get(point)
                            .copied()
                            .flatten()
                            .unwrap_or(point as f64 + 1.0);
                        pair.raw_across = merge(pair.raw_across, x);
                    }
                }
            }
            if group.kind == ChartKind::Bubble {
                // Room for the bubbles at the ends.
                let wider = |(low, high): (f64, f64)| {
                    let more = ((high - low) * 0.15).max(high.abs() * 0.05);
                    let bottom = if low >= 0.0 {
                        (low - more).max(0.0)
                    } else {
                        low - more
                    };
                    if low.is_finite() {
                        (bottom, high + more)
                    } else {
                        (low, high)
                    }
                };
                pair.raw = wider(pair.raw);
                pair.raw_across = wider(pair.raw_across);
            }
        }
        pairs
    }

    fn ruler(
        &self,
        raw: (f64, f64),
        axis: Option<(&ChartAxis, &AxisLook)>,
        length: f64,
        level: bool,
        percent: bool,
        format: &dyn Fn(f64, &Scale) -> String,
    ) -> Ruler {
        let given = axis.map(|(axis, _)| axis);
        let font = axis.map_or(&self.look.font, |(_, look)| &look.font);
        let reversed = given.is_some_and(|axis| axis.reversed);
        if let Some(base) = axis
            .and_then(|(_, look)| look.log_base)
            .filter(|_| !self.depth)
        {
            let low = given
                .and_then(|axis| axis.minimum)
                .filter(|low| *low > 0.0)
                .unwrap_or_else(|| {
                    let low = if raw.0 > 0.0 { raw.0.min(1.0) } else { 1.0 };
                    base.powf((low.ln() / base.ln() + 1e-9).floor())
                });
            let high = given.and_then(|axis| axis.maximum).unwrap_or_else(|| {
                base.powf((raw.1.max(low * base).ln() / base.ln() - 1e-9).ceil())
            });
            return Ruler {
                scale: Scale {
                    minimum: low,
                    maximum: high.max(low * 1.1),
                    step: 1.0,
                },
                log: Some(base),
                reversed,
            };
        }
        let mut spacing = if level {
            30.0
        } else {
            font.line("0") * TICK_LINES
        };
        let fit = |spacing: f64| {
            if self.depth
                && let Some(contents) = solid::Contents::new(self.chart, length, spacing)
            {
                contents.scale
            } else if percent {
                scale_of_shares(raw.0, raw.1, given, length, spacing)
            } else {
                scale_for(raw.0, raw.1, given, length, spacing)
            }
        };
        let mut scale = fit(spacing);
        if level {
            for _ in 0..4 {
                let widest = scale
                    .ticks()
                    .iter()
                    .map(|value| font.width(&format(*value, &scale)))
                    .fold(0.0, f64::max);
                let intervals = ((scale.maximum - scale.minimum) / scale.step).max(1.0);
                if length / intervals >= widest + font.size {
                    break;
                }
                spacing = spacing.max(widest + font.size) * 1.25;
                scale = fit(spacing);
            }
        }
        Ruler {
            scale,
            log: None,
            reversed,
        }
    }

    /// The tick labels of a value axis are written as the axis says, or as
    /// the cells of its first series are.
    fn value_format(&self, pair: &Pair<'_>, up: bool) -> Option<String> {
        let axis = if up { pair.up } else { pair.across };
        let own = axis.and_then(|(axis, _)| axis.format.clone());
        if own.is_some() && !axis.is_some_and(|(axis, _)| axis.source_linked) {
            return own;
        }
        if up && pair.percent {
            return Some("0%".into());
        }
        self.chart
            .series
            .iter()
            .filter(|series| pair.groups.contains(&series.group))
            .find_map(|series| {
                if up {
                    series.value_format.clone()
                } else {
                    series.category_format.clone()
                }
            })
            .or(own)
    }

    fn slots(&self, pair: &Pair<'_>, values: &[Vec<Values>]) -> Slots {
        let chart = self.chart;
        let count = pair
            .groups
            .iter()
            .flat_map(|group| &values[*group])
            .map(|series| series.spans.len())
            .max()
            .unwrap_or(0);
        let members = || {
            chart
                .series
                .iter()
                .filter(|series| pair.groups.contains(&series.group))
        };
        let named = members().find(|series| series.categories.iter().any(Option::is_some));
        let surface = pair
            .groups
            .iter()
            .any(|group| group_of(chart, *group).kind == ChartKind::Surface);
        let edges = surface
            || pair
                .up
                .and_then(|(axis, _)| axis.on_edges)
                .unwrap_or_else(|| {
                    pair.groups
                        .iter()
                        .all(|group| group_of(chart, *group).kind == ChartKind::Area)
                })
                && !pair
                    .groups
                    .iter()
                    .any(|group| group_of(chart, *group).kind == ChartKind::Bar);
        let reversed = pair.across.is_some_and(|(axis, _)| axis.reversed);
        let mut slots = Slots {
            places: (0..count).map(|index| index as f64).collect(),
            count: count as f64,
            on_edges: edges,
            reversed,
            names: Vec::new(),
            marks: Vec::new(),
            dates: false,
        };
        let look = pair.across.map(|(_, look)| look);
        if let Some(look) = look
            && let Some(series) = members().find(|series| {
                series.category_values.iter().any(Option::is_some)
                    && (look.dates
                        || look.automatic
                            && series
                                .category_format
                                .as_deref()
                                .is_some_and(super::super::xlsx::is_excel_datetime_format))
            })
            && self.date_slots(pair, look, series.category_values.as_slice(), &mut slots)
        {
            return slots;
        }
        let mark = look.and_then(|look| look.mark_step).unwrap_or(1);
        for index in 0..count {
            let name = match named {
                Some(series) => series.categories.get(index).cloned().flatten(),
                None => Some((index + 1).to_string()),
            };
            if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
                slots.names.push((index, index as f64, name));
            }
        }
        let ends = if edges { count } else { count + 1 };
        slots.marks = (0..ends).step_by(mark).map(|index| index as f64).collect();
        slots
    }

    /// Lays the categories out as days, months or years.
    fn date_slots(
        &self,
        pair: &Pair<'_>,
        look: &AxisLook,
        dates: &[Option<f64>],
        slots: &mut Slots,
    ) -> bool {
        let date_1904 = self.chart.date_1904;
        let mut sorted = dates.iter().flatten().copied().collect::<Vec<_>>();
        sorted.sort_by(f64::total_cmp);
        let (Some(first), Some(last)) = (sorted.first().copied(), sorted.last().copied()) else {
            return false;
        };
        let unit = look.base_unit.as_deref().map_or_else(
            || {
                let closest = sorted
                    .windows(2)
                    .map(|pair| pair[1] - pair[0])
                    .filter(|gap| *gap > 0.0)
                    .fold(f64::INFINITY, f64::min);
                if closest >= 365.0 {
                    "years"
                } else if closest >= 28.0 {
                    "months"
                } else {
                    "days"
                }
            },
            |unit| unit,
        );
        let place = |serial: f64| -> f64 {
            let (year, month, _) = date_of(serial, date_1904);
            match unit {
                "years" => year as f64,
                "months" => (year * 12 + month - 1) as f64,
                _ => serial.floor(),
            }
        };
        let axis = pair.across.map(|(axis, _)| axis);
        let low = place(axis.and_then(|axis| axis.minimum).unwrap_or(first));
        let high = place(axis.and_then(|axis| axis.maximum).unwrap_or(last));
        let count = high - low + 1.0;
        if !(1.0..=1e6).contains(&count) {
            return false;
        }
        slots.count = count;
        slots.dates = true;
        slots.places = dates
            .iter()
            .map(|date| date.map_or(f64::NAN, |date| place(date) - low))
            .collect();
        let format = self
            .value_format(pair, false)
            .filter(|format| !format.eq_ignore_ascii_case("general"));
        // What a label stands on: the step, and the unit it counts.
        let major = look.major_unit.as_deref().unwrap_or(unit);
        let step = axis
            .and_then(|axis| axis.step)
            .map_or(1.0, |step| step.max(1.0));
        let explicit = axis.is_some_and(|axis| axis.step.is_some());
        let (year, month, day) = date_of(
            match unit {
                "years" => serial_of(low as i64, 1, 1, date_1904),
                "months" => serial_of(low as i64 / 12, low as i64 % 12 + 1, 1, date_1904),
                _ => low,
            },
            date_1904,
        );
        let mut index = 0;
        loop {
            let ahead = (step * index as f64).round() as i64;
            let serial = match major {
                "years" => serial_of(year + ahead, month, day, date_1904),
                "months" => serial_of(year, month + ahead, day, date_1904),
                _ => serial_of(year, month, day, date_1904) + ahead as f64,
            };
            let at = place(serial) - low;
            if at >= count || index > 20_000 {
                break;
            }
            if slots.marks.last().is_none_or(|last| at > *last) {
                slots.names.push((
                    if explicit { usize::MAX } else { index },
                    at,
                    formatted(serial, format.as_deref(), date_1904),
                ));
                slots.marks.push(at);
            }
            index += 1;
        }
        if !slots.on_edges {
            slots.marks.push(count);
        }
        true
    }

    /// Breaks, turns or thins the names under an axis whose slots are `slot`
    /// points wide.
    fn names(&self, slots: &Slots, look: &AxisLook, slot: f64) -> Names {
        let font = &look.font;
        let line = font.line(
            &slots
                .names
                .iter()
                .take(200)
                .map(|(_, _, name)| name.as_str())
                .collect::<String>(),
        );
        let explicit = slots
            .names
            .first()
            .is_some_and(|(index, _, _)| *index == usize::MAX);
        let widest = slots
            .names
            .iter()
            .map(|(_, _, name)| font.width(name))
            .fold(0.0, f64::max);
        let every = |step: usize| {
            slots
                .names
                .iter()
                .enumerate()
                .filter(move |(position, _)| position % step.max(1) == 0)
                .map(|(_, name)| name)
        };
        let level = |step: usize| Names {
            lines: every(step)
                .map(|(_, at, name)| (*at, vec![name.trim().to_owned()]))
                .collect(),
            turn: 0.0,
            thickness: line,
        };
        if self.horizontal {
            // Beside the bars: every one that has its line, broken where it
            // would take more than its share of the chart.
            let step = look
                .label_step
                .unwrap_or_else(|| (line * 0.9 / slot.max(0.01)).ceil().max(1.0) as usize);
            let room = self.frame[2] * 0.4;
            let lines = every(step)
                .map(|(_, at, name)| {
                    let lines = wrapped(name, room, font).0;
                    let most = (slot * step as f64 / line).floor().max(1.0) as usize;
                    (*at, lines.into_iter().take(most).collect::<Vec<_>>())
                })
                .collect::<Vec<_>>();
            let thickness = lines
                .iter()
                .flat_map(|(_, lines)| lines)
                .map(|line| font.width(line))
                .fold(0.0, f64::max);
            return Names {
                lines,
                turn: 0.0,
                thickness,
            };
        }
        let step = look.label_step.filter(|_| !explicit);
        let room = slot * step.unwrap_or(1) as f64;
        let turned = |turn: f64, step: usize| {
            let (sin, cos) = turn.to_radians().sin_cos();
            Names {
                turn,
                thickness: (widest * sin.abs() + line * cos)
                    .min(self.frame[3] * 0.45)
                    .max(line),
                ..level(step)
            }
        };
        if let Some(turn) = look.turn.filter(|turn| *turn != 0.0) {
            let step = step.unwrap_or_else(|| (line * 0.8 / slot).ceil().max(1.0) as usize);
            return turned(turn, step);
        }
        if widest <= room {
            return level(step.unwrap_or(1));
        }
        let numbers = self
            .chart
            .series
            .iter()
            .any(|series| series.category_format.is_some());
        if !numbers || look.turn.is_some() {
            let lines = every(step.unwrap_or(1))
                .map(|(_, at, name)| (*at, wrapped(name, room, font)))
                .collect::<Vec<_>>();
            let most = lines
                .iter()
                .map(|(_, (lines, _))| lines.len())
                .max()
                .unwrap_or(1);
            if lines.iter().all(|(_, (_, wide))| !wide)
                && (most as f64 * line <= self.frame[3] * 0.3)
            {
                return Names {
                    lines: lines
                        .into_iter()
                        .map(|(at, (lines, _))| (at, lines))
                        .collect(),
                    turn: 0.0,
                    thickness: most as f64 * line,
                };
            }
        }
        if look.turn.is_some() || (numbers && !explicit && !slots.dates) {
            let step =
                step.unwrap_or_else(|| ((widest + line * 0.5) / slot).ceil().max(1.0) as usize);
            return level(step);
        }
        if room >= line * std::f64::consts::SQRT_2 {
            return turned(-45.0, step.unwrap_or(1));
        }
        // Where turning them would leave out as many, they stay level.
        let every_other = |wide: f64| (wide / slot.max(0.01)).ceil().max(1.0);
        if step.is_none() && !slots.dates && every_other(widest) <= every_other(line * 0.95) {
            return level(every_other(widest) as usize);
        }
        turned(
            -90.0,
            step.unwrap_or_else(|| (line * 0.95 / slot).ceil().max(1.0) as usize),
        )
    }
}

/// Which side of the plot an axis is on, and how far along the other one.
#[derive(Clone, Copy, Debug)]
struct Place {
    /// From 0 to 1 along the crossed axis, on the page: from the left or
    /// from the bottom.
    along: f64,
    labels: Side,
}

impl Place {
    /// The labels of a chart with depth stand at the edges of its box.
    fn at_the_box(level: bool, behind: bool) -> Self {
        Self {
            along: if behind { 1.0 } else { 0.0 },
            labels: match (level, behind) {
                (true, _) => Side::Bottom,
                (false, true) => Side::Right,
                (false, false) => Side::Left,
            },
        }
    }
}

fn place_of(look: &AxisLook, level: bool, crossed: &Across) -> Place {
    let along = match (crossed, look.crosses) {
        (Across::Numbers(ruler), crossing) => match crossing {
            Crossing::Automatic => ruler.held(if ruler.log.is_some() {
                ruler.scale.minimum
            } else {
                0.0
            }),
            Crossing::Minimum => ruler.held(ruler.scale.minimum),
            Crossing::Maximum => ruler.held(ruler.scale.maximum),
            Crossing::At(value) => ruler.held(value),
        },
        (Across::Slots(slots), crossing) => slots.turned(match crossing {
            Crossing::Automatic | Crossing::Minimum => 0.0,
            Crossing::Maximum => 1.0,
            Crossing::At(value) => {
                let count = if slots.on_edges {
                    slots.count - 1.0
                } else {
                    slots.count
                };
                ((value - 1.0) / count.max(1.0)).clamp(0.0, 1.0)
            }
        }),
    };
    let (start, end) = if level {
        (Side::Bottom, Side::Top)
    } else {
        (Side::Left, Side::Right)
    };
    let reversed = match crossed {
        Across::Slots(slots) => slots.reversed,
        Across::Numbers(ruler) => ruler.reversed,
    };
    let far = match look.side {
        LabelSide::Low => reversed,
        LabelSide::High => !reversed,
        _ => {
            // Beside the axis, away from most of the plot.
            along > 0.999 || (reversed && along > 0.5 && along < 0.999)
        }
    };
    Place {
        along,
        labels: if far { end } else { start },
    }
}

/// One axis with its labels, ready to be placed.
struct Drawn<'a> {
    axis: &'a ChartAxis,
    look: &'a AxisLook,
    /// The axis runs from left to right.
    level: bool,
    place: Place,
    names: Names,
    across: bool,
    pair: usize,
    /// How far the first and the last label reach past the ends.
    ends: f64,
    /// How far from the edge turned names keep the plot.
    reach: f64,
}

impl Drawn<'_> {
    fn labelled(&self) -> bool {
        !self.axis.deleted && self.look.side != LabelSide::None && !self.names.lines.is_empty()
    }

    /// The labels stand at the edge of the plot, not at an axis inside it.
    fn outside(&self) -> bool {
        self.look.side != LabelSide::NextTo
            || self.place.along <= 0.001
            || self.place.along >= 0.999
    }

    fn gap(&self) -> f64 {
        if self.level {
            0.535 * self.look.font.line("0")
        } else {
            side_gap(&self.look.font)
        }
    }

    fn title(&self) -> Option<&Words> {
        self.look
            .title
            .as_ref()
            .filter(|title| !self.axis.deleted && !title.lines.is_empty())
    }
}

fn title_line(words: &Words) -> f64 {
    let all = words
        .lines
        .iter()
        .flatten()
        .map(|(_, text)| text.as_str())
        .collect::<String>();
    words
        .lines
        .iter()
        .flatten()
        .map(|(font, _)| font)
        .chain([&words.font])
        .next()
        .unwrap_or(&words.font)
        .line(&all)
        * words.lines.len().max(1) as f64
}

/// Draws the plot and returns where it is.
#[allow(clippy::too_many_lines)]
pub(super) fn render(
    chart: &ChartData,
    look: &ChartLook,
    frame: Box4,
    room: Room,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let values = (0..chart.groups.len())
        .map(|group| values_of(chart, look, group))
        .collect::<Vec<_>>();
    let canvas = Canvas {
        chart,
        look,
        frame,
        horizontal: chart
            .groups
            .iter()
            .any(|group| group.kind == ChartKind::Bar && group.horizontal_bars),
        depth: solid::draws(chart),
    };
    let depth = canvas.depth;
    // Seen from behind, a chart with depth has its values on the right.
    let behind = depth && !horizontal_of(chart) && !chart.view.right_angles && chart.view.behind();
    let horizontal = canvas.horizontal;
    let rows = depth.then(|| Rows::of(chart, look)).flatten();
    // How much of the plot the front of a box takes along the categories.
    let mut front = 1.0;
    let mut pairs = canvas.pairs(&values);
    if pairs.is_empty() {
        // The axes of a chart without data are still drawn.
        let Some(group) = chart.groups.first() else {
            return;
        };
        pairs.push(Pair {
            groups: vec![0],
            across: canvas.axis(group.axis_ids.first()),
            up: canvas.axis(group.axis_ids.get(1)),
            raw: (0.0, 1.0),
            raw_across: (0.0, 1.0),
            percent: false,
        });
    }
    let mut slots = Vec::<Slots>::new();
    for (index, pair) in pairs.iter().enumerate() {
        // Without a category axis of its own a pair takes that of the first.
        let shared = index > 0 && pair.across.is_none_or(|(axis, _)| axis.deleted);
        let one = if shared {
            Slots {
                on_edges: slots[0].on_edges,
                ..slots[0].clone()
            }
        } else {
            canvas.slots(pair, &values)
        };
        slots.push(one);
    }

    // The room of the labels hangs on the scales, and they on the plot.
    let mut plot = [
        room.left + 40.0,
        room.top + PLOT_EDGE,
        (room.right - room.left - 50.0).max(10.0),
        (room.bottom - room.top - 40.0).max(10.0),
    ];
    let mut rulers = Vec::new();
    let mut drawn = Vec::new();
    for _ in 0..4 {
        let (across_length, up_length) = if horizontal {
            (plot[3] * front, plot[2])
        } else {
            (plot[2] * front, plot[3])
        };
        rulers.clear();
        drawn.clear();
        for (index, pair) in pairs.iter().enumerate() {
            let format = canvas.value_format(pair, true);
            let unit = pair.up.map_or(1.0, |(_, look)| look.unit);
            let write = |value: f64, scale: &Scale| {
                tick(value / unit, scale.step / unit, format.as_deref())
            };
            let up = canvas.ruler(
                pair.raw,
                pair.up,
                up_length,
                horizontal,
                pair.percent,
                &write,
            );
            let numeric = pair
                .groups
                .iter()
                .any(|group| is_numeric(group_of(chart, *group).kind));
            let across_format = canvas.value_format(pair, false);
            let across_unit = pair.across.map_or(1.0, |(_, look)| look.unit);
            let write_across = |value: f64, scale: &Scale| {
                tick(
                    value / across_unit,
                    scale.step / across_unit,
                    across_format.as_deref(),
                )
            };
            let across = if numeric {
                Across::Numbers(canvas.ruler(
                    pair.raw_across,
                    pair.across,
                    across_length,
                    true,
                    false,
                    &write_across,
                ))
            } else {
                Across::Slots(slots[index].clone())
            };
            let numbers =
                |ruler: &Ruler, font: &Font, write: &dyn Fn(f64, &Scale) -> String, level: bool| {
                    let lines = ruler
                        .ticks()
                        .iter()
                        .map(|value| (*value, vec![write(*value, &ruler.scale)]))
                        .collect::<Vec<_>>();
                    let widest = lines
                        .iter()
                        .map(|(_, lines)| font.width(&lines[0]))
                        .fold(0.0, f64::max);
                    Names {
                        lines,
                        turn: 0.0,
                        thickness: if level { font.line("0") } else { widest },
                    }
                };
            // Two pairs may share an axis, which is drawn once.
            let taken = |axis: &ChartAxis| {
                pairs[..index].iter().any(|earlier| {
                    [earlier.across, earlier.up]
                        .into_iter()
                        .flatten()
                        .any(|(other, _)| other.id == axis.id)
                })
            };
            if let Some((axis, axis_look)) = pair.across.filter(|(axis, _)| !taken(axis)) {
                let level = !horizontal;
                let names = match &across {
                    // The table under the plot has them.
                    Across::Slots(_) if look.table.is_some() && !horizontal => Names {
                        lines: Vec::new(),
                        turn: 0.0,
                        thickness: 0.0,
                    },
                    Across::Slots(slots) => {
                        canvas.names(slots, axis_look, slots.slot() * across_length)
                    }
                    Across::Numbers(ruler) => numbers(ruler, &axis_look.font, &write_across, level),
                };
                let ends = match &across {
                    Across::Slots(slots) if !slots.on_edges || names.turn != 0.0 => 0.0,
                    _ => half_of_last(&names, &axis_look.font),
                };
                // A turned name reaches to the left of its category.
                let reach = match &across {
                    Across::Slots(slots) if names.turn < 0.0 && names.turn > -89.0 => names
                        .lines
                        .iter()
                        .take(3)
                        .map(|(at, lines)| {
                            let cos = names.turn.to_radians().cos();
                            LABEL_EDGE
                                + axis_look.font.width(&lines[0]) * cos
                                + 0.3 * axis_look.font.line(&lines[0])
                                - slots.at(*at) * across_length
                        })
                        .fold(0.0, f64::max),
                    _ => 0.0,
                };
                drawn.push(Drawn {
                    axis,
                    look: axis_look,
                    level,
                    place: if depth {
                        Place::at_the_box(level, false)
                    } else {
                        place_of(axis_look, level, &Across::Numbers(up))
                    },
                    names,
                    across: true,
                    pair: index,
                    ends,
                    reach,
                });
            }
            if let Some((axis, axis_look)) = pair
                .up
                .filter(|(axis, _)| !(depth && chart.view.from_above()) && !taken(axis))
            {
                let names = numbers(&up, &axis_look.font, &write, horizontal);
                let ends = if horizontal {
                    half_of_last(&names, &axis_look.font)
                } else {
                    axis_look.font.line("0") / 2.0
                };
                drawn.push(Drawn {
                    axis,
                    look: axis_look,
                    level: horizontal,
                    place: if depth {
                        Place::at_the_box(horizontal, behind)
                    } else {
                        place_of(axis_look, horizontal, &across)
                    },
                    names,
                    across: false,
                    pair: index,
                    ends,
                    reach: 0.0,
                });
            }
            rulers.push((across, up));
        }
        let mut next = plot_area(look, frame, room, &drawn);
        if let Some(rows) = rows.as_ref().filter(|_| look.plot_place.is_none()) {
            let taken = PLOT_EDGE + rows.width + ROWS_EDGE;
            let (mut left, mut right) = (next[0], next[0] + next[2]);
            if rows.right(chart) {
                right = right.min(room.right - taken);
            } else {
                left = left.max(room.left + taken);
            }
            next[0] = left;
            next[2] = (right - left).max(4.0);
        }
        if let Some(table) = look.table.as_ref().filter(|_| !horizontal) {
            let (row, first) = table_size(chart, table);
            let left = (room.left + first + PLOT_EDGE + 6.0).max(next[0]);
            let tall = row * (chart.series.len() + 1) as f64 + TABLE_EDGE;
            if look.plot_place.is_none() {
                next = [
                    left,
                    next[1],
                    (next[0] + next[2] - left).max(4.0),
                    (room.bottom - tall - next[1]).max(4.0),
                ];
            }
        }
        let moved = (0..4)
            .map(|index| (next[index] - plot[index]).abs())
            .fold(0.0, f64::max);
        plot = next;
        if depth && let Some(scene) = scene_in(chart, plot, &rulers) {
            let (from, to) = (scene.category_at(0.0), scene.category_at(1.0));
            front = if horizontal {
                (from.1 - to.1).abs() / plot[3]
            } else {
                (from.0 - to.0).abs() / plot[2]
            };
        }
        if moved < 0.01 {
            break;
        }
    }

    push_box(
        &look.plot.over(&chart.standard_plot),
        plot,
        format!("{id_prefix}-plot"),
        "chart-plot",
        nodes,
    );
    let mut screen = Screen {
        plot,
        horizontal,
        scene: None,
    };
    if depth {
        if let Some(scene) = scene_in(chart, plot, &rulers) {
            screen.plot = scene.front().unwrap_or(plot);
            screen.scene = Some(scene);
        }
        let painter = Painter {
            canvas: &canvas,
            screen: &screen,
            values: &values,
        };
        let mut labels = Vec::new();
        painter.solids(id_prefix, nodes, &mut labels);
        axis_lines(&drawn, &rulers, &screen, id_prefix, nodes);
        nodes.append(&mut labels);
        axis_labels(&drawn, &rulers, &screen, id_prefix, nodes);
        if let (Some(rows), Some(scene)) = (&rows, &screen.scene) {
            rows.draw(scene, id_prefix, nodes);
        }
        axis_titles(&drawn, frame, room, &screen, id_prefix, nodes);
        if let (Some(table), Across::Slots(slots)) = (&look.table, &rulers[0].0) {
            push_table(&canvas, table, slots, &screen, id_prefix, nodes);
        }
        return;
    }
    gridlines(&drawn, &rulers, &screen, id_prefix, nodes);

    // Areas lie under columns, and lines and points over them.
    let mut order = pairs
        .iter()
        .enumerate()
        .flat_map(|(pair, item)| item.groups.iter().map(move |group| (pair, *group)))
        .collect::<Vec<_>>();
    order.sort_by_key(|(pair, group)| {
        (
            match group_of(chart, *group).kind {
                ChartKind::Area => 0,
                ChartKind::Bar => 1,
                _ => 2,
            },
            *pair,
            *group,
        )
    });
    let first = order.iter().map(|(_, group)| *group).min().unwrap_or(0);
    let painter = Painter {
        canvas: &canvas,
        screen: &screen,
        values: &values,
    };
    let mut labels = Vec::new();
    let mut lines = Vec::new();
    for (pair, group) in order {
        let prefix = if group == first {
            id_prefix.to_owned()
        } else {
            format!("{id_prefix}-g{}", group + 1)
        };
        let (across, up) = &rulers[pair];
        let kind = group_of(chart, group).kind;
        let target = if matches!(kind, ChartKind::Area | ChartKind::Bar) {
            &mut *nodes
        } else {
            &mut lines
        };
        match kind {
            ChartKind::Bar => painter.bars(group, across, up, &prefix, target, &mut labels),
            ChartKind::Area => painter.areas(group, across, up, &prefix, target, &mut labels),
            _ => painter.lines(group, across, up, &prefix, target, &mut labels),
        }
    }
    axis_lines(&drawn, &rulers, &screen, id_prefix, nodes);
    nodes.append(&mut lines);
    nodes.append(&mut labels);
    axis_labels(&drawn, &rulers, &screen, id_prefix, nodes);
    axis_titles(&drawn, frame, room, &screen, id_prefix, nodes);
    if let (Some(table), Across::Slots(slots)) = (&look.table, &rulers[0].0) {
        push_table(&canvas, table, slots, &screen, id_prefix, nodes);
    }
}

fn horizontal_of(chart: &ChartData) -> bool {
    chart
        .groups
        .first()
        .is_some_and(|group| group.horizontal_bars)
}

/// The box of a chart with depth inside `plot`.
fn scene_in<'a>(
    chart: &'a ChartData,
    plot: Box4,
    rulers: &[(Across, Ruler)],
) -> Option<solid::Scene<'a>> {
    let mut contents = solid::Contents::new(chart, 100.0, 20.0)?;
    contents.scale = rulers.first()?.1.scale;
    Some(contents.stand(plot))
}

/// The axis of the series of a chart with depth, down a side of its floor.
struct Rows<'a> {
    look: &'a AxisLook,
    width: f64,
}

impl<'a> Rows<'a> {
    fn of(chart: &'a ChartData, look: &'a ChartLook) -> Option<Self> {
        let contents = solid::Contents::new(chart, 100.0, 20.0)?;
        let axis = find_axis(chart, chart.groups.first()?.axis_ids.get(2))?;
        let axis_look = look.axes.get(&axis.id)?;
        if !contents.in_rows() || axis.deleted {
            return None;
        }
        let width = if axis_look.side == LabelSide::None {
            0.0
        } else {
            chart
                .series
                .iter()
                .map(|series| axis_look.font.width(&series.name))
                .fold(0.0, f64::max)
        };
        Some(Self {
            look: axis_look,
            width,
        })
    }

    fn right(&self, chart: &ChartData) -> bool {
        chart.view.rows_right()
    }

    fn draw(&self, scene: &solid::Scene<'_>, id_prefix: &str, nodes: &mut Vec<Node>) {
        let right = scene.rows_right();
        let out = if right { 1.0 } else { -1.0 };
        if is_drawn(&self.look.line) {
            let (from, to) = (scene.row_at(0.0), scene.row_at(1.0));
            let mut d = format!(
                "M {} {} L {} {}",
                number(from.0),
                number(from.1),
                number(to.0),
                number(to.1)
            );
            if self.look.major != Tick::None {
                for share in scene.row_marks() {
                    let (x, y) = scene.row_at(share);
                    d.push_str(&format!(
                        " M {} {} H {}",
                        number(x),
                        number(y),
                        number(x + TICK * out)
                    ));
                }
            }
            nodes.push(path_node(
                format!("{id_prefix}-series-axis"),
                d,
                Paint::None,
                self.look.line.clone(),
                "chart-axis",
            ));
        }
        if self.width <= 0.0 {
            return;
        }
        let font = &self.look.font;
        let names = scene.rows();
        let apart = names
            .windows(2)
            .map(|pair| (scene.row_at(pair[0].0).1 - scene.row_at(pair[1].0).1).abs())
            .fold(f64::INFINITY, f64::min);
        // Names that would run into one another are left out.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let step = self
            .look
            .label_step
            .unwrap_or_else(|| (font.line("") / apart.max(0.1)).ceil().clamp(1.0, 1000.0) as usize);
        for (index, (share, name)) in names.iter().enumerate().step_by(step.max(1)) {
            let (x, y) = scene.row_at(*share);
            nodes.push(text(
                format!("{id_prefix}-series-{index}"),
                (x + side_gap(font) * out, y + middle_of(font)),
                name.as_str(),
                font,
                if right {
                    TextAnchor::Start
                } else {
                    TextAnchor::End
                },
                "chart-category-label",
            ));
        }
    }
}

/// Between an upright axis and its labels.
pub(super) fn side_gap(font: &Font) -> f64 {
    0.669 * font.line("0") + 0.121 * font.size
}

/// How far below the middle of a line of figures its baseline is.
pub(super) fn middle_of(font: &Font) -> f64 {
    0.31 * font.size
}

/// What the cells of the table under a plot leave around their words.
const CELL_SIDE: f64 = 2.0;
const CELL_TALL: f64 = 3.4;
/// From the edge of the chart to the table.
const TABLE_EDGE: f64 = 5.0;

/// How tall a row of the table is, and how wide its first column.
fn table_size(chart: &ChartData, table: &TableLook) -> (f64, f64) {
    let (widest, line) = chart
        .series
        .iter()
        .fold((0.0_f64, 0.0_f64), |most, series| {
            (
                most.0.max(table.font.width(&series.name)),
                most.1.max(table.font.line(&series.name)),
            )
        });
    let key = if table.keys {
        table.font.line("") * 0.65 + 2.0
    } else {
        0.0
    };
    (line + CELL_TALL, widest + CELL_SIDE * 2.0 + key)
}

/// The figures of the series under their categories.
fn push_table(
    canvas: &Canvas<'_>,
    table: &TableLook,
    slots: &Slots,
    screen: &Screen,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let chart = canvas.chart;
    let [x, y, width, height] = screen.plot;
    let (row, first) = table_size(chart, table);
    let (top, left) = (y + height, x - first);
    let count = slots.count.max(1.0);
    let rows = chart.series.len();
    let bottom = top + row * (rows + 1) as f64;
    let (up, _) = table.font.reach("0");
    let middle = |index: usize| x + width * (index as f64 + 0.5) / count;
    let mut d = Vec::new();
    if table.across || table.outline {
        for index in 1..=rows + 1 {
            if table.across || index == 1 || index == rows + 1 {
                let at = number(top + row * index as f64);
                d.push(format!("M {} {at} H {}", number(left), number(x + width)));
            }
        }
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let columns = count as usize;
    for index in 0..=columns {
        if table.upright || (table.outline && (index == 0 || index == columns)) {
            let at = number(x + width * index as f64 / count);
            d.push(format!("M {at} {} V {}", number(top), number(bottom)));
        }
    }
    if table.outline {
        d.push(format!(
            "M {} {} V {}",
            number(left),
            number(top + row),
            number(bottom)
        ));
    }
    if !d.is_empty() && is_drawn(&table.line) {
        nodes.push(path_node(
            format!("{id_prefix}-table"),
            d.join(" "),
            Paint::None,
            table.line.clone(),
            "chart-table",
        ));
    }
    let baseline = |index: usize| top + row * index as f64 + up + 0.8;
    for (index, _, name) in &slots.names {
        if *index < columns {
            nodes.push(text(
                format!("{id_prefix}-category-{index}"),
                (
                    middle(*index),
                    baseline(0) + if screen.scene.is_some() { 1.9 } else { 0.0 },
                ),
                name.as_str(),
                &table.font,
                TextAnchor::Middle,
                "chart-category-label",
            ));
        }
    }
    for (position, series) in chart.series.iter().enumerate() {
        let at = baseline(position + 1);
        let mut start = left + CELL_SIDE;
        if table.keys {
            start += 1.4;
            series_key(chart, canvas.look, position).push(
                format!("{id_prefix}-table-key-{position}"),
                (start, at),
                table.font.size,
                [table.font.line("") * 0.45; 2],
                nodes,
            );
            start += table.font.line("") * 0.65;
        }
        nodes.push(text(
            format!("{id_prefix}-table-name-{position}"),
            (start, at),
            series.name.as_str(),
            &table.font,
            TextAnchor::Start,
            "chart-table-text",
        ));
        for (index, value) in series.values.iter().enumerate().take(columns) {
            if let Some(value) = value {
                nodes.push(text(
                    format!("{id_prefix}-table-{position}-{index}"),
                    (middle(index), at),
                    formatted(*value, series.value_format.as_deref(), chart.date_1904),
                    &table.font,
                    TextAnchor::Middle,
                    "chart-table-text",
                ));
            }
        }
    }
}

fn half_of_last(names: &Names, font: &Font) -> f64 {
    names
        .lines
        .last()
        .map_or(0.0, |(_, lines)| font.width(&lines[0]) / 2.0)
}

/// The number at a tick.
pub(super) fn tick(value: f64, step: f64, format: Option<&str>) -> String {
    match format {
        Some(format) if !format.trim().is_empty() && !format.eq_ignore_ascii_case("general") => {
            super::super::xlsx::format_number_as(value, format, false)
        }
        _ => tick_text(value, step, None),
    }
}

/// The plot inside `room`, once the labels and titles have theirs.
fn plot_area(look: &ChartLook, frame: Box4, room: Room, drawn: &[Drawn<'_>]) -> Box4 {
    // What the labels of each side take, without and with the titles.
    let taken = |side: Side, titles: bool| {
        let mut most = 0.0_f64;
        for axis in drawn {
            let labels = axis.labelled() && axis.outside() && axis.place.labels == side;
            let thick = if labels {
                axis.names.thickness + axis.gap()
            } else {
                0.0
            };
            // A title stands beyond the labels, or by itself.
            let title = axis
                .title()
                .filter(|title| titles && !title.overlay && title_side(axis) == side);
            let here = match title {
                Some(title) => {
                    let line = title_line(title);
                    TITLE_EDGE
                        + if turned(title, axis) || matches!(side, Side::Top | Side::Bottom) {
                            line
                        } else {
                            words_width(title)
                        }
                        + if labels { TITLE_GAP + thick } else { 7.0 }
                }
                None if labels => LABEL_EDGE + thick,
                None => 0.0,
            };
            most = most.max(here);
        }
        most
    };
    // The labels at the ends of an axis need room beyond them.
    let beyond = |level: bool| {
        drawn
            .iter()
            .filter(|axis| axis.level == level && axis.labelled() && axis.ends > 0.0)
            .map(|axis| axis.ends + if level { PLOT_EDGE } else { END_EDGE })
            .fold(PLOT_EDGE, f64::max)
    };
    if let Some(place) = look.plot_place
        && let (Some(x), Some(y), Some(width), Some(height)) =
            (place.x, place.y, place.width, place.height)
    {
        let width = if place.edges[0] { width - x } else { width };
        let height = if place.edges[1] { height - y } else { height };
        let mut area = [
            frame[0] + x * frame[2],
            frame[1] + y * frame[3],
            (width * frame[2]).max(1.0),
            (height * frame[3]).max(1.0),
        ];
        if !place.inner {
            let labels = |side| (taken(side, false) - LABEL_EDGE).max(0.0);
            let [left, right, top, bottom] =
                [Side::Left, Side::Right, Side::Top, Side::Bottom].map(labels);
            area[0] += left;
            area[1] += top;
            area[2] = (area[2] - left - right).max(1.0);
            area[3] = (area[3] - top - bottom).max(1.0);
        }
        return area;
    }
    let left = room.left + taken(Side::Left, true).max(beyond(true));
    let right = room.right - taken(Side::Right, true).max(beyond(true));
    let top = room.top + taken(Side::Top, true).max(beyond(false));
    let bottom = room.bottom - taken(Side::Bottom, true).max(beyond(false));
    // The left end of a level axis needs less than what is there already.
    let left = left
        .min(if taken(Side::Left, true) > 0.0 {
            room.left + taken(Side::Left, true).max(PLOT_EDGE)
        } else {
            left
        })
        .max(
            drawn
                .iter()
                .filter(|axis| axis.labelled())
                .map(|axis| room.left + axis.reach)
                .fold(room.left, f64::max),
        );
    [left, top, (right - left).max(4.0), (bottom - top).max(4.0)]
}

fn title_side(axis: &Drawn<'_>) -> Side {
    match (axis.level, axis.place.along > 0.999) {
        (true, false) => Side::Bottom,
        (true, true) => Side::Top,
        (false, false) => Side::Left,
        (false, true) => Side::Right,
    }
}

/// Whether the title of an upright axis is written along it.
fn turned(title: &Words, axis: &Drawn<'_>) -> bool {
    !axis.level && title.turn != Some(0.0)
}

fn words_width(words: &Words) -> f64 {
    words
        .lines
        .iter()
        .map(|line| {
            line.iter()
                .map(|(font, text)| font.width(text))
                .sum::<f64>()
        })
        .fold(0.0, f64::max)
}

/// The plot on the page.
struct Screen<'a> {
    plot: Box4,
    horizontal: bool,
    /// The box of a chart with depth.
    scene: Option<solid::Scene<'a>>,
}

impl Screen<'_> {
    /// The point at `share` of an axis that stands at `along` of the other.
    fn on(&self, axis: &Drawn<'_>, share: f64, along: f64) -> (f64, f64) {
        if let Some(scene) = &self.scene {
            return if axis.across {
                scene.category_at(share)
            } else {
                scene.value_at(share)
            };
        }
        let [x, y, width, height] = self.plot;
        if axis.level {
            (x + share * width, y + height - along * height)
        } else {
            (x + along * width, y + height - share * height)
        }
    }

    /// `across` runs along the categories, `up` along the values.
    fn point(&self, across: f64, up: f64) -> (f64, f64) {
        let [x, y, width, height] = self.plot;
        if self.horizontal {
            (x + up * width, y + height - across * height)
        } else {
            (x + across * width, y + height - up * height)
        }
    }

    /// The line across the plot at `share` of an axis.
    fn rule(&self, level: bool, share: f64) -> String {
        let [x, y, width, height] = self.plot;
        if level {
            let at = number(x + share * width);
            format!("M {at} {} V {}", number(y + height), number(y))
        } else {
            let at = number(y + height - share * height);
            format!("M {} {at} H {}", number(x), number(x + width))
        }
    }
}

/// The shares of the major and minor ticks of an axis.
fn tick_shares(axis: &Drawn<'_>, rulers: &[(Across, Ruler)], minor: bool) -> Vec<f64> {
    let (across, up) = &rulers[axis.pair];
    let ruler = match (axis.across, across) {
        (true, Across::Slots(slots)) => {
            if minor {
                return Vec::new();
            }
            let count = if slots.on_edges {
                (slots.count - 1.0).max(1.0)
            } else {
                slots.count.max(1.0)
            };
            return slots
                .marks
                .iter()
                .map(|mark| slots.turned((mark / count).min(1.0)))
                .collect();
        }
        (true, Across::Numbers(ruler)) => ruler,
        (false, _) => up,
    };
    let values = if minor {
        ruler.minor(axis.look.minor_step)
    } else {
        ruler.ticks()
    };
    values
        .into_iter()
        .map(|value| ruler.share(value))
        .filter(|share| (-1e-6..=1.000_001).contains(share))
        .collect()
}

fn gridlines(
    drawn: &[Drawn<'_>],
    rulers: &[(Across, Ruler)],
    screen: &Screen,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    for axis in drawn {
        // An axis drawn over a gridline hides it.
        let covered = drawn
            .iter()
            .filter(|other| {
                other.pair == axis.pair
                    && other.across != axis.across
                    && !other.axis.deleted
                    && is_drawn(&other.look.line)
            })
            .map(|other| other.place.along)
            .next();
        for (minor, line) in [
            (true, axis.look.minor_grid.as_ref()),
            (false, axis.look.grid.as_ref()),
        ] {
            let Some(line) = line.filter(|line| is_drawn(line)) else {
                continue;
            };
            let d = tick_shares(axis, rulers, minor)
                .into_iter()
                .filter(|share| covered.is_none_or(|covered| (covered - share).abs() > 1e-6))
                .map(|share| screen.rule(axis.level, share))
                .collect::<Vec<_>>();
            if d.is_empty() {
                continue;
            }
            nodes.push(path_node(
                format!(
                    "{id_prefix}-{}{}gridlines{}",
                    if axis.across { "x-" } else { "" },
                    if minor { "minor-" } else { "" },
                    if axis.pair == 0 {
                        String::new()
                    } else {
                        format!("-{}", axis.pair + 1)
                    }
                ),
                d.join(" "),
                Paint::None,
                line.clone(),
                "chart-gridline",
            ));
        }
    }
}

fn axis_lines(
    drawn: &[Drawn<'_>],
    rulers: &[(Across, Ruler)],
    screen: &Screen,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    for axis in drawn {
        if axis.axis.deleted || !is_drawn(&axis.look.line) {
            continue;
        }
        let along = axis.place.along;
        let (from, to) = (screen.on(axis, 0.0, along), screen.on(axis, 1.0, along));
        let mut d = if axis.level && from.1 == to.1 {
            format!("M {} {} H {}", number(from.0), number(from.1), number(to.0))
        } else if from.0 == to.0 {
            format!("M {} {} V {}", number(from.0), number(from.1), number(to.1))
        } else {
            format!(
                "M {} {} L {} {}",
                number(from.0),
                number(from.1),
                number(to.0),
                number(to.1)
            )
        };
        // Tick marks point away from the plot.
        let outward = match (axis.level, axis.place.labels) {
            (true, Side::Top) | (false, Side::Left) => -1.0,
            _ => 1.0,
        };
        for (minor, mark, length) in [
            (true, axis.look.minor, TICK * 0.6),
            (false, axis.look.major, TICK),
        ] {
            let (out, inward) = match mark {
                Tick::None => continue,
                Tick::Out => (length, 0.0),
                Tick::In => (0.0, length),
                Tick::Cross => (length, length),
            };
            for share in tick_shares(axis, rulers, minor) {
                let (x, y) = screen.on(axis, share, along);
                if axis.level {
                    d.push_str(&format!(
                        " M {} {} V {}",
                        number(x),
                        number(y - inward * outward),
                        number(y + out * outward)
                    ));
                } else {
                    d.push_str(&format!(
                        " M {} {} H {}",
                        number(x - inward * outward),
                        number(y),
                        number(x + out * outward)
                    ));
                }
            }
        }
        nodes.push(path_node(
            format!(
                "{id_prefix}-{}{}",
                if axis.across { "category-axis" } else { "axes" },
                if axis.pair == 0 {
                    String::new()
                } else {
                    format!("-{}", axis.pair + 1)
                }
            ),
            d,
            Paint::None,
            axis.look.line.clone(),
            "chart-axis",
        ));
    }
}

fn axis_labels(
    drawn: &[Drawn<'_>],
    rulers: &[(Across, Ruler)],
    screen: &Screen,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    for axis in drawn {
        if !axis.labelled() {
            continue;
        }
        let font = &axis.look.font;
        let gap = axis.gap() * if axis.across { axis.look.offset } else { 1.0 };
        let (kind, name) = match (axis.across, &rulers[axis.pair].0) {
            (true, Across::Slots(_)) => ("chart-category-label", "category".to_owned()),
            (true, Across::Numbers(_)) => ("chart-value-label", "x-tick".to_owned()),
            (false, _) => (
                "chart-value-label",
                if axis.pair == 0 {
                    "value-tick".to_owned()
                } else {
                    format!("value{}-tick", axis.pair + 1)
                },
            ),
        };
        let name = if axis.across && axis.pair > 0 {
            format!("{name}-g{}", axis.pair + 1)
        } else {
            name
        };
        // Where the labels stand: at the axis, or at the side of the plot.
        let along = if axis.look.side == LabelSide::NextTo {
            axis.place.along
        } else {
            f64::from(u8::from(matches!(
                axis.place.labels,
                Side::Right | Side::Top
            )))
        };
        for (index, (value, lines)) in axis.names.lines.iter().enumerate() {
            let share = match (axis.across, &rulers[axis.pair]) {
                (true, (Across::Slots(slots), _)) => slots.at(*value),
                (true, (Across::Numbers(ruler), _)) | (false, (_, ruler)) => ruler.share(*value),
            };
            if !(-1e-6..=1.000_001).contains(&share) {
                continue;
            }
            let index = match (axis.across, &rulers[axis.pair].0) {
                (true, Across::Slots(slots)) => slots
                    .names
                    .iter()
                    .position(|(_, at, _)| at == value)
                    .unwrap_or(index),
                _ => index,
            };
            let id = format!("{id_prefix}-{name}-{index}");
            let (up, down) = lines
                .iter()
                .map(|line| font.reach(line))
                .fold(font.reach(""), |most, reach| {
                    (most.0.max(reach.0), most.1.max(reach.1))
                });
            let line_height = up + down;
            if axis.level {
                let (at, mut edge) = screen.on(axis, share, along);
                if screen.scene.is_some() {
                    // A label under a steep edge goes down until it is clear.
                    let (from, to) = (screen.on(axis, 0.0, along), screen.on(axis, 1.0, along));
                    let slope = ((to.1 - from.1) / (to.0 - from.0).abs().max(1e-6)).abs();
                    let half = lines
                        .iter()
                        .map(|line| font.width(line))
                        .fold(0.0, f64::max)
                        / 2.0;
                    edge += (half * slope.min(3.0) - 0.8).max(0.0);
                }
                let below = axis.place.labels == Side::Bottom;
                if axis.names.turn != 0.0 {
                    push_turned(
                        &id,
                        &lines[0],
                        font,
                        (at, edge + if below { gap } else { -gap }),
                        axis.names.turn,
                        below,
                        kind,
                        nodes,
                    );
                    continue;
                }
                let block = line_height * lines.len() as f64;
                let mut baseline = if below {
                    edge + gap + up + 0.03 * line_height
                } else {
                    // Above the plot the labels stand a little higher.
                    edge - gap - 0.18 * font.size - block + up
                };
                for (line, words) in lines.iter().enumerate() {
                    nodes.push(text(
                        line_id(&id, line),
                        (at, baseline),
                        words.as_str(),
                        font,
                        TextAnchor::Middle,
                        kind,
                    ));
                    baseline += line_height;
                }
            } else {
                let (edge, at) = screen.on(axis, share, along);
                let left = axis.place.labels == Side::Left;
                let middle = at + middle_of(font);
                let mut baseline = middle - line_height * (lines.len() - 1) as f64 / 2.0;
                for (line, words) in lines.iter().enumerate() {
                    nodes.push(text(
                        line_id(&id, line),
                        (if left { edge - gap } else { edge + gap }, baseline),
                        words.as_str(),
                        font,
                        if left {
                            TextAnchor::End
                        } else {
                            TextAnchor::Start
                        },
                        kind,
                    ));
                    baseline += line_height;
                }
            }
        }
    }
}

fn line_id(id: &str, line: usize) -> String {
    if line == 0 {
        id.to_owned()
    } else {
        format!("{id}-{line}")
    }
}

/// A name that is turned to stand under its category, with its end (or its
/// start, where it runs down) at the axis.
#[allow(clippy::too_many_arguments)]
fn push_turned(
    id: &str,
    name: &str,
    font: &Font,
    (x, y): (f64, f64),
    turn: f64,
    below: bool,
    kind: &str,
    nodes: &mut Vec<Node>,
) {
    let (up, down) = font.reach(name);
    let (sin, cos) = turn.to_radians().sin_cos();
    // The end that is next to the axis.
    let ends_here = (turn < 0.0) == below;
    let anchor = if ends_here {
        TextAnchor::End
    } else {
        TextAnchor::Start
    };
    // The middle of the end of the line of text is under the category, and
    // its corner touches the room of the labels.
    let middle = (up - down) / 2.0;
    let reach = (up + down) / 2.0 * cos.abs();
    let at = (
        x - sin * middle * if cos.abs() < 0.01 { 1.0 } else { 0.45 },
        if below {
            y + reach + cos * middle
        } else {
            y - reach + cos * middle
        },
    );
    nodes.push(words_node(
        id.to_owned(),
        at,
        vec![font.run(name.to_owned())],
        anchor,
        turn,
        kind,
    ));
}

fn axis_titles(
    drawn: &[Drawn<'_>],
    frame: Box4,
    room: Room,
    screen: &Screen,
    id_prefix: &str,
    nodes: &mut Vec<Node>,
) {
    let [x, y, width, height] = screen.plot;
    for axis in drawn {
        let Some(title) = axis.title() else { continue };
        let name = match (axis.across, axis.pair) {
            (true, 0) => "category-title".to_owned(),
            (false, 0) => "value-title".to_owned(),
            (true, pair) => format!("category{}-title", pair + 1),
            (false, pair) => format!("value{}-title", pair + 1),
        };
        let side = title_side(axis);
        let line = title_line(title) / title.lines.len().max(1) as f64;
        let all = title
            .lines
            .iter()
            .flatten()
            .map(|(_, text)| text.as_str())
            .collect::<String>();
        let first = title
            .lines
            .iter()
            .flatten()
            .map(|(font, _)| font)
            .next()
            .unwrap_or(&title.font);
        let (up, _) = first.reach(&all);
        let tall = line * title.lines.len() as f64;
        let along = turned(title, axis);
        // The box of the words: its near corner and its middle.
        let (mut cx, mut cy) = match side {
            Side::Bottom => (x + width / 2.0, room.bottom - TITLE_EDGE - tall / 2.0),
            Side::Top => (x + width / 2.0, room.top + TITLE_EDGE + tall / 2.0),
            Side::Left | Side::Right => {
                let across = if along { tall } else { words_width(title) };
                let edge = TITLE_EDGE + across / 2.0;
                (
                    if side == Side::Left {
                        room.left + edge
                    } else {
                        room.right - edge
                    },
                    y + height / 2.0,
                )
            }
        };
        if let Some(place) = title.place {
            let (half_width, half_height) = if along {
                (tall / 2.0, words_width(title) / 2.0)
            } else {
                (words_width(title) / 2.0, tall / 2.0)
            };
            if let Some(share) = place.x {
                cx = if place.absolute[0] {
                    frame[0] + share * frame[2] + 4.0 + half_width
                } else {
                    cx + share * frame[2]
                };
            }
            if let Some(share) = place.y {
                cy = if place.absolute[1] {
                    frame[1] + share * frame[3] + 4.0 + half_height
                } else {
                    cy + share * frame[3]
                };
            }
        }
        let turn = if along {
            title.turn.filter(|turn| *turn != 0.0).unwrap_or(-90.0)
        } else {
            title.turn.filter(|_| axis.level).unwrap_or(0.0)
        };
        let (sin, cos) = turn.to_radians().sin_cos();
        for (index, words) in title.lines.iter().enumerate() {
            if words.is_empty() {
                continue;
            }
            let down = index as f64 * line + up - tall / 2.0;
            nodes.push(words_node(
                line_id(&format!("{id_prefix}-{name}"), index),
                (cx - sin * down, cy + cos * down),
                words
                    .iter()
                    .map(|(font, text)| font.run(text.clone()))
                    .collect(),
                TextAnchor::Middle,
                turn,
                "chart-axis-title",
            ));
        }
    }
}

/// The settings of a series' labels, and the key that they may show.
pub(super) struct Labelled<'a> {
    pub settings: LabelSettings<'a>,
    pub key: Option<Key>,
}

/// The labels of the points of a series.
pub(super) fn labelled<'a>(
    chart: &'a ChartData,
    look: &'a ChartLook,
    position: usize,
) -> Labelled<'a> {
    let series = &chart.series[position];
    let group = &chart.groups[series.group];
    let own = look
        .series
        .get(position)
        .and_then(|series| series.labels.as_ref());
    let settings = LabelSettings {
        shown: if series.labels.set || own.is_some_and(|own| own.all_deleted) {
            series.labels
        } else {
            group.labels
        },
        look: own.or_else(|| {
            look.groups
                .get(series.group)
                .and_then(|group| group.labels.as_ref())
        }),
        font: &look.font,
        value_format: series.value_format.as_deref(),
        names: names(chart),
        date_1904: chart.date_1904,
    };
    Labelled {
        key: settings
            .look
            .is_some_and(|look| look.legend_key)
            .then(|| series_key(chart, look, position)),
        settings,
    }
}

/// Draws the series of the groups.
struct Painter<'a> {
    canvas: &'a Canvas<'a>,
    screen: &'a Screen<'a>,
    values: &'a [Vec<Values>],
}

impl<'a> Painter<'a> {
    fn labels(&self, position: usize) -> Labelled<'a> {
        labelled(self.canvas.chart, self.canvas.look, position)
    }

    fn across(&self, across: &Across, position: usize, index: usize) -> f64 {
        match across {
            Across::Slots(slots) => slots.of(index),
            Across::Numbers(ruler) => ruler.share(
                self.canvas.chart.series[position]
                    .x_values
                    .get(index)
                    .copied()
                    .flatten()
                    .unwrap_or(index as f64 + 1.0),
            ),
        }
    }

    /// The box of a chart with depth, with what is in it.
    fn solids(&self, prefix: &str, nodes: &mut Vec<Node>, labels: &mut Vec<Node>) {
        let Some(scene) = &self.screen.scene else {
            return;
        };
        scene.walls(prefix, nodes);
        let first = nodes.len();
        let spots = scene.figures(prefix, nodes);
        for node in &mut nodes[first..] {
            outline(node, self.canvas.look, prefix);
        }
        for spot in spots {
            let settings = self.labels(spot.series);
            let data = &self.canvas.chart.series[spot.series];
            let value = data
                .values
                .get(spot.category)
                .copied()
                .flatten()
                .unwrap_or(spot.value);
            if let Some(label) = settings.settings.label(data, spot.category, value, None) {
                label.push(
                    &format!("{prefix}-label-{}-{}", spot.series, spot.category),
                    spot.at,
                    spot.toward,
                    0.0,
                    self.canvas.frame,
                    settings.key.as_ref(),
                    labels,
                );
            }
        }
    }

    fn bars(
        &self,
        group_index: usize,
        across: &Across,
        up: &Ruler,
        prefix: &str,
        nodes: &mut Vec<Node>,
        labels: &mut Vec<Node>,
    ) {
        let (chart, look) = (self.canvas.chart, self.canvas.look);
        let group = &chart.groups[group_index];
        let members = &self.values[group_index];
        let Across::Slots(slots) = across else { return };
        let stacked = group.grouping != BarGrouping::Clustered;
        let settings = look.groups.get(group_index);
        let gap = settings.and_then(|look| look.gap).unwrap_or(1.5);
        let overlap = settings.and_then(|look| look.overlap).unwrap_or(0.0);
        let count = members.len() as f64;
        // A cluster is as wide as its bars, less what they overlap.
        let cluster = count - (count - 1.0) * overlap;
        let bar = slots.slot() / (cluster + gap);
        let mut tops: HashMapLine = Vec::new();
        for (order, series) in members.iter().enumerate() {
            let position = series.position;
            let varied = varied(chart, position);
            let settings = self.labels(position);
            let inverted = look
                .series
                .get(position)
                .is_some_and(|series| series.invert_negative);
            for (point, span) in series.spans.iter().enumerate() {
                let Some((foot, top)) = span else { continue };
                let middle = slots.of(point);
                if !middle.is_finite() {
                    continue;
                }
                let offset = (order as f64 * (1.0 - overlap) + 0.5 - cluster / 2.0) * bar;
                let centre = middle + if slots.reversed { -offset } else { offset };
                let (low, high) = (up.held(foot.min(*top)), up.held(foot.max(*top)));
                let (x1, y1) = self.screen.point(centre - bar / 2.0, low.min(high));
                let (x2, y2) = self.screen.point(centre + bar / 2.0, low.max(high));
                let area = [x1.min(x2), y1.min(y2), (x2 - x1).abs(), (y2 - y1).abs()];
                let mut shape = point_shape(chart, look, position, point, varied);
                let value = chart.series[position]
                    .values
                    .get(point)
                    .copied()
                    .flatten()
                    .unwrap_or(0.0);
                if value < 0.0 && inverted {
                    let own = look.series[position]
                        .points
                        .get(&point)
                        .is_some_and(|(shape, _)| shape.fill.is_some());
                    if !own {
                        let line = match &shape.fill {
                            Some(Paint::Solid { color, .. }) => color.clone(),
                            _ => "#000000".into(),
                        };
                        shape.fill = look.series[position]
                            .inverted
                            .clone()
                            .or_else(|| Some(Paint::solid("#FFFFFF")));
                        shape
                            .line
                            .get_or_insert_with(|| super::look::plain_stroke(&line, 0.75));
                    }
                }
                nodes.push(path_node(
                    format!("{prefix}-bar-{position}-{point}"),
                    rectangle(area[0], area[1], area[2], area[3]),
                    paint_over(&shape.fill.unwrap_or_default(), area),
                    shape.line.unwrap_or_default(),
                    "chart-bar",
                ));
                tops.push((order, point, self.screen.point(centre, up.held(*top)), bar));
                if let Some(label) =
                    settings
                        .settings
                        .label(&chart.series[position], point, value, None)
                {
                    let place = label
                        .position
                        .unwrap_or(if stacked { "ctr" } else { "outEnd" });
                    let grows =
                        (up.share(*top) >= up.share(*foot)) == (value >= 0.0 || top != foot);
                    let grows = if top == foot {
                        value >= 0.0
                    } else {
                        grows && top > foot || !grows && top < foot
                    };
                    let grows = grows != up.reversed;
                    let away = match (self.screen.horizontal, grows) {
                        (true, true) => Toward::Right,
                        (true, false) => Toward::Left,
                        (false, true) => Toward::Up,
                        (false, false) => Toward::Down,
                    };
                    let back = match away {
                        Toward::Right => Toward::Left,
                        Toward::Left => Toward::Right,
                        Toward::Up => Toward::Down,
                        _ => Toward::Up,
                    };
                    let end = self.screen.point(centre, up.held(*top));
                    let base = self.screen.point(centre, up.held(*foot));
                    let centre = ((end.0 + base.0) / 2.0, (end.1 + base.1) / 2.0);
                    let (at, toward) = match place {
                        "ctr" => (centre, Toward::Middle),
                        "inEnd" => (end, back),
                        "inBase" => (base, away),
                        _ => (end, away),
                    };
                    label.push(
                        &format!("{prefix}-label-{position}-{point}"),
                        at,
                        toward,
                        0.0,
                        self.canvas.frame,
                        settings.key.as_ref(),
                        labels,
                    );
                }
            }
            self.extras(group_index, series, across, up, prefix, nodes);
        }
        if let Some(line) = settings.and_then(|look| look.series_lines.as_ref())
            && stacked
        {
            let d = tops
                .iter()
                .filter_map(|(order, point, (x, y), _)| {
                    let (_, _, (nx, ny), _) = tops
                        .iter()
                        .find(|(o, p, _, _)| o == order && *p == point + 1)?;
                    let half = bar / 2.0;
                    let ((x1, y1), (x2, y2)) = if self.screen.horizontal {
                        let half = half * self.screen.plot[3];
                        ((*x, y - half), (*nx, ny + half))
                    } else {
                        let half = half * self.screen.plot[2];
                        ((x + half, *y), (nx - half, *ny))
                    };
                    Some(format!(
                        "M {} {} L {} {}",
                        number(x1),
                        number(y1),
                        number(x2),
                        number(y2)
                    ))
                })
                .collect::<Vec<_>>()
                .join(" ");
            if !d.is_empty() {
                nodes.push(path_node(
                    format!("{prefix}-series-lines"),
                    d,
                    Paint::None,
                    line.clone(),
                    "chart-series-line",
                ));
            }
        }
    }

    fn areas(
        &self,
        group_index: usize,
        across: &Across,
        up: &Ruler,
        prefix: &str,
        nodes: &mut Vec<Node>,
        labels: &mut Vec<Node>,
    ) {
        let (chart, look) = (self.canvas.chart, self.canvas.look);
        let members = &self.values[group_index];
        let stacked = chart.groups[group_index].grouping != BarGrouping::Clustered;
        let mut painted = Vec::new();
        for series in members {
            let position = series.position;
            let mut there = Vec::new();
            let mut back = Vec::new();
            for (point, span) in series.spans.iter().enumerate() {
                let Some((foot, top)) = span else { continue };
                let along = self.across(across, position, point);
                if !along.is_finite() {
                    continue;
                }
                there.push(self.screen.point(along, up.held(*top)));
                back.push(self.screen.point(along, up.held(*foot)));
            }
            if there.is_empty() {
                continue;
            }
            // Down to the axis, along it when nothing is below.
            if !stacked && back.len() > 2 {
                back = vec![back[0], back[back.len() - 1]];
            }
            let mut d = polyline(&there);
            for (x, y) in back.iter().rev() {
                d.push_str(&format!(" L {} {}", number(*x), number(*y)));
            }
            d.push_str(" Z");
            let shape = point_shape(chart, look, position, usize::MAX, None);
            let area = bounds(there.iter().chain(&back));
            painted.push((
                position,
                path_node(
                    format!("{prefix}-area-{position}"),
                    d,
                    paint_over(&shape.fill.unwrap_or_default(), area),
                    shape.line.unwrap_or_default(),
                    "chart-area",
                ),
            ));
            let settings = self.labels(position);
            let middle = there.len() / 2;
            for (point, ((x, y), (_, base))) in there.iter().zip(back.iter().cycle()).enumerate() {
                let value = chart.series[position]
                    .values
                    .get(point)
                    .copied()
                    .flatten()
                    .unwrap_or(0.0);
                let _ = middle;
                if let Some(label) =
                    settings
                        .settings
                        .label(&chart.series[position], point, value, None)
                {
                    label.push(
                        &format!("{prefix}-label-{position}-{point}"),
                        (*x, (y + base) / 2.0),
                        Toward::Middle,
                        0.0,
                        self.canvas.frame,
                        settings.key.as_ref(),
                        labels,
                    );
                }
            }
        }
        nodes.extend(painted.into_iter().map(|(_, node)| node));
        if let Some(line) = look
            .groups
            .get(group_index)
            .and_then(|look| look.drop_lines.as_ref())
        {
            self.drops(group_index, across, up, line, prefix, nodes);
        }
    }

    /// Lines from the highest point of each category down to the axis.
    fn drops(
        &self,
        group_index: usize,
        across: &Across,
        up: &Ruler,
        line: &Stroke,
        prefix: &str,
        nodes: &mut Vec<Node>,
    ) {
        let members = &self.values[group_index];
        let count = members.iter().map(|one| one.spans.len()).max().unwrap_or(0);
        let foot = up.held(0.0);
        let d = (0..count)
            .filter_map(|point| {
                let top = members
                    .iter()
                    .filter_map(|series| series.spans.get(point).copied().flatten())
                    .map(|(_, top)| top)
                    .fold(None, |most: Option<f64>, top| {
                        Some(most.map_or(top, |most| most.max(top)))
                    })?;
                let along = self.across(across, members[0].position, point);
                let (x1, y1) = self.screen.point(along, up.held(top));
                let (x2, y2) = self.screen.point(along, foot);
                along.is_finite().then(|| {
                    format!(
                        "M {} {} L {} {}",
                        number(x1),
                        number(y1),
                        number(x2),
                        number(y2)
                    )
                })
            })
            .collect::<Vec<_>>()
            .join(" ");
        if !d.is_empty() {
            nodes.push(path_node(
                format!("{prefix}-drop-lines"),
                d,
                Paint::None,
                line.clone(),
                "chart-drop-line",
            ));
        }
    }

    #[allow(clippy::too_many_lines)]
    fn lines(
        &self,
        group_index: usize,
        across: &Across,
        up: &Ruler,
        prefix: &str,
        nodes: &mut Vec<Node>,
        labels: &mut Vec<Node>,
    ) {
        let (chart, look) = (self.canvas.chart, self.canvas.look);
        let group = &chart.groups[group_index];
        let settings = look.groups.get(group_index);
        self.ranges(group_index, across, up, prefix, nodes);
        if let Some(line) = settings.and_then(|look| look.drop_lines.as_ref()) {
            self.drops(group_index, across, up, line, prefix, nodes);
        }
        let bubbles = group.kind == ChartKind::Bubble;
        let largest = self.values[group_index]
            .iter()
            .flat_map(|series| chart.series[series.position].sizes.iter().flatten())
            .copied()
            .fold(0.0, f64::max);
        for series in &self.values[group_index] {
            let position = series.position;
            let data = &chart.series[position];
            let points = series
                .spans
                .iter()
                .enumerate()
                .map(|(point, span)| {
                    let (_, top) = (*span)?;
                    let along = self.across(across, position, point);
                    if is_numeric(group.kind) && data.x_values.get(point) == Some(&None) {
                        return None;
                    }
                    let share = up.share(top);
                    (along.is_finite() && share.is_finite())
                        .then(|| self.screen.point(along, share.clamp(-1.0, 2.0)))
                })
                .collect::<Vec<_>>();
            let settings = self.labels(position);
            let push_label =
                |point: usize, reach: f64, standard: Toward, labels: &mut Vec<Node>| {
                    let Some(at) = points[point] else { return };
                    let value = data.values.get(point).copied().flatten().unwrap_or(0.0);
                    if let Some(label) = settings.settings.label(data, point, value, None) {
                        let toward = match label.position {
                            Some("t") => Toward::Up,
                            Some("b") => Toward::Down,
                            Some("l") => Toward::Left,
                            Some("r") => Toward::Right,
                            Some("ctr") => Toward::Middle,
                            _ => standard,
                        };
                        label.push(
                            &format!("{prefix}-label-{position}-{point}"),
                            at,
                            toward,
                            reach,
                            self.canvas.frame,
                            settings.key.as_ref(),
                            labels,
                        );
                    }
                };
            if bubbles {
                let plot = self.screen.plot;
                let biggest = plot[2].min(plot[3]) * 0.1316 * chart.bubble_scale.unwrap_or(1.0);
                for (point, at) in points.iter().enumerate() {
                    let (Some((x, y)), Some(Some(size))) = (at, data.sizes.get(point)) else {
                        continue;
                    };
                    if *size <= 0.0 || largest <= 0.0 {
                        continue;
                    }
                    let radius = biggest * (size / largest).sqrt();
                    let shape = point_shape(chart, look, position, point, varied(chart, position));
                    let area = [x - radius, y - radius, radius * 2.0, radius * 2.0];
                    nodes.push(path_node(
                        format!("{prefix}-bubble-{position}-{point}"),
                        super::circle(*x, *y, radius),
                        paint_over(&shape.fill.unwrap_or_default(), area),
                        shape.line.unwrap_or_default(),
                        "chart-bubble",
                    ));
                    push_label(point, radius, Toward::Right, labels);
                }
                continue;
            }
            let scatter = group.kind == ChartKind::Scatter;
            let line = series_line(chart, look, position);
            let given = look
                .series
                .get(position)
                .is_some_and(|series| series.shape.line.is_some());
            let hidden = scatter && group.scatter_style == ScatterStyle::Marker && !given
                || group.kind == ChartKind::Stock && !given;
            if is_drawn(&line) && !hidden {
                let mut runs: Vec<Vec<(f64, f64)>> = vec![Vec::new()];
                for point in &points {
                    match point {
                        Some(point) => {
                            if let Some(run) = runs.last_mut() {
                                run.push(*point);
                            }
                        }
                        None if look.gaps == Gaps::Span => {}
                        None => runs.push(Vec::new()),
                    }
                }
                // Points with looks of their own colour the line that leads
                // to them.
                let d = runs
                    .iter()
                    .filter(|run| run.len() > 1)
                    .map(|run| {
                        if data.smooth
                            || scatter
                                && matches!(
                                    group.scatter_style,
                                    ScatterStyle::Smooth | ScatterStyle::SmoothMarker
                                )
                        {
                            curve(run)
                        } else {
                            polyline(run)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                if !d.is_empty() {
                    nodes.push(path_node(
                        format!(
                            "{prefix}-{}-{position}",
                            if scatter { "scatter-line" } else { "line" }
                        ),
                        d,
                        Paint::None,
                        line.clone(),
                        if scatter {
                            "chart-scatter-line"
                        } else {
                            "chart-line"
                        },
                    ));
                }
            }
            self.extras(group_index, series, across, up, prefix, nodes);
            for (point, at) in points.iter().enumerate() {
                let Some(at) = at else { continue };
                let mark = series_mark(chart, look, position, Some(point)).filter(|_| {
                    group.kind != ChartKind::Stock
                        || look
                            .series
                            .get(position)
                            .is_some_and(|series| series.marker.symbol.is_some())
                });
                let reach = mark.as_ref().map_or(0.0, |mark| mark.size / 2.0);
                if let Some(mark) = mark {
                    nodes.push(mark.node(
                        format!(
                            "{prefix}-{}-{position}-{point}",
                            if scatter {
                                "scatter-point"
                            } else {
                                "line-point"
                            }
                        ),
                        *at,
                        if scatter {
                            "chart-scatter-point"
                        } else {
                            "chart-line-point"
                        },
                    ));
                }
                push_label(point, reach, Toward::Right, labels);
            }
        }
    }

    /// The lines between the highest and the lowest value of a day, and the
    /// boxes between its first and its last series.
    fn ranges(
        &self,
        group_index: usize,
        across: &Across,
        up: &Ruler,
        prefix: &str,
        nodes: &mut Vec<Node>,
    ) {
        let (chart, look) = (self.canvas.chart, self.canvas.look);
        let members = &self.values[group_index];
        let stock = chart.groups[group_index].kind == ChartKind::Stock;
        let settings = look.groups.get(group_index);
        let count = members.iter().map(|one| one.spans.len()).max().unwrap_or(0);
        let day = |point: usize| {
            members
                .iter()
                .filter_map(|series| series.spans.get(point).copied().flatten())
                .map(|(_, top)| top)
                .collect::<Vec<_>>()
        };
        let range = settings
            .and_then(|look| look.high_low.clone())
            .or_else(|| stock.then(|| super::look::plain_stroke("#000000", 0.75)));
        if let Some(line) = range.filter(is_drawn) {
            for point in 0..count {
                let values = day(point);
                let (low, high) = values.iter().copied().fold(NOTHING, merge);
                let along = self.across(across, members[0].position, point);
                if low.is_finite() && along.is_finite() && values.len() > 1 {
                    let (x, bottom) = self.screen.point(along, up.held(low));
                    let (_, top) = self.screen.point(along, up.held(high));
                    nodes.push(path_node(
                        format!("{prefix}-range-{point}"),
                        format!("M {} {} V {}", number(x), number(top), number(bottom)),
                        Paint::None,
                        line.clone(),
                        "chart-stock-range",
                    ));
                }
            }
        }
        let boxes = settings.and_then(|look| look.up_down.clone()).or_else(|| {
            (stock && members.len() == 4).then(|| (1.5, Shape::default(), Shape::default()))
        });
        let Some((gap, rising, falling)) = boxes.filter(|_| members.len() > 1) else {
            return;
        };
        let Across::Slots(slots) = across else { return };
        let half = slots.slot() / (1.0 + gap) / 2.0;
        for point in 0..count {
            let value = |series: &Values| series.spans.get(point).copied().flatten();
            let (Some((_, open)), Some((_, close))) =
                (value(&members[0]), value(&members[members.len() - 1]))
            else {
                continue;
            };
            let along = slots.of(point);
            if !along.is_finite() {
                continue;
            }
            let (x1, y1) = self.screen.point(along - half, up.held(open.max(close)));
            let (x2, y2) = self.screen.point(along + half, up.held(open.min(close)));
            let (shape, fill) = if close >= open {
                (&rising, "#FFFFFF")
            } else {
                (&falling, "#404040")
            };
            let shape = shape.over(&Shape {
                fill: Some(Paint::solid(fill)),
                line: Some(super::look::plain_stroke("#000000", 0.75)),
                line_width: None,
            });
            push_box(
                &shape,
                [
                    x1.min(x2),
                    y1.min(y2),
                    (x2 - x1).abs(),
                    (y2 - y1).abs().max(0.5),
                ],
                format!("{prefix}-box-{point}"),
                "chart-stock-box",
                nodes,
            );
        }
    }

    /// Error bars and trend lines.
    fn extras(
        &self,
        group_index: usize,
        series: &Values,
        across: &Across,
        up: &Ruler,
        prefix: &str,
        nodes: &mut Vec<Node>,
    ) {
        let (chart, look) = (self.canvas.chart, self.canvas.look);
        let Some(looks) = look.series.get(series.position) else {
            return;
        };
        let numeric = is_numeric(chart.groups[group_index].kind);
        let data = &chart.series[series.position];
        let x_of = |point: usize| {
            data.x_values
                .get(point)
                .copied()
                .flatten()
                .filter(|_| numeric)
                .unwrap_or(point as f64 + 1.0)
        };
        let points = series
            .spans
            .iter()
            .enumerate()
            .filter_map(|(point, span)| Some((x_of(point), (*span)?.1)))
            .collect::<Vec<_>>();
        for (index, errors) in looks.errors.iter().enumerate() {
            let mut d = Vec::new();
            for (point, span) in series.spans.iter().enumerate() {
                let Some((_, value)) = span else { continue };
                let base = if errors.across { x_of(point) } else { *value };
                let known = points
                    .iter()
                    .map(|(x, y)| if errors.across { *x } else { *y })
                    .collect::<Vec<_>>();
                let Some((minus, plus)) = trend::error_of(errors, base, point, &known) else {
                    continue;
                };
                let along = self.across(across, series.position, point);
                let ends = [
                    errors.minus.then_some(base - minus),
                    errors.plus.then_some(base + plus),
                ];
                for end in ends.into_iter().flatten() {
                    let (from, to) = if errors.across {
                        let Across::Numbers(ruler) = across else {
                            continue;
                        };
                        (
                            self.screen.point(along, up.held(*value)),
                            self.screen.point(ruler.held(end), up.held(*value)),
                        )
                    } else {
                        (
                            self.screen.point(along, up.held(*value)),
                            self.screen.point(along, up.held(end)),
                        )
                    };
                    d.push(polyline(&[from, to]));
                    if errors.cap {
                        const CAP: f64 = 2.5;
                        let level = (from.1 - to.1).abs() < (from.0 - to.0).abs();
                        d.push(if level {
                            polyline(&[(to.0, to.1 - CAP), (to.0, to.1 + CAP)])
                        } else {
                            polyline(&[(to.0 - CAP, to.1), (to.0 + CAP, to.1)])
                        });
                    }
                }
            }
            if !d.is_empty() && is_drawn(&errors.line) {
                nodes.push(path_node(
                    format!("{prefix}-errors-{}-{index}", series.position),
                    d.join(" "),
                    Paint::None,
                    errors.line.clone(),
                    "chart-error-bar",
                ));
            }
        }
        for (index, line) in looks.trends.iter().enumerate() {
            let traced = trend::points(line, &points)
                .into_iter()
                .filter_map(|(x, y)| {
                    let along = match across {
                        Across::Numbers(ruler) => ruler.share(x),
                        Across::Slots(slots) => slots.at(x - 1.0),
                    };
                    let share = up.share(y);
                    (along.is_finite() && (-0.001..=1.001).contains(&share))
                        .then(|| self.screen.point(along, share))
                })
                .collect::<Vec<_>>();
            if traced.len() > 1 && is_drawn(&line.line) {
                nodes.push(path_node(
                    format!("{prefix}-trend-{}-{index}", series.position),
                    polyline(&traced),
                    Paint::None,
                    line.line.clone(),
                    "chart-trend-line",
                ));
            }
        }
    }
}

/// A series' order, the point, its top and the width of its bar.
type HashMapLine = Vec<(usize, usize, (f64, f64), f64)>;

fn bounds<'a>(points: impl Iterator<Item = &'a (f64, f64)>) -> Box4 {
    let (mut across, mut down) = (NOTHING, NOTHING);
    for (x, y) in points {
        across = merge(across, *x);
        down = merge(down, *y);
    }
    [across.0, down.0, across.1 - across.0, down.1 - down.0]
}

fn polyline(points: &[(f64, f64)]) -> String {
    super::polyline(points, false)
}

/// A curve through the points, as Office smooths a line.
fn curve(points: &[(f64, f64)]) -> String {
    super::polyline(points, true)
}
