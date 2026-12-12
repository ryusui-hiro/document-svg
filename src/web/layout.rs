//! A model of how the generated CSS lays the page out at a given viewport
//! width: where each main element goes and how tall it is, from estimated
//! text widths. It is what the project records for each width, and what the
//! tests check for overflow and overlap; it is not a browser.

use super::scene::round2;
use super::structure::{
    BLOCK_GAP, COLUMN_GAP, PAGE_PADDING, PX_PER_PT, ROW_GAP, page_blocks, text_width_px,
};
use super::types::{
    ActionBehavior, Block, Inline, LayoutBox, Row, RowLayout, TextStyle, ViewportLayout, WebPage,
};

/// Root font size of the page, in CSS pixels.
pub(crate) const ROOT_PX: f64 = 16.0;

/// A font size that grows with the viewport between the narrowest and the
/// widest checked width: `clamp(min, intercept + slope·vw, max)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FluidSize {
    pub min_rem: f64,
    pub max_rem: f64,
    pub intercept_rem: f64,
    pub vw: f64,
}

impl FluidSize {
    pub fn at(&self, width: f64) -> f64 {
        ((self.intercept_rem * ROOT_PX) + self.vw * width / 100.0)
            .clamp(self.min_rem * ROOT_PX, self.max_rem * ROOT_PX)
    }

    pub fn css(&self) -> String {
        if (self.max_rem - self.min_rem).abs() < 0.01 || self.vw == 0.0 {
            return format!("{}rem", num(self.max_rem));
        }
        let sign = if self.intercept_rem < 0.0 { "-" } else { "+" };
        format!(
            "clamp({}rem, {}vw {sign} {}rem, {}rem)",
            num(self.min_rem),
            num(self.vw),
            num(self.intercept_rem.abs()),
            num(self.max_rem)
        )
    }
}

/// The font size of text set at `size_pt` on a page whose body is
/// `body_pt`: the body is 1rem, larger text shrinks on narrow screens.
pub(crate) fn fluid_size(size_pt: f64, body_pt: f64, narrow: u32, wide: u32) -> FluidSize {
    let ratio = if body_pt > 0.0 && size_pt > 0.0 {
        (size_pt / body_pt).clamp(0.75, 5.0)
    } else {
        1.0
    };
    let max_rem = round3(ratio);
    let min_rem = if ratio > 1.2 {
        round3((ratio * 0.7).max(1.0))
    } else {
        max_rem
    };
    if wide <= narrow || (max_rem - min_rem).abs() < 0.01 {
        return FluidSize {
            min_rem: max_rem,
            max_rem,
            intercept_rem: max_rem,
            vw: 0.0,
        };
    }
    let slope = (max_rem - min_rem) * ROOT_PX / f64::from(wide - narrow);
    let vw = round3(slope * 100.0);
    let intercept_rem = round3(min_rem - (vw / 100.0) * f64::from(narrow) / ROOT_PX);
    FluidSize {
        min_rem,
        max_rem,
        intercept_rem,
        vw,
    }
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

pub(crate) fn num(value: f64) -> String {
    let rounded = round3(value);
    if rounded == rounded.trunc() {
        format!("{}", rounded as i64)
    } else {
        format!("{rounded}")
    }
}

/// Whether a row stands in columns at `width`.
pub(crate) fn split_at(row: &Row, width: f64) -> bool {
    row.columns.len() > 1 && row.min_width_px.is_some_and(|min| width >= min)
}

struct Model<'a> {
    page: &'a WebPage,
    width: f64,
    narrow: u32,
    wide: u32,
    boxes: Vec<(LayoutBox, Option<String>)>,
}

