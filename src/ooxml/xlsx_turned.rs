//! Cells whose text stands at an angle.
//!
//! Where such a cell has lines, Excel slants it: its sides run along the
//! text, its upper edge moves with them, and its text stands between them.
//! The rules and the distances were read off PDFs that Excel for Microsoft
//! 365 wrote.

use std::collections::HashMap;

use super::font_metrics::turned_reach;
use super::xlsx::fmt;
use crate::ir::TextAnchor;

/// How far to the right a side at `angle` degrees gets for each point that it
/// goes up; `None` for text that lies or stands upright.
pub(super) fn slope(angle: Option<f64>) -> Option<f64> {
    angle
        .filter(|angle| angle.abs() > 0.5 && angle.abs() < 89.5)
        .map(|angle| 1.0 / angle.to_radians().tan())
}

/// How the four edges of a cell slant, around the foot of their row.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Slant {
    /// Left, right, top and bottom.
    pub(super) slopes: [Option<f64>; 4],
    /// An edge is left out: a slanted line crosses it, it would itself reach
    /// over merged cells, or the cell beside it has a line there that counts
    /// for more.
    pub(super) hidden: [bool; 4],
}

impl Slant {
    /// Whether an edge is drawn.
    pub(super) fn shows(&self, edge: usize) -> bool {
        !self.hidden.get(edge).is_some_and(|hidden| *hidden)
    }

    /// Whether an edge is a slanted side, which lies over the cells beside it.
    pub(super) fn leans(&self, edge: usize) -> bool {
        edge < 2 && self.slopes[edge].is_some()
    }

    /// Where a line along an edge, or from corner to corner, goes in a cell
    /// whose foot is at `foot`.
    pub(super) fn place(&self, edge: usize, [x1, y1, x2, y2]: [f64; 4], foot: f64) -> [f64; 4] {
        match edge {
            // The edge below is the top of a slanted cell.
            3 => {
                let dx = self.slopes[3].unwrap_or(0.0);
                [x1 + dx, y1, x2 + dx, y2]
            }
            // The top goes from one side to the other.
            2 => {
                let height = foot - y1;
                let (left, right) = (self.slopes[0], self.slopes[1]);
                if self.slopes[2].is_some() {
                    let dx = |slope: Option<f64>| slope.unwrap_or(0.0) * height;
                    [x1 + dx(left), y1, x2 + dx(right), y2]
                } else {
                    let left = left.unwrap_or(0.0).min(0.0);
                    let right = right.unwrap_or(0.0).max(0.0);
                    [x1 + left * height, y1, x2 + right * height, y2]
                }
            }
            0 | 1 => {
                let slope = self.slopes[edge].unwrap_or(0.0);
                [x1 + (foot - y1) * slope, y1, x2 + (foot - y2) * slope, y2]
            }
            _ => [x1, y1, x2, y2],
        }
    }

    /// The outline of the fill of a slanted cell.
    pub(super) fn outline(&self, [x, y, width, height]: [f64; 4]) -> String {
        let [left, right] = [0, 1].map(|side| height * self.slopes[side].unwrap_or(0.0));
        format!(
            "M {} {} H {} L {} {} H {} Z",
            fmt(x + left),
            fmt(y),
            fmt(x + width + right),
            fmt(x + width),
            fmt(y + height),
            fmt(x)
        )
    }
}

/// The slanted lines between the cells of each row, as the places where they
/// start and end.
#[derive(Default)]
pub(super) struct Crossings {
    rows: HashMap<usize, Vec<(f64, f64)>>,
}

impl Crossings {
    /// Whether a slanted line of a row passes over an upright one at `x`.
    /// `lines` finds them.
    pub(super) fn cross(
        &mut self,
        row: usize,
        x: f64,
        lines: impl FnOnce() -> Vec<(f64, f64)>,
    ) -> bool {
        self.rows
            .entry(row)
            .or_insert_with(lines)
            .iter()
            .any(|(from, to)| x > from.min(*to) + 0.05 && x < from.max(*to) - 0.05)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Upright {
    Top,
    Middle,
    Bottom,
}

/// A line of text at an angle, and the cell around it.
pub(super) struct TurnedText<'a> {
    pub(super) angle: f64,
    pub(super) family: &'a str,
    pub(super) size: f64,
    pub(super) width: f64,
    pub(super) across: TextAnchor,
    pub(super) upright: Upright,
    /// What stands before the text at the left and after it at the right.
    pub(super) indents: (f64, f64),
    /// The cell slants with the text.
    pub(super) slanted: bool,
}

impl TurnedText<'_> {
    /// Where the middle of the baseline comes in a cell.
    pub(super) fn place(&self, [x, y, width, height]: [f64; 4]) -> (f64, f64) {
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let (sin, up) = (sin.abs(), sin > 0.0);
        let (above, below, leading) = turned_reach(self.family);
        let (above, below) = (above * self.size, below * self.size);
        let half = self.width / 2.0;
        // How far the text goes from there.
        let over = half * sin + above * cos + 0.2 * self.size * sin;
        let under = half * sin + below * cos + 0.17 * self.size * sin;
        // Of steep text that is longer than the cell is high, the start shows.
        let steep = self.angle.abs() >= 45.0;
        let upright = match (up, steep && over + under > height) {
            (_, false) => self.upright,
            (true, true) => Upright::Bottom,
            (false, true) => Upright::Top,
        };
        let middle = match upright {
            Upright::Top => y + 1.7 - 0.09 * self.size + over,
            Upright::Middle => y + height / 2.0 + (above - below) / 2.0 * cos + 1.1,
            Upright::Bottom => y + height - under + 0.7 + 0.055 * self.size,
        };
        let leading = leading * self.size;
        let (left, right) = if up {
            // There, the space between lines is on both sides of the text.
            ((above - leading) * sin, (below + leading) * sin)
        } else {
            (below * sin, above * sin)
        };
        // A slanted cell is measured at the height of the corner that comes
        // nearest to its side.
        let slope = if self.slanted {
            slope(Some(self.angle)).unwrap_or(0.0)
        } else {
            0.0
        };
        let risen = |dy: f64| (y + height - middle - dy) * slope;
        let rise = if up { half * sin } else { -half * sin };
        let center = match self.across {
            TextAnchor::Start => {
                let corner = -(if up { above } else { -below }) * cos + rise;
                x + 1.1 + 0.1 * self.size + self.indents.0 + half * cos + left + risen(corner)
            }
            TextAnchor::Middle => {
                x + width / 2.0 + (left - right) / 2.0 + risen((below - above) / 2.0 * cos)
            }
            TextAnchor::End => {
                let corner = (if up { below } else { -above }) * cos - rise;
                x + width - 0.6 - 0.12 * self.size - self.indents.1 - half * cos - right
                    + risen(corner)
            }
        };
        (center, middle)
    }

    /// How far to the right the text goes in a cell.
    pub(super) fn end(&self, place: [f64; 4]) -> f64 {
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let (above, below, _) = turned_reach(self.family);
        let side = if sin > 0.0 { below } else { above };
        self.place(place).0 + self.width / 2.0 * cos + side * self.size * sin.abs()
    }
}
