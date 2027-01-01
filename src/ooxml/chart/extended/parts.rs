//! What the charts of Office 2016 work out from their values: bins, boxes,
//! trees and the tiles of a treemap.

use std::collections::HashMap;

use super::Binning;
use crate::ooxml::chart::ChartSeries;
use crate::ooxml::chart::marks::formatted;

/// The most bins that a histogram is drawn with.
const MAX_BINS: usize = 1000;
/// The width of a tile against its height that Office aims at: every treemap
/// that was looked at comes out as with a value from 0.7 to 0.92.
const TILE_SHAPE: f64 = 0.8;

/// A number without the noise of its last digits.
fn clean(value: f64) -> f64 {
    format!("{value:.10e}").parse().unwrap_or(value)
}

/// The bins of `values`: their names and how many values each holds.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub(super) fn bins(values: &[f64], binning: Binning, format: Option<&str>) -> Vec<(String, f64)> {
    let written = |value: f64| formatted(value, format, false);
    let low = values.iter().copied().fold(f64::INFINITY, f64::min);
    let high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !low.is_finite() || !high.is_finite() {
        return Vec::new();
    }
    let from = binning.underflow.unwrap_or(low).max(low);
    let to = binning.overflow.unwrap_or(high).min(high).max(from);
    let size = binning.size.unwrap_or_else(|| {
        let size = binning.count.map_or_else(
            || {
                // Scott's rule.
                let count = values.len() as f64;
                let mean = values.iter().sum::<f64>() / count;
                let spread = values
                    .iter()
                    .map(|value| (value - mean).powi(2))
                    .sum::<f64>()
                    / (count - 1.0).max(1.0);
                3.49 * spread.sqrt() / count.cbrt()
            },
            |count| (to - from) / count as f64,
        );
        // The width that is worked out is written with two digits.
        if binning.count.is_none() && size > 0.0 {
            let unit = 10f64.powf(size.log10().floor() - 1.0);
            clean((size / unit).round() * unit)
        } else {
            size
        }
    });
    let count = if size > 0.0 && to > from {
        (((to - from) / size - 1e-9).ceil().max(1.0)).min(MAX_BINS as f64) as usize
    } else {
        1
    };
    let edge = |index: usize| clean(from + size * index as f64);
    let mut output = Vec::new();
    let mut under = 0.0;
    let mut over = 0.0;
    let mut held = vec![0.0; count];
    for value in values {
        if binning.underflow.is_some_and(|end| *value <= end) {
            under += 1.0;
        } else if binning.overflow.is_some_and(|end| *value > end) {
            over += 1.0;
        } else {
            let place = if size > 0.0 {
                (value - from) / size
            } else {
                0.0
            };
            let index = if binning.closed_left {
                (place + 1e-9).floor()
            } else {
                (place - 1e-9).ceil() - 1.0
            };
            held[(index.max(0.0) as usize).min(count - 1)] += 1.0;
        }
    }
    if let Some(end) = binning.underflow {
        output.push((format!("≤ {}", written(end)), under));
    }
    for (index, held) in held.into_iter().enumerate() {
        let (one, other) = (written(edge(index)), written(edge(index + 1)));
        let name = if binning.closed_left {
            let end = if index + 1 == count { ']' } else { ')' };
            format!("[{one}, {other}{end}")
        } else {
            let start = if index == 0 && binning.underflow.is_none() {
                '['
            } else {
                '('
            };
            format!("{start}{one}, {other}]")
        };
        output.push((name, held));
    }
    if let Some(end) = binning.overflow {
        output.push((format!("> {}", written(end)), over));
    }
    output
}

/// The sums of `series` by name, in the order in which the names come.
pub(super) fn sums(series: &ChartSeries) -> Vec<(String, f64)> {
    let mut places = HashMap::new();
    let mut output = Vec::<(String, f64)>::new();
    for (index, value) in series.values.iter().enumerate() {
        let name = name(series, index);
        let place = *places.entry(name.clone()).or_insert_with(|| {
            output.push((name, 0.0));
            output.len() - 1
        });
        output[place].1 += value.unwrap_or(0.0);
    }
    output
}

/// How deep the names of a series nest.
pub(super) fn levels(series: &ChartSeries) -> usize {
    (series.categories.len() / series.values.len().max(1)).max(1)
}

/// The innermost name of a point.
pub(super) fn name(series: &ChartSeries, index: usize) -> String {
    let levels = levels(series);
    series
        .categories
        .get(index * levels + levels - 1)
        .cloned()
        .flatten()
        .unwrap_or_else(|| {
            if series.categories.iter().all(Option::is_none) {
                (index + 1).to_string()
            } else {
                String::new()
            }
        })
}

/// The five numbers of a box, its mean, and the points that lie outside.
#[derive(Clone, Debug, Default)]
pub(super) struct Spread {
    pub low: f64,
    pub quartiles: [f64; 3],
    pub high: f64,
    pub mean: f64,
    pub inside: Vec<f64>,
    pub outside: Vec<f64>,
}

