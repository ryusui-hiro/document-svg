//! Draws the text set in fonts that a document holds itself as the outlines
//! of its letters, for those who ask for the exact look
//! (`outline_embedded_pdf_text`).

use std::collections::BTreeSet;
use std::fmt::Write;

use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, MetadataProvider};

use crate::convert::PageConsumer;
use crate::error::Result;
use crate::ir::{Node, Page, SourceMeta, TextAnchor, TextRun};
use crate::ooxml::font_metrics::{FontMetrics, plain_name};
use crate::svg::number;

/// One face that a document holds.
pub(super) struct HeldFace {
    pub(super) name: String,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) data: Vec<u8>,
}

/// Hands pages on with their letters drawn.
pub(super) struct Outliner<'a> {
    pub(super) faces: Vec<HeldFace>,
    pub(super) sink: &'a mut dyn PageConsumer,
}

impl PageConsumer for Outliner<'_> {
    fn consume(&mut self, mut page: Page) -> Result<()> {
        let mut used = BTreeSet::new();
        page.nodes = self.outlined(std::mem::take(&mut page.nodes), &mut used);
        for name in used {
            page.warn(format!(
                "embedded font {name} was outlined by explicit fidelity mode; verify the source font's outline and embedding rights"
            ));
        }
        self.sink.consume(page)
    }
}

impl Outliner<'_> {
    fn outlined(&self, nodes: Vec<Node>, used: &mut BTreeSet<String>) -> Vec<Node> {
        let mut output = Vec::with_capacity(nodes.len());
        for mut node in nodes {
            match &mut node {
                Node::Group { nodes, .. } => {
                    *nodes = self.outlined(std::mem::take(nodes), used);
                }
                Node::Text { runs, .. } if runs.iter().any(|run| self.face(run).is_some()) => {
                    self.text(&node, &mut output, used);
                    continue;
                }
                _ => {}
            }
            output.push(node);
        }
        output
    }

    /// The face that a run is set in, or the nearest one of its font.
    fn face(&self, run: &TextRun) -> Option<&HeldFace> {
        let name = plain_name(run.font_family.split(',').next().unwrap_or_default());
        self.faces
            .iter()
            .filter(|face| plain_name(&face.name) == name)
            .min_by_key(|face| {
                2 * u8::from(face.bold != run.bold) + u8::from(face.italic != run.italic)
            })
    }

    /// Puts each run of a text by itself, those in such a font as a path.
    fn text(&self, node: &Node, output: &mut Vec<Node>, used: &mut BTreeSet<String>) {
        let Node::Text {
            id,
            x,
            y,
            runs,
            anchor,
            transform,
            opacity,
            stroke,
            clip_id,
            meta,
        } = node
        else {
            return;
        };
        let widths = runs.iter().map(width).collect::<Vec<_>>();
        let whole = widths.iter().sum::<f64>();
        let mut at = match anchor {
            TextAnchor::Start => *x,
            TextAnchor::Middle => x - whole / 2.0,
            TextAnchor::End => x - whole,
        };
        for (index, (run, width)) in runs.iter().zip(widths).enumerate() {
            let start = run.glyph_x_offsets.first().copied().unwrap_or(at);
            at = start + width;
            let id = if index == 0 {
                id.clone()
            } else {
                format!("{id}-{}", index + 1)
            };
            let path = self
                .face(run)
                .and_then(|face| Some((face, outline(&face.data, run, (start, *y), width)?)));
            let Some((face, d)) = path else {
                output.push(Node::Text {
                    id,
                    x: start,
                    y: *y,
                    runs: vec![run.clone()],
                    anchor: TextAnchor::Start,
                    transform: *transform,
                    opacity: *opacity,
                    stroke: stroke.clone(),
                    clip_id: clip_id.clone(),
                    meta: meta.clone(),
                });
                continue;
            };
            used.insert(face.name.clone());
            let node = Node::Path {
                id: id.clone(),
                d,
                fill_rule: "nonzero".into(),
                fill: run.fill.clone(),
                stroke: stroke.clone(),
                transform: *transform,
                clip_id: clip_id.clone(),
                meta: SourceMeta {
                    kind: "text-outline".into(),
                    alt_text: run.text.clone(),
                    ..meta.clone()
                },
            };
            output.push(if *opacity < 1.0 {
                Node::Group {
                    id: format!("{id}-group"),
                    nodes: vec![node],
                    transform: crate::ir::IDENTITY,
                    opacity: *opacity,
                    clip_id: None,
                    meta: SourceMeta::default(),
                }
            } else {
                node
            });
        }
    }
}

