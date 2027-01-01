//! Lines under and through text that SVG has no words for: double, dotted,
//! dashed and wavy ones, and those with a colour of their own. What
//! `text-decoration` can say stays in the text.
//!
//! The places and the widths are those in PDF files that Word wrote. Word sets
//! them in quarters of a point, by what the font says of its underline.

use std::fmt::Write;

use crate::ir::{IDENTITY, LineCap, Node, Paint, SourceMeta, Stroke};

use super::background::theme_color;
use super::fmt;
use super::run::Run;
use super::text::{LineSegment, character_widths, left_edge, run_width};
use crate::ooxml::font_metrics::underline_of;
use crate::ooxml::pptx::Theme;
use crate::ooxml::xml::{attribute, color_from_hex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Single,
    Words,
    Double,
    /// A line in pieces: the lengths of the pieces and of what parts them.
    Broken(&'static [u8]),
    Wave,
    WavyDouble,
}

/// `<w:u>`. The lengths of `Broken` are counted in quarters of a point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Underline {
    kind: Kind,
    heavy: bool,
    color: Option<String>,
    /// A colour of the theme, its tint and its shade.
    theme: Option<(String, Option<String>, Option<String>)>,
}

impl Underline {
    /// `None` for the line under text that has its colour.
    pub(super) fn read(start: &quick_xml::events::BytesStart<'_>) -> Option<Self> {
        const DOTTED: &[u8] = &[6, 6];
        const DASHED: &[u8] = &[16, 8];
        const LONG: &[u8] = &[32, 16];
        const DOT_DASH: &[u8] = &[12, 4, 4, 4];
        const DOT_DOT_DASH: &[u8] = &[9, 3, 3, 3, 3, 3];
        let value = attribute(start, b"val")?;
        let (kind, heavy) = match value.as_str() {
            "words" => (Kind::Words, false),
            "double" => (Kind::Double, false),
            "thick" => (Kind::Single, true),
            "dotted" => (Kind::Broken(DOTTED), false),
            "dottedHeavy" => (Kind::Broken(DOTTED), true),
            "dash" => (Kind::Broken(DASHED), false),
            "dashedHeavy" => (Kind::Broken(DASHED), true),
            "dashLong" => (Kind::Broken(LONG), false),
            "dashLongHeavy" => (Kind::Broken(LONG), true),
            "dotDash" => (Kind::Broken(DOT_DASH), false),
            "dashDotHeavy" => (Kind::Broken(DOT_DASH), true),
            "dotDotDash" => (Kind::Broken(DOT_DOT_DASH), false),
            "dashDotDotHeavy" => (Kind::Broken(DOT_DOT_DASH), true),
            "wave" => (Kind::Wave, false),
            "wavyHeavy" => (Kind::Wave, true),
            "wavyDouble" => (Kind::WavyDouble, false),
            _ => (Kind::Single, false),
        };
        let color = attribute(start, b"color")
            .filter(|color| color != "auto")
            .map(|color| color_from_hex(&color, "#000000"));
        let theme = attribute(start, b"themeColor").map(|name| {
            let other = |name| attribute(start, name);
            (name, other(b"themeTint"), other(b"themeShade"))
        });
        let plain = kind == Kind::Single && !heavy && color.is_none() && theme.is_none();
        (!plain).then_some(Self {
            kind,
            heavy,
            color,
            theme,
        })
    }

    /// Looks the colour up in the theme.
    pub(super) fn settle(&mut self, theme: &Theme) {
        if let Some((name, tint, shade)) = self.theme.take() {
            self.color = Some(theme_color(theme, &name, tint.as_deref(), shade.as_deref()));
        }
    }

    fn paint(&self, run: &Run) -> Paint {
        self.color
            .as_ref()
            .map_or_else(|| run.fill.clone(), |color| Paint::solid(color.as_str()))
    }
}

/// The underline of a run that has to be drawn.
fn drawn(run: &Run) -> Option<&Underline> {
    let look = run.look.underline.as_ref()?.as_ref()?;
    let plain = look.kind == Kind::Single && !look.heavy && look.paint(run) == run.fill;
    (run.underline && !plain).then_some(look)
}

fn is_struck_twice(run: &Run) -> bool {
    run.line_through && run.look.struck_twice == Some(true)
}