impl Spread {
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    pub fn of(values: impl Iterator<Item = f64>, inclusive: bool) -> Option<Self> {
        let mut values = values.collect::<Vec<_>>();
        values.sort_by(f64::total_cmp);
        let count = values.len() as f64;
        let (first, last) = (*values.first()?, *values.last()?);
        let quartile = |share: f64| {
            let place = if inclusive {
                share * (count - 1.0)
            } else {
                share * (count + 1.0) - 1.0
            }
            .clamp(0.0, count - 1.0);
            let below = values[place.floor() as usize];
            let above = values[place.ceil() as usize];
            below + (above - below) * place.fract()
        };
        let quartiles = [quartile(0.25), quartile(0.5), quartile(0.75)];
        let reach = (quartiles[2] - quartiles[0]) * 1.5;
        let (from, to) = (quartiles[0] - reach, quartiles[2] + reach);
        let (inside, outside) = values
            .iter()
            .partition::<Vec<f64>, _>(|value| (from..=to).contains(*value));
        Some(Self {
            low: inside.first().copied().unwrap_or(first).min(quartiles[0]),
            quartiles,
            high: inside.last().copied().unwrap_or(last).max(quartiles[2]),
            mean: values.iter().sum::<f64>() / count,
            inside,
            outside,
        })
    }
}

/// A name of a treemap or sunburst with what it holds.
#[derive(Clone, Debug, Default)]
pub(super) struct Branch {
    pub name: String,
    pub value: f64,
    /// The place of its first point, which its look goes by.
    pub index: usize,
    pub children: Vec<Branch>,
}

impl Branch {
    /// The names of `series` under one without a name.
    pub fn of(series: &ChartSeries) -> Self {
        let levels = levels(series);
        let mut root = Self::default();
        let mut before = vec![String::new(); levels];
        for (index, value) in series.values.iter().enumerate() {
            let Some(value) = value.filter(|value| *value > 0.0) else {
                continue;
            };
            let mut path = Vec::new();
            for level in 0..levels {
                let given = series
                    .categories
                    .get(index * levels + level)
                    .cloned()
                    .flatten()
                    .filter(|name| !name.trim().is_empty());
                match given {
                    Some(name) => {
                        before[level].clone_from(&name);
                        path.push(name);
                    }
                    // An empty cell repeats the one above it, but ends the
                    // names of a point that goes less deep.
                    None if level + 1 < levels && !before[level].is_empty() => {
                        path.push(before[level].clone());
                    }
                    None => break,
                }
            }
            if path.is_empty() {
                path.push((index + 1).to_string());
            }
            root.add(&path, value, index);
        }
        root
    }

    fn add(&mut self, path: &[String], value: f64, index: usize) {
        self.value += value;
        let Some((name, rest)) = path.split_first() else {
            return;
        };
        let place = self
            .children
            .iter()
            .position(|child| {
                child.name == *name && !(rest.is_empty() && child.children.is_empty())
            })
            .unwrap_or_else(|| {
                self.children.push(Self {
                    name: name.clone(),
                    index,
                    ..Self::default()
                });
                self.children.len() - 1
            });
        self.children[place].add(rest, value, index);
    }

    /// The largest first. Of equal ones the first comes first, or the last
    /// where they are taken `backwards`.
    pub fn sort(&mut self, backwards: bool) {
        if backwards {
            self.children.reverse();
        }
        self.children
            .sort_by(|one, other| other.value.total_cmp(&one.value));
        for child in &mut self.children {
            child.sort(backwards);
        }
    }

    pub fn depth(&self) -> usize {
        self.children
            .iter()
            .map(|child| child.depth() + 1)
            .max()
            .unwrap_or(0)
    }
}

/// Lays `values`, the largest first, into `area`, in rows along its shorter
/// side that take in more values as long as the shape of the tiles gains.
pub(super) fn tiles(values: &[f64], area: [f64; 4]) -> Vec<[f64; 4]> {
    let [mut x, mut y, mut width, mut height] = area;
    let total = values.iter().sum::<f64>();
    let mut output = Vec::with_capacity(values.len());
    if total <= 0.0 || width <= 0.0 || height <= 0.0 {
        return vec![[x, y, 0.0, 0.0]; values.len()];
    }
    let scale = width * height / total;
    let mut rest = values;
    while !rest.is_empty() {
        let side = width.min(height).max(1e-9);
        // How far the worst tile of a row is from its best shape.
        let strain = |row: &[f64]| {
            let deep = row.iter().sum::<f64>() * scale / side;
            row.iter()
                .map(|value| {
                    let long = (value * scale / deep).max(1e-12);
                    let shape = if width <= height {
                        long / deep
                    } else {
                        deep / long
                    };
                    (shape / TILE_SHAPE).max(TILE_SHAPE / shape)
                })
                .fold(0.0, f64::max)
        };
        let mut count = 1;
        let mut shape = strain(&rest[..1]);
        while count < rest.len() {
            let with = strain(&rest[..=count]);
            if with > shape {
                break;
            }
            shape = with;
            count += 1;
        }
        let sum = rest[..count].iter().sum::<f64>() * scale;
        let deep = sum / side;
        let mut along = 0.0;
        for value in &rest[..count] {
            let long = value * scale / deep.max(1e-9);
            output.push(if width <= height {
                [x + along, y, long, deep]
            } else {
                [x, y + along, deep, long]
            });
            along += long;
        }
        if width <= height {
            y += deep;
            height = (height - deep).max(0.0);
        } else {
            x += deep;
            width = (width - deep).max(0.0);
        }
        rest = &rest[count..];
    }
    output
}