fn metrics(run: &TextRun) -> FontMetrics {
    FontMetrics::of(&run.font_family)
        .bold(run.bold)
        .italic(run.italic)
}

/// How wide the letters of a run are by themselves.
fn natural(run: &TextRun) -> f64 {
    let spaces = run
        .text
        .chars()
        .filter(|sign| matches!(sign, ' ' | '\u{a0}'));
    #[allow(clippy::cast_precision_loss)]
    let gaps = spaces.count() as f64 * run.word_spacing;
    metrics(run).width(&run.text) * run.font_size + gaps
}

fn width(run: &TextRun) -> f64 {
    if let (Some(first), Some(last)) = (run.glyph_x_offsets.first(), run.glyph_x_offsets.last()) {
        let end = run.text.chars().last();
        return last - first + end.map_or(0.0, |sign| metrics(run).advance(sign) * run.font_size);
    }
    run.target_advance.unwrap_or_else(|| natural(run))
}

/// The letters of a run as one path, or `None` where the font lacks one.
fn outline(data: &[u8], run: &TextRun, (x, y): (f64, f64), width: f64) -> Option<String> {
    let font = FontRef::new(data).ok()?;
    let (charmap, glyphs) = (font.charmap(), font.outline_glyphs());
    let metrics = metrics(run);
    #[allow(clippy::cast_possible_truncation)]
    let size = Size::new(run.font_size as f32);
    let natural = natural(run);
    let placed = !run.glyph_x_offsets.is_empty();
    let stretch = if placed || natural <= 0.0 {
        1.0
    } else {
        width / natural
    };
    let mut pen = Pen {
        d: String::new(),
        x,
        y: y - run.baseline_shift,
        stretch,
    };
    let mut at = x;
    for (index, sign) in run.text.chars().enumerate() {
        pen.x = if placed {
            *run.glyph_x_offsets.get(index)?
        } else {
            at
        };
        at += metrics.advance(sign) * run.font_size * stretch;
        if sign.is_whitespace() {
            at += if sign == ' ' || sign == '\u{a0}' {
                run.word_spacing * stretch
            } else {
                0.0
            };
            continue;
        }
        let glyph = charmap
            .map(sign)
            .or_else(|| charmap.map(0xf000 + u32::from(sign)))?;
        glyphs
            .get(glyph)?
            .draw(
                DrawSettings::unhinted(size, LocationRef::default()),
                &mut pen,
            )
            .ok()?;
    }
    for (drawn, middle) in [(run.underline, 0.12), (run.line_through, -0.28)] {
        if drawn {
            let (left, right) = (number(x, 3), number(x + width, 3));
            let top = pen.y + (middle - 0.03) * run.font_size;
            let (top, foot) = (number(top, 3), number(top + 0.06 * run.font_size, 3));
            let _ = write!(pen.d, "M{left} {top}H{right}V{foot}H{left}Z");
        }
    }
    (!pen.d.is_empty()).then_some(pen.d)
}

struct Pen {
    d: String,
    x: f64,
    y: f64,
    stretch: f64,
}

impl Pen {
    fn command(&mut self, letter: char, points: &[(f32, f32)]) {
        self.d.push(letter);
        for (index, (x, y)) in points.iter().enumerate() {
            let _ = write!(
                self.d,
                "{}{} {}",
                if index == 0 { "" } else { " " },
                number(self.x + f64::from(*x) * self.stretch, 3),
                number(self.y - f64::from(*y), 3)
            );
        }
    }
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.command('M', &[(x, y)]);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.command('L', &[(x, y)]);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.command('Q', &[(x1, y1), (x, y)]);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.command('C', &[(x1, y1), (x2, y2), (x, y)]);
    }

    fn close(&mut self) {
        self.command('Z', &[]);
    }
}
