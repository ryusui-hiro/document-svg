//! The names under a category axis: on one line where they fit, wrapped where
//! that is enough, turned where it is not, and every second or third one
//! where even that is too close.

use super::axes::{TICK_FONT, text_width};
use super::{ChartData, text_node};
use crate::ir::{Node, TextAnchor};

const LINE: f64 = TICK_FONT * 1.2;
const MAX_LINES: usize = 3;

pub(super) struct CategoryLabels {
    /// Every how many categories one is named.
    pub(super) step: usize,
    /// The width that the lines of a name are kept to.
    room: f64,
    /// How far the names are turned, in degrees.
    turned: f64,
    /// The height of the band the names take.
    pub(super) height: f64,
    /// How far a turned name reaches to the left of its category.
    pub(super) reach: f64,
}

impl CategoryLabels {
    /// Names beside horizontal bars, `slot` apart.
    pub(super) fn down_the_side(slot: f64) -> Self {
        Self {
            step: step_for(LINE, slot),
            room: f64::INFINITY,
            turned: 0.0,
            height: 0.0,
            reach: 0.0,
        }
    }

    /// Names under the plot, `slot` apart.
    pub(super) fn along(chart: &ChartData, names: &[Option<String>], slot: f64) -> Self {
        let widest = names
            .iter()
            .flatten()
            .map(|name| text_width(name, TICK_FONT))
            .fold(0.0, f64::max);
        let one_line = |step| Self {
            step,
            room: f64::INFINITY,
            turned: 0.0,
            height: TICK_FONT + 7.0,
            reach: 0.0,
        };
        if widest <= slot - 2.0 {
            return one_line(1);
        }
        // Dates and numbers run on, so that some of them say it all.
        if chart
            .series
            .iter()
            .any(|series| series.category_format.is_some())
        {
            return one_line(step_for(widest + 6.0, slot));
        }
        let room = slot - 2.0;
        let lines = names
            .iter()
            .flatten()
            .map(|name| wrapped(name, room).map(|lines| lines.len()))
            .try_fold(1, |most, lines| lines.map(|lines| most.max(lines)));
        if let Some(lines) = lines {
            return Self {
                step: 1,
                room,
                turned: 0.0,
                height: TICK_FONT + 7.0 + (lines - 1) as f64 * LINE,
                reach: 0.0,
            };
        }
        let slanted = LINE * std::f64::consts::SQRT_2;
        let (step, turned) = if slot >= slanted {
            (1, 45.0)
        } else {
            (step_for(LINE, slot), 90.0)
        };
        let (sin, cos) = f64::to_radians(turned).sin_cos();
        Self {
            step,
            room: f64::INFINITY,
            turned,
            height: widest * sin + TICK_FONT * cos + 8.0,
            reach: widest * cos,
        }
    }

    /// Writes one name for the category at `x`, under the axis at `y`.
    pub(super) fn push(&self, name: &str, id: String, x: f64, y: f64, nodes: &mut Vec<Node>) {
        let mut text = |id: String, x: f64, y: f64, line: String, anchor: TextAnchor| {
            nodes.push(text_node(
                id,
                x,
                y,
                line,
                TICK_FONT,
                anchor,
                "chart-category-label",
            ));
        };
        if self.turned > 0.0 {
            let (sin, cos) = self.turned.to_radians().sin_cos();
            // The end of the name is under the middle of the category.
            let (x, y) = (x + TICK_FONT * 0.35, y + TICK_FONT * cos + 4.0);
            text(id, x, y, name.into(), TextAnchor::End);
            if let Some(Node::Text { transform, .. }) = nodes.last_mut() {
                *transform = [
                    cos,
                    -sin,
                    sin,
                    cos,
                    x - x * cos - y * sin,
                    y + x * sin - y * cos,
                ];
            }
            return;
        }
        let lines = wrapped(name, self.room).unwrap_or_else(|| vec![name.into()]);
        for (index, line) in lines.into_iter().enumerate() {
            let id = if index == 0 {
                id.clone()
            } else {
                format!("{id}-{index}")
            };
            let y = y + TICK_FONT + 4.0 + index as f64 * LINE;
            text(id, x, y, line, TextAnchor::Middle);
        }
    }
}

fn step_for(needed: f64, slot: f64) -> usize {
    (needed / slot.max(0.01)).ceil().clamp(1.0, 1e6) as usize
}

/// The lines of `name` in a column `room` wide, broken at spaces and between
/// Japanese or Chinese characters, or `None` when it takes more than
/// `MAX_LINES` or a word of it is wider.
fn wrapped(name: &str, room: f64) -> Option<Vec<String>> {
    let mut lines = vec![String::new()];
    let mut word = String::new();
    let mut place = |word: &mut String| {
        if text_width(word.trim_end(), TICK_FONT) > room {
            return None;
        }
        let last = lines.last_mut()?;
        if text_width(&format!("{last}{}", word.trim_end()), TICK_FONT) > room {
            lines.push(std::mem::take(word));
        } else {
            last.push_str(word);
            word.clear();
        }
        (lines.len() <= MAX_LINES).then_some(())
    };
    let mut before = ' ';
    for character in name.trim().chars() {
        let closes = "、。，．）」』】〉》・ー々".contains(character);
        let opens = "（「『【〈《".contains(before);
        let breaks = character >= '\u{2e80}' || before >= '\u{2e80}' || before.is_whitespace();
        if breaks && !closes && !opens && !word.is_empty() {
            place(&mut word)?;
        }
        word.push(character);
        before = character;
    }
    place(&mut word)?;
    Some(lines.iter().map(|line| line.trim().to_owned()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_wrap_between_words_and_characters() {
        assert_eq!(wrapped("国語", 100.0).unwrap(), ["国語"]);
        assert_eq!(
            wrapped("情報システム部（本社）", TICK_FONT * 6.0).unwrap(),
            ["情報システム", "部（本社）"]
        );
        assert_eq!(
            wrapped("North America", TICK_FONT * 5.0).unwrap(),
            ["North", "America"]
        );
        // Neither a long word nor a fourth line fits.
        assert_eq!(wrapped("Infrastructure", TICK_FONT * 5.0), None);
        assert_eq!(wrapped("一二三四五六七", TICK_FONT * 2.0), None);
    }

    #[test]
    fn close_names_are_turned_and_close_dates_thinned() {
        let mut chart = ChartData::default();
        let names = vec![Some("Infrastructure".to_owned()); 10];
        let labels = CategoryLabels::along(&chart, &names, 20.0);
        assert_eq!((labels.turned, labels.step), (45.0, 1));
        assert!(labels.height > 40.0 && labels.reach > 30.0);
        let labels = CategoryLabels::along(&chart, &names, 9.0);
        assert_eq!((labels.turned, labels.step), (90.0, 1));
        chart.series.push(super::super::ChartSeries {
            category_format: Some("yyyy/m/d".into()),
            ..Default::default()
        });
        let names = vec![Some("2024/10/10".to_owned()); 60];
        let labels = CategoryLabels::along(&chart, &names, 5.0);
        assert_eq!((labels.turned, labels.step), (0.0, 9));
    }
}