/// The lines under and through a line of text whose baseline is at `y`, which
/// the text then does without.
pub(super) fn draw_lines(
    segment: &mut LineSegment,
    y: f64,
    meta: &SourceMeta,
    mut id: impl FnMut() -> String,
) -> Vec<Node> {
    if !(segment.runs.iter()).any(|run| drawn(run).is_some() || is_struck_twice(run)) {
        return Vec::new();
    }
    let mut nodes = Vec::new();
    let mut push = |d: String, paint: Paint, width: f64, dashes: &[u8]| {
        nodes.push(Node::Path {
            id: id(),
            d,
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint,
                width,
                line_cap: LineCap::Butt,
                miter_limit: 10.0,
                dash_array: dashes.iter().map(|&part| f64::from(part) / 4.0).collect(),
                ..Stroke::default()
            },
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta {
                kind: "text-line".into(),
                semantic_role: "decoration".into(),
                ..meta.clone()
            },
        });
    };
    let mut x = left_edge(segment);
    let alike = |a: &Run, b: &Run| {
        drawn(a) == drawn(b)
            && is_struck_twice(a) == is_struck_twice(b)
            && a.fill == b.fill
            && a.font_size == b.font_size
            && a.font_family == b.font_family
            && a.bold == b.bold
    };
    for runs in segment.runs.chunk_by(alike) {
        let run = &runs[0];
        let (start, end) = (x, x + runs.iter().map(run_width).sum::<f64>());
        if let Some(look) = drawn(run) {
            let (spans, size) = (spans(runs, start, end, look.kind), run.font_size);
            let (offset, thickness) = underline_of(&run.font_family, run.bold);
            let (offset, thickness) = (offset * size, quarter(thickness * size));
            let line = |middle: f64| {
                let mut d = String::new();
                for (start, end) in &spans {
                    let _ = write!(d, "M{} {}H{}", fmt(*start), fmt(middle), fmt(*end));
                }
                d
            };
            let high = y + quarter(quarter(offset) / 2.0);
            let paint = look.paint(run);
            match look.kind {
                Kind::Single | Kind::Words | Kind::Broken(_) => {
                    let (top, width) = if look.heavy {
                        (high, thickness / 2.0 + 1.125)
                    } else {
                        (y + quarter(offset), thickness)
                    };
                    let dashes = match look.kind {
                        Kind::Broken(dashes) => dashes,
                        _ => &[],
                    };
                    push(line(top + width / 2.0), paint, width, dashes);
                }
                Kind::Double => {
                    let width = quarter(thickness * 0.6).max(0.5);
                    let middle = y + quarter(offset - 0.75) + width / 2.0;
                    let d = line(middle) + &line(middle + 3.0 * width);
                    push(d, paint, width, &[]);
                }
                Kind::Wave => {
                    let height = (thickness - 0.5).max(0.75);
                    let width = if look.heavy { 1.0 } else { 0.25 };
                    push(wave(start, end, high, height), paint, width, &[]);
                }
                Kind::WavyDouble => {
                    let height = quarter(thickness / 4.0);
                    let lower = high + (thickness - 1.0).max(0.5);
                    let d = wave(start, end, high, height) + &wave(start, end, lower, height);
                    push(d, paint, 0.25, &[]);
                }
            }
        }
        if is_struck_twice(run) {
            let width = quarter(run.font_size * 0.045).max(0.5);
            let line = |share: f64| {
                let middle = y - share * run.font_size + width / 2.0;
                format!("M{} {}H{}", fmt(start), fmt(middle), fmt(end))
            };
            push(line(0.295) + &line(0.205), run.fill.clone(), width, &[]);
        }
        x = end;
    }
    for run in &mut segment.runs {
        if drawn(run).is_some() {
            run.underline = false;
        }
        if is_struck_twice(run) {
            run.line_through = false;
        }
    }
    nodes
}

/// From where to where the line goes: all along, or only under the words.
fn spans(runs: &[Run], start: f64, end: f64, kind: Kind) -> Vec<(f64, f64)> {
    if kind != Kind::Words {
        return vec![(start, end)];
    }
    let mut spans = Vec::<(f64, f64)>::new();
    let (mut x, mut in_word) = (start, false);
    for run in runs {
        for (character, width) in run.text.chars().zip(character_widths(run)) {
            let word = !character.is_whitespace();
            match spans.last_mut().filter(|_| in_word) {
                Some(span) if word => span.1 = x + width,
                _ if word => spans.push((x, x + width)),
                _ => {}
            }
            in_word = word;
            x += width;
        }
    }
    spans
}

/// Half a wave to a point.
fn wave(start: f64, end: f64, top: f64, height: f64) -> String {
    const MOST_WAVES: f64 = 2_000.0;
    let mut d = format!("M{} {}", fmt(start), fmt(top));
    let halves = (end - start).round().clamp(1.0, MOST_WAVES);
    let (mut done, mut down) = (0.0, true);
    while done < halves {
        let height = fmt(if down { height } else { -height });
        let _ = write!(d, "c0.5 0 0.5 {height} 1 {height}");
        done += 1.0;
        down = !down;
    }
    d
}

/// Word draws in quarters of a point, and nothing thinner.
fn quarter(points: f64) -> f64 {
    ((points * 4.0).round() / 4.0).max(0.25)
}