pub(crate) fn layout(page: &WebPage, width: u32, narrow: u32, wide: u32) -> ViewportLayout {
    let viewport = f64::from(width);
    let container = viewport.min(page.theme.max_width_px);
    let content = container - PAGE_PADDING * 2.0;
    let left = (viewport - container) / 2.0 + PAGE_PADDING;
    let mut model = Model {
        page,
        width: viewport,
        narrow,
        wide,
        boxes: Vec::new(),
    };
    let mut y = PAGE_PADDING;
    let mut rows = Vec::new();
    let has_h1 = page_blocks(page).any(|block| matches!(block, Block::Heading { level: 1, .. }));
    if !has_h1 {
        // The screen-reader heading takes a pixel.
        y += 1.0 + BLOCK_GAP;
    }
    for (index, row) in page.rows.iter().enumerate() {
        if index > 0 {
            y += ROW_GAP;
        }
        let split = split_at(row, viewport);
        rows.push(RowLayout {
            id: row.id.clone(),
            columns: if split { row.columns.len() } else { 1 },
        });
        if split {
            let total = row.columns.iter().map(|column| column.weight).sum::<f64>();
            let available = content - COLUMN_GAP * (row.columns.len() - 1) as f64;
            let mut x = left;
            let mut bottom = y;
            for column in &row.columns {
                let column_width = available * column.weight / total;
                let end = model.stack(&column.blocks, x, y, column_width, None);
                bottom = bottom.max(end);
                x += column_width + COLUMN_GAP;
            }
            y = bottom;
        } else {
            for (position, column) in row.columns.iter().enumerate() {
                if position > 0 {
                    y += ROW_GAP;
                }
                y = model.stack(&column.blocks, left, y, content, None);
            }
        }
    }
    let page_height = round2(y + PAGE_PADDING);
    let boxes = model
        .boxes
        .iter()
        .map(|(rect, _)| LayoutBox {
            id: rect.id.clone(),
            x: round2(rect.x),
            y: round2(rect.y),
            width: round2(rect.width),
            height: round2(rect.height),
        })
        .collect::<Vec<_>>();
    let horizontal_overflow = model
        .boxes
        .iter()
        .any(|(rect, _)| rect.x < -0.5 || rect.x + rect.width > viewport + 0.5);
    let mut overlaps = Vec::new();
    for a in 0..model.boxes.len() {
        for b in a + 1..model.boxes.len() {
            let (first, first_parent) = &model.boxes[a];
            let (second, second_parent) = &model.boxes[b];
            if second_parent.as_deref() == Some(first.id.as_str())
                || first_parent.as_deref() == Some(second.id.as_str())
            {
                continue;
            }
            let x = first.x.max(second.x);
            let right = (first.x + first.width).min(second.x + second.width);
            let top = first.y.max(second.y);
            let bottom = (first.y + first.height).min(second.y + second.height);
            if right - x > 0.5 && bottom - top > 0.5 {
                overlaps.push([first.id.clone(), second.id.clone()]);
            }
        }
    }
    ViewportLayout {
        width,
        content_width: round2(content),
        rows,
        boxes,
        page_height,
        horizontal_overflow,
        overlaps,
        reading_order: page_blocks(page)
            .map(|block| block.id().to_owned())
            .collect(),
    }
}

