//! Path painting operators: filling and stroking the current path (`f`,
//! `F`, `f*`, `S`, `s`, `B`, `B*`, `b`, `b*`) and the clip that `W` and
//! `W*` install when the path ends (`n` or a painting operator).

use crate::ir::{LineCap, Node, Paint, SourceMeta, Stroke, compose};
use crate::pdf::{Interpreter, fmt, matrix_maximum_scale, without_degenerate_subpaths};

/// How wide a line of width 0 is drawn: about a pixel on a screen at the
/// usual zoom.
const HAIRLINE_POINTS: f64 = 0.25;

impl Interpreter<'_, '_> {
    /// The line width in user space. `0 w` is the thinnest line the device
    /// can draw (PDF32000 8.4.3.2), not no line at all as in SVG.
    pub(in crate::pdf) fn stroke_width(&self) -> f64 {
        if self.state.line_width > 0.0 {
            self.state.line_width
        } else {
            HAIRLINE_POINTS / (matrix_maximum_scale(self.state.ctm) * self.outer_scale).max(1e-9)
        }
    }

    pub(in crate::pdf) fn paint_path(
        &mut self,
        fill: bool,
        stroke: bool,
        close: bool,
        fill_rule: &str,
    ) {
        if close {
            self.path.command("Z", &[]);
        }
        if !self.path.has_content {
            return;
        }
        // A filled rectangle with zero width or zero height has no area to
        // fill -- literally invisible in any correct vector renderer --
        // but real-world PDFs (CAD exports, ruled grids, table borders)
        // commonly use exactly this to draw a hairline instead of a
        // stroke, relying on every mainstream viewer's rasterizer to give
        // a degenerate fill a sliver of coverage. Matching that
        // expectation means drawing it as an actual thin stroke along the
        // rectangle's degenerate axis instead of leaving it a true
        // zero-area (and so invisible) fill. A path that is also stroked
        // already gets its own visible outline, so this only applies to a
        // bare fill.
        let hairline = (fill && !stroke)
            .then_some(self.path.bare_rect)
            .flatten()
            .and_then(|[x, y, width, height]| {
                let zero_width = width == 0.0;
                let zero_height = height == 0.0;
                if zero_width == zero_height {
                    return None; // an ordinary rect, or a zero-area point
                }
                let scale = matrix_maximum_scale(self.state.ctm).max(1e-12);
                let stroke_width = 1.0 / scale;
                let (x2, y2) = if zero_width {
                    (x, y + height)
                } else {
                    (x + width, y)
                };
                let line = format!("M {} {} L {} {}", fmt(x), fmt(y), fmt(x2), fmt(y2));
                Some((line, stroke_width))
            });
        let d = self.path.take();
        self.install_clip(&d);
        if self.marked_content_hidden {
            return;
        }
        // A subpath that never leaves its first point is stroked only with
        // round caps (ISO 32000-1, 8.5.3.2): square caps have no direction
        // to face, so PDF draws nothing where SVG would draw a square.
        let d = if stroke && self.state.line_cap == LineCap::Square {
            let kept = without_degenerate_subpaths(&d);
            if kept.is_empty() {
                return;
            }
            kept
        } else {
            d
        };
        let pattern_clip = self.selected_pattern_clip(fill, stroke);
        let clip_id = self.install_pattern_bbox_clip(pattern_clip);
        self.node_counter += 1;
        let (d, fill_paint, stroke_paint, stroke_width) = match hairline {
            Some((line, width)) => (line, Paint::None, self.state.fill.clone(), width),
            None => (
                d,
                if fill {
                    self.state.fill.clone()
                } else {
                    Paint::None
                },
                if stroke {
                    self.state.stroke.clone()
                } else {
                    Paint::None
                },
                self.stroke_width(),
            ),
        };
        self.page.nodes.push(Node::Path {
            id: format!("pdf-path-{}-{}", self.page.number, self.node_counter),
            d,
            fill_rule: fill_rule.into(),
            fill: fill_paint,
            stroke: Stroke {
                paint: stroke_paint,
                width: stroke_width,
                line_cap: self.state.line_cap,
                line_join: self.state.line_join,
                miter_limit: self.state.miter_limit,
                dash_array: self.state.dash_array.clone(),
                dash_offset: self.state.dash_offset,
            },
            transform: compose(self.page_matrix, self.state.ctm),
            clip_id,
            meta: SourceMeta {
                kind: "vector".into(),
                source_id: format!("page:{}:operator-path", self.page.number),
                blend_mode: self.state.blend_mode.clone(),
                mask_id: self.state.mask_id.clone().unwrap_or_default(),
                alpha_is_shape: self.state.alpha_is_shape,
                ..SourceMeta::default()
            },
        });
    }

    pub(in crate::pdf) fn finish_clip_and_clear(&mut self) {
        if self.path.has_content {
            let d = self.path.take();
            self.install_clip(&d);
        } else {
            self.path.clear();
        }
    }

    fn install_clip(&mut self, d: &str) {
        let Some(rule) = self.pending_clip_rule.take() else {
            return;
        };
        let parent_id = self.state.clip_id.clone();
        self.clip_counter += 1;
        let id = format!("pdf-clip-{}-{}", self.page.number, self.clip_counter);
        self.page.clips.push(crate::ir::ClipPath {
            id: id.clone(),
            d: d.into(),
            transform: compose(self.page_matrix, self.state.ctm),
            fill_rule: rule,
            parent_id,
            additional_paths: Vec::new(),
        });
        self.state.clip_id = Some(id);
    }
}