impl Model<'_> {
    fn font_px(&self, style: &TextStyle) -> f64 {
        fluid_size(
            style.size_pt,
            self.page.theme.body_size_pt,
            self.narrow,
            self.wide,
        )
        .at(self.width)
    }

    fn text_height(&self, text: &str, size: f64, width: f64, line_height: f64) -> f64 {
        // Words do not fill every line: allow a tenth for wrapping.
        let lines = ((text_width_px(text, size) * 1.1) / width.max(1.0))
            .ceil()
            .max(1.0);
        lines * size * line_height
    }

    /// Lays `blocks` out one under another from `y`; returns the bottom.
    fn stack(&mut self, blocks: &[Block], x: f64, y: f64, width: f64, parent: Option<&str>) -> f64 {
        let mut y = y;
        let mut index = 0;
        let mut first = true;
        while index < blocks.len() {
            if !first {
                y += BLOCK_GAP;
            }
            first = false;
            // Buttons and links in a row of actions wrap like words.
            if is_inline_action(&blocks[index]) {
                let mut end = index;
                while end < blocks.len() && is_inline_action(&blocks[end]) {
                    end += 1;
                }
                y = self.actions(&blocks[index..end], x, y, width, parent);
                index = end;
                continue;
            }
            let block = &blocks[index];
            let height = match block {
                Block::Heading { inlines, style, .. } | Block::Paragraph { inlines, style, .. } => {
                    let size = self.font_px(style);
                    let line_height = if matches!(block, Block::Heading { .. }) {
                        1.25
                    } else {
                        1.5
                    };
                    self.text_height(&joined(inlines), size, width, line_height)
                }
                Block::List { entries, style, .. } => {
                    let size = self.font_px(style);
                    let indent = 1.5 * ROOT_PX;
                    entries
                        .iter()
                        .map(|entry| self.text_height(&joined(entry), size, width - indent, 1.5))
                        .sum::<f64>()
                        + (entries.len().saturating_sub(1)) as f64 * 0.25 * ROOT_PX
                }
                Block::Figure {
                    asset,
                    width_pt,
                    height_pt,
                    alt,
                    ..
                } => {
                    if asset.is_empty() {
                        self.text_height(alt, ROOT_PX, width - 2.0 * ROOT_PX, 1.5) + 2.0 * ROOT_PX
                    } else {
                        let natural = width_pt * PX_PER_PT;
                        let shown = natural.min(width);
                        if *width_pt > 0.0 {
                            shown * height_pt / width_pt
                        } else {
                            0.0
                        }
                    }
                }
                Block::Action {
                    behavior: ActionBehavior::Form { fields, .. },
                    style,
                    label,
                    ..
                } => {
                    let size = self.font_px(style);
                    let field = 1.5 * ROOT_PX + 0.25 * ROOT_PX + 2.75 * ROOT_PX;
                    fields.len() as f64 * (field + BLOCK_GAP)
                        + self.text_height(label, size, width, 1.5)
                        + 1.2 * size
                }
                Block::Action { label, style, .. } => {
                    self.text_height(label, self.font_px(style), width, 1.5)
                }
                Block::Panel { blocks, .. } => {
                    let padding = ROOT_PX;
                    let inner = self.stack(
                        blocks,
                        x + padding,
                        y + padding,
                        width - padding * 2.0,
                        Some(block.id()),
                    );
                    inner - y + padding
                }
            };
            let shown_width = match block {
                Block::Figure {
                    asset, width_pt, ..
                } if !asset.is_empty() => (width_pt * PX_PER_PT).min(width),
                _ => width,
            };
            self.boxes.push((
                LayoutBox {
                    id: block.id().to_owned(),
                    x,
                    y,
                    width: shown_width,
                    height,
                },
                parent.map(str::to_owned),
            ));
            y += height;
            index += 1;
        }
        y
    }

    fn actions(
        &mut self,
        blocks: &[Block],
        x: f64,
        y: f64,
        width: f64,
        parent: Option<&str>,
    ) -> f64 {
        let gap = 0.75 * ROOT_PX;
        let mut cursor_x = x;
        let mut line_top = y;
        let mut line_height: f64 = 0.0;
        for block in blocks {
            let Block::Action { label, style, .. } = block else {
                continue;
            };
            let size = self.font_px(style);
            let padding = 1.2 * size;
            let text = text_width_px(label, size) * 1.1;
            let natural = text + padding * 2.0;
            let item_width = natural.min(width);
            let lines = (text / (item_width - padding * 2.0).max(1.0))
                .ceil()
                .max(1.0);
            let height = (lines * size * 1.5 + 1.2 * size).max(2.75 * ROOT_PX);
            if cursor_x > x && cursor_x + item_width > x + width {
                cursor_x = x;
                line_top += line_height + gap;
                line_height = 0.0;
            }
            self.boxes.push((
                LayoutBox {
                    id: block.id().to_owned(),
                    x: cursor_x,
                    y: line_top,
                    width: item_width,
                    height,
                },
                parent.map(str::to_owned),
            ));
            cursor_x += item_width + gap;
            line_height = line_height.max(height);
        }
        line_top + line_height
    }
}

/// Actions that sit in a wrapping row: links, buttons and placeholders.
pub(crate) fn is_inline_action(block: &Block) -> bool {
    matches!(
        block,
        Block::Action { behavior, .. } if !matches!(behavior, ActionBehavior::Form { .. })
    )
}

fn joined(inlines: &[Inline]) -> String {
    inlines.iter().map(Inline::text).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_text_shrinks_between_the_two_widths() {
        let size = fluid_size(40.0, 16.0, 375, 1280);
        assert!((size.at(375.0) - 0.7 * 2.5 * 16.0).abs() < 0.2, "{size:?}");
        assert!((size.at(1280.0) - 2.5 * 16.0).abs() < 0.2, "{size:?}");
        assert_eq!(size.css(), "clamp(1.75rem, 1.326vw + 1.439rem, 2.5rem)");
        assert_eq!(fluid_size(16.0, 16.0, 375, 1280).css(), "1rem");
    }
}
