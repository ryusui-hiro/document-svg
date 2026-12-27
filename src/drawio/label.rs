//! Cell labels: word wrapping by the font's character widths, and placement
//! inside the label's own box.
//!
//! The offsets that place a label in its box follow the source of mxGraph and
//! draw.io (Apache-2.0) closely; line breaking follows what a browser does.
//! See `THIRD_PARTY_NOTICES.md`.

use super::*;

pub(super) fn font_family(style: &Style) -> String {
    let requested = style.text("fontfamily", "Helvetica");
    let requested = requested.trim();
    let primary = if requested.is_empty() {
        "Helvetica".to_owned()
    } else if requested.contains(' ') && !requested.starts_with('\'') {
        format!("'{requested}'")
    } else {
        requested.to_owned()
    };
    format!("{primary}, Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif")
}

/// The style a label starts in.
pub(super) fn base_span(style: &Style) -> Span {
    let bits = style.number("fontstyle", 0.0) as i64;
    let mut span = Span::new(TextRun {
        text: String::new(),
        font_family: font_family(style),
        font_size: label_font_size(style.number("fontsize", DEFAULT_FONT_SIZE)),
        bold: bits & 1 != 0,
        italic: bits & 2 != 0,
        fill: Paint::Solid {
            color: style
                .color("fontcolor")
                .unwrap_or_else(|| "#000000".to_owned()),
            opacity: 1.0,
        },
        ..TextRun::default()
    });
    span.underline = bits & 4 != 0;
    span.line_through = bits & 8 != 0;
    span
}

/// The largest label font size drawn, in points: far past any real label,
/// and small enough for a renderer. A run of 18,700 characters at the
/// coordinate limit of 1,000,000 took rsvg over a minute to draw; at this
/// size it takes a few seconds.
const MAX_LABEL_FONT_SIZE: f64 = 10_000.0;

/// A font size from the style or from a label's HTML, which may say `inf`
/// or `1e400px`: an infinite size reached the page as `font-size="0"`.
pub(super) fn label_font_size(size: f64) -> f64 {
    if size.is_finite() {
        size.clamp(1.0, MAX_LABEL_FONT_SIZE)
    } else {
        DEFAULT_FONT_SIZE
    }
}

fn run_width(run: &TextRun) -> f64 {
    let widths = Widths::of(run);
    run.text
        .chars()
        .map(|character| run.font_size * widths.advance(character))
        .sum()
}

fn line_width(line: &[Span]) -> f64 {
    line.iter().map(span_width).sum()
}

fn span_width(span: &Span) -> f64 {
    match &span.picture {
        Some(picture) => picture.width,
        None => run_width(&span.run) + span.stretch,
    }
}

/// A line spread over `available` by widening its spaces, as
/// `text-align: justify` does. Each word becomes a span of its own.
fn justified(spans: Vec<Span>, available: f64) -> Vec<Span> {
    let space = [' ', '\u{a0}'];
    let text: String = spans.iter().map(|span| span.run.text.as_str()).collect();
    let gaps = text.trim_end_matches(' ').matches(space).count();
    let extra = (available - line_width(&spans)) / gaps.max(1) as f64;
    if gaps == 0 || extra <= 0.0 {
        return spans;
    }
    let mut left = gaps;
    let mut words = Vec::with_capacity(gaps + spans.len());
    for span in spans {
        if span.picture.is_some() {
            words.push(span);
            continue;
        }
        for word in span.run.text.split_inclusive(space) {
            let mut piece = span.clone();
            piece.run.text = word.to_owned();
            if word.ends_with(space) && left > 0 {
                piece.stretch = extra;
                left -= 1;
            }
            words.push(piece);
        }
    }
    words
}

/// The part of the font size a Helvetica label's baseline sits below the top
/// of its text.
pub(super) const ASCENT: f64 = 0.85;

/// How far the browser's box for a line of text reaches above and below the
/// baseline, as parts of the font size: what a `background-color` fills.
const TEXT_BOX: (f64, f64) = (0.92, 0.23);

/// Where the browser draws the line under text and the one through it, as the
/// distance of its middle below the baseline and its thickness, in parts of
/// the font size.
const UNDERLINE: (f64, f64) = (0.085, 0.1);
const LINE_THROUGH: (f64, f64) = (-0.26, 0.1);

/// How far before its item a browser starts a bullet, in parts of the font
/// size.
const BULLET_GAP: f64 = 0.85;

/// The colour a browser draws an `<hr>` in, whatever the text colour.
const RULE_COLOR: &str = "#808080";

/// Splits spans into lines, breaking on the last opportunity that still fits
/// `width`.
fn wrap_spans(spans: &[Span], width: f64) -> Vec<Vec<Span>> {
    let mut lines: Vec<Vec<(char, usize)>> = vec![Vec::new()];
    let mut used = 0.0;
    let mut word: Vec<(char, usize)> = Vec::new();
    let mut word_width = 0.0;
    let mut space: Vec<(char, usize)> = Vec::new();
    let mut space_width = 0.0;
    let (mut earlier, mut previous) = (None, None);
    let mut flush = |word: &mut Vec<(char, usize)>,
                     word_width: &mut f64,
                     space: &mut Vec<(char, usize)>,
                     space_width: &mut f64| {
        if word.is_empty() {
            return;
        }
        if used == 0.0 || used + *space_width + *word_width <= width {
            // White space a line starts with is not drawn.
            if used > 0.0 {
                lines.last_mut().expect("line").append(space);
                used += *space_width;
            }
        } else {
            lines.push(Vec::new());
            used = 0.0;
        }
        lines.last_mut().expect("line").append(word);
        used += *word_width;
        space.clear();
        *word_width = 0.0;
        *space_width = 0.0;
    };
    for (index, span) in spans.iter().enumerate() {
        let widths = Widths::of(&span.run);
        for character in span.run.text.chars() {
            let advance = match &span.picture {
                Some(picture) => picture.width,
                None => span.run.font_size * widths.advance(character),
            };
            // A no-break space is part of the word it stands in.
            if character.is_whitespace() && character != '\u{a0}' && !span.nowrap {
                flush(&mut word, &mut word_width, &mut space, &mut space_width);
                space.push((character, index));
                space_width += advance;
                (earlier, previous) = (None, None);
                continue;
            }
            // Chinese, Japanese and Korean text may break between any two
            // characters, as a browser breaks it, except before closing
            // punctuation or after an opening bracket.
            if !span.nowrap
                && previous.is_some_and(|previous| {
                    character == PICTURE
                        || previous == PICTURE
                        || breaks_between(earlier, previous, character)
                })
            {
                flush(&mut word, &mut word_width, &mut space, &mut space_width);
            }
            word.push((character, index));
            word_width += advance;
            (earlier, previous) = (previous, Some(character));
        }
    }
    flush(&mut word, &mut word_width, &mut space, &mut space_width);
    lines
        .into_iter()
        .map(|line| {
            // One span per style, so the SVG writer emits one tspan per style
            // change, not per glyph.
            let mut pieces: Vec<(usize, Span)> = Vec::new();
            for (character, index) in line {
                match pieces.last_mut() {
                    Some((last, span)) if *last == index => span.run.text.push(character),
                    _ => pieces.push((index, spans[index].with_text(character.to_string()))),
                }
            }
            pieces.into_iter().map(|(_, span)| span).collect()
        })
        .collect()
}

/// Whether a line may break between two characters with no space between
/// them: after a hyphen or question mark, round a dash, or around a Chinese,
/// Japanese or Korean character, unless the second may not start a line or the
/// first may not end one. Small kana and the
/// long vowel mark may start a line, as Chromium, which draws draw.io's
/// labels, allows by default.
fn breaks_between(earlier: Option<char>, previous: char, next: char) -> bool {
    const NO_LINE_START: &str =
        "、。，．・：；？！）〕］｝〉》」』】〙〗〟ゝゞヽヾ々〻!),.:;?]}%’”";
    const NO_LINE_END: &str = "（〔［｛〈《「『【〘〖〝([{‘“";
    match (previous, next) {
        ('\u{200b}', _) => return true,
        // A hyphen before a digit may be a minus sign, unless it joins it to
        // something.
        ('-', next) if next.is_ascii_digit() => {
            return earlier.is_some_and(|earlier| earlier.is_ascii_alphanumeric());
        }
        ('-' | '?', next) if next.is_alphanumeric() || "([{".contains(next) => return true,
        ('\u{2014}', '\u{2014}') => return false,
        ('\u{2013}' | '\u{2014}', next) => return !NO_LINE_START.contains(next),
        (previous, '\u{2014}') => return !NO_LINE_END.contains(previous),
        _ => {}
    }
    (is_cjk(previous) || is_cjk(next))
        && !NO_LINE_START.contains(next)
        && !NO_LINE_END.contains(previous)
}

/// Whether a vertical label holds characters a browser would keep upright.
pub(super) fn turns_upright_text(cell: &Cell) -> bool {
    matches!(
        cell.style.get("textdirection"),
        Some("vertical-rl" | "vertical-lr")
    ) && cell.label.chars().any(is_cjk)
}

fn is_cjk(character: char) -> bool {
    matches!(
        u32::from(character),
        0x1100..=0x11ff
            | 0x2e80..=0x303f
            | 0x3040..=0x30ff
            | 0x3100..=0x9fff
            | 0xac00..=0xd7af
            | 0xf900..=0xfaff
            | 0xfe30..=0xfe4f
            | 0xff00..=0xffef
            | 0x20000..=0x3ffff
    )
}

/// One line of a label, placed from the top of the text block.
struct Line {
    spans: Vec<Span>,
    width: f64,
    top: f64,
    height: f64,
    baseline: f64,
    left: f64,
    right: f64,
    align: Option<String>,
    marker: Option<TextRun>,
    /// The thickness of the rule drawn in place of text.
    rule: Option<f64>,
    /// The table drawn in place of text.
    table: Option<TableLayout>,
}

/// The room a label is laid out in.
#[derive(Clone, Copy, Default)]
pub(super) struct Room {
    /// The width text wraps at, when it does.
    pub(super) wrap: Option<f64>,
    /// The size of the box the label fills, which `100%` is of.
    pub(super) fill: Option<(f64, f64)>,
}

impl Room {
    pub(super) fn wrapping(width: f64) -> Self {
        Self {
            wrap: Some(width),
            fill: None,
        }
    }
}

/// Numbers what a label is drawn as: its lines, tables and boxes.
#[derive(Default)]
pub(super) struct Count {
    lines: usize,
    boxes: usize,
    pub(super) tables: usize,
}

/// The background and border of an element, placed from the top of the text
/// block.
struct PlacedBox {
    top: f64,
    height: f64,
    left: f64,
    right: f64,
    background: Option<String>,
    border: Option<Border>,
}

/// A label's lines, and the size of the block they make.
pub(super) struct Layout {
    lines: Vec<Line>,
    boxes: Vec<PlacedBox>,
    /// The widest line with its indents.
    pub(super) width: f64,
    pub(super) height: f64,
    /// Whether the text had to wrap, or is too wide even so.
    pub(super) wrapped: bool,
}

/// Sets a label's blocks one under the other, breaking lines that are longer
/// than the room there is.
pub(super) fn lay_out(markup: &Markup, room: Room) -> Layout {
    let mut layout = Layout {
        lines: Vec::new(),
        boxes: Vec::new(),
        width: 0.0,
        height: 0.0,
        wrapped: false,
    };
    // The first line of each block.
    let mut starts: Vec<usize> = Vec::with_capacity(markup.blocks.len() + 1);
    for block in &markup.blocks {
        layout.height += block.before;
        starts.push(layout.lines.len());
        let mut marker = block.marker.as_ref().map(|marker| TextRun {
            text: marker.clone(),
            ..block.strut.run.clone()
        });
        let mut add = |spans: Vec<Span>, height: f64, baseline: f64, rule: Option<f64>| {
            let width = line_width(&spans);
            layout.lines.push(Line {
                spans,
                width,
                top: layout.height,
                height,
                baseline,
                left: block.left,
                right: block.right,
                align: block.align.clone(),
                marker: marker.take(),
                rule,
                table: None,
            });
            layout.height += height;
            width
        };
        let spans = match &block.content {
            Content::Rule(thickness) => {
                add(Vec::new(), *thickness, 0.0, Some(*thickness));
                continue;
            }
            Content::Space(height) => {
                add(Vec::new(), *height, 0.0, None);
                continue;
            }
            Content::Table(table) => {
                let indents = block.left + block.right;
                let table = lay_out_table(
                    table,
                    Room {
                        wrap: room.wrap.map(|width| (width - indents).max(1.0)),
                        fill: room.fill.map(|(width, height)| (width - indents, height)),
                    },
                );
                let width = table.width + indents;
                layout.width = layout.width.max(width);
                layout.wrapped |= room.wrap.is_some_and(|wrap| width > wrap);
                add(Vec::new(), table.height, 0.0, None);
                layout.lines.last_mut().expect("table").table = Some(table);
                continue;
            }
            Content::Text(spans) => spans,
        };
        let available = room
            .wrap
            .map(|width| (width - block.left - block.right).max(1.0));
        let lines = match available {
            Some(available) if line_width(spans) > available => {
                layout.wrapped = true;
                wrap_spans(spans, available)
            }
            _ => vec![spans.clone()],
        };
        let last = lines.len() - 1;
        for (index, spans) in lines.into_iter().enumerate() {
            // The last line of a justified paragraph keeps its own width.
            let spans = match available {
                Some(available) if index < last && block.align.as_deref() == Some("justify") => {
                    justified(spans, available)
                }
                _ => spans,
            };
            // The text stands in the middle of its leading, and the line is
            // high enough for the tallest text on it and the element's own.
            let (mut above, mut below) = (0.0f64, 0.0f64);
            for span in spans.iter().chain([&block.strut]) {
                let size = span.run.font_size;
                let leading = span.leading.pixels(size);
                let ascent = rise(&span.run, leading);
                above = above.max(ascent + span.run.baseline_shift);
                below = below.max(leading - ascent - span.run.baseline_shift);
                if let Some(picture) = &span.picture {
                    let reach = picture.reach(size);
                    above = above.max(reach.0);
                    below = below.max(reach.1);
                }
            }
            let width = add(spans, above + below, above, None);
            layout.width = layout.width.max(block.left + width + block.right);
        }
    }
    layout.height += markup.after;
    starts.push(layout.lines.len());
    for element in &markup.boxes {
        let lines = &layout.lines[starts[element.blocks.start]..starts[element.blocks.end]];
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            continue;
        };
        layout.boxes.push(PlacedBox {
            top: first.top,
            height: last.top + last.height - first.top,
            left: element.left,
            right: element.right,
            background: element.background.clone(),
            border: element.border.clone(),
        });
    }
    layout
}

/// Where and how a label's lines are drawn.
pub(super) struct Placement<'a> {
    pub(super) cell: &'a Cell,
    /// The box the lines are aligned in, its top the top of the block.
    pub(super) area: Rect,
    /// The alignment of lines whose element does not set one.
    pub(super) align: &'a str,
    pub(super) transform: Matrix,
    pub(super) clip: Option<String>,
    /// Whether baselines fall on half units, where draw.io's export has the
    /// browser put those of upright text.
    pub(super) snapped: bool,
    /// Moves every baseline down.
    pub(super) shift: f64,
}

/// Draws laid-out lines, numbering them on from `count`.
pub(super) fn draw_lines(
    layout: Layout,
    placement: &Placement<'_>,
    count: &mut Count,
    nodes: &mut Vec<Node>,
) {
    let Placement {
        cell,
        area,
        align,
        transform,
        ref clip,
        snapped,
        shift,
    } = *placement;
    let meta = |kind: &str| SourceMeta {
        kind: kind.into(),
        source_id: cell.id.clone(),
        ..SourceMeta::default()
    };
    let colored = |id: String, rect: Rect, color: String| Node::Path {
        id,
        d: rectangle_path(rect),
        fill_rule: "nonzero".into(),
        fill: Paint::solid(color),
        stroke: Stroke::default(),
        transform,
        clip_id: clip.clone(),
        meta: meta("drawio-label-highlight"),
    };
    for element in layout.boxes {
        let rect = Rect {
            x: area.x + element.left,
            y: area.y + element.top,
            width: (area.width - element.left - element.right).max(0.0),
            height: element.height,
        };
        let (width, paint) = match element.border {
            Some(border) => (border.width, Paint::solid(border.color)),
            None => (0.0, Paint::None),
        };
        nodes.push(Node::Path {
            id: format!("drawio-{}-label-box-{}", cell.id, count.boxes),
            d: rectangle_path(rect.grow(-width / 2.0)),
            fill_rule: "nonzero".into(),
            fill: element.background.map_or(Paint::None, Paint::solid),
            stroke: Stroke {
                paint,
                width,
                ..Stroke::default()
            },
            transform,
            clip_id: clip.clone(),
            meta: meta("drawio-label-box"),
        });
        count.boxes += 1;
    }
    for line in layout.lines {
        let number = count.lines;
        let top = area.y + line.top;
        let (from, to) = (area.x + line.left, area.right() - line.right);
        if let Some(thickness) = line.rule {
            let y = top + thickness / 2.0;
            nodes.push(Node::Path {
                id: format!("drawio-{}-label-rule-{number}", cell.id),
                d: line_path((from, y), (to, y)),
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                stroke: Stroke {
                    paint: Paint::solid(RULE_COLOR),
                    width: thickness,
                    ..Stroke::default()
                },
                transform,
                clip_id: clip.clone(),
                meta: meta("drawio-label-rule"),
            });
            count.lines += 1;
            continue;
        }
        if let Some(table) = line.table {
            let area = Rect {
                x: from,
                y: top,
                ..area
            };
            let placement = Placement {
                area,
                align: line.align.as_deref().unwrap_or(align),
                clip: clip.clone(),
                ..*placement
            };
            draw_table(table, &placement, count, nodes);
            continue;
        }
        if line.spans.is_empty() && line.marker.is_none() {
            continue;
        }
        // A line too long for a box of a set width runs out at its end only.
        let own_align = if line.width > to - from + 0.01 {
            "start"
        } else {
            line.align.as_deref().unwrap_or(align)
        };
        let (mut anchor, mut x, start) = match own_align {
            "left" | "justify" | "start" => (TextAnchor::Start, from, from),
            "right" | "end" => (TextAnchor::End, to, to - line.width),
            _ => {
                let middle = (from + to) / 2.0;
                (TextAnchor::Middle, middle, middle - line.width / 2.0)
            }
        };
        let baseline = top + line.baseline + shift;
        let baseline = if snapped {
            (baseline * 2.0).round() / 2.0
        } else {
            baseline
        };
        let mut left = start;
        let mut drawn_over = Vec::new();
        for (part, span) in line.spans.iter().enumerate() {
            let width = span_width(span);
            let size = span.run.font_size;
            if let Some(color) = &span.highlight {
                nodes.push(colored(
                    format!("drawio-{}-label-highlight-{number}-{part}", cell.id),
                    Rect {
                        x: left,
                        y: baseline - span.run.baseline_shift - size * TEXT_BOX.0,
                        width,
                        height: size * (TEXT_BOX.0 + TEXT_BOX.1),
                    },
                    color.clone(),
                ));
            }
            for (wanted, (below, thickness), name) in [
                (span.underline, UNDERLINE, "underline"),
                (span.line_through, LINE_THROUGH, "line-through"),
            ] {
                if !wanted || width == 0.0 {
                    continue;
                }
                let y = baseline - span.run.baseline_shift + size * below;
                drawn_over.push(Node::Path {
                    id: format!("drawio-{}-label-{name}-{number}-{part}", cell.id),
                    d: line_path((left, y), (left + width, y)),
                    fill_rule: "nonzero".into(),
                    fill: Paint::None,
                    stroke: Stroke {
                        paint: span.run.fill.clone(),
                        width: size * thickness,
                        ..Stroke::default()
                    },
                    transform,
                    clip_id: clip.clone(),
                    meta: meta("drawio-label-line"),
                });
            }
            left += width;
        }
        let text = |id: String, x: f64, anchor: TextAnchor, runs: Vec<TextRun>| Node::Text {
            id,
            x,
            y: baseline,
            runs,
            anchor,
            transform,
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: clip.clone(),
            meta: meta("drawio-label"),
        };
        let mut runs: Vec<TextRun> = Vec::with_capacity(line.spans.len() + 1);
        if let Some(marker) = line.marker {
            // The marker stands outside the item's box, wherever the text in
            // the box is aligned to. Text at the box's edge follows on from a
            // number; a bullet stands further off.
            let numbered = marker.text.ends_with(". ");
            if numbered && (start - from).abs() < 1.0 {
                x = from - run_width(&marker);
                anchor = TextAnchor::Start;
                runs.push(marker);
            } else {
                let before = if numbered {
                    run_width(&marker)
                } else {
                    marker.font_size * BULLET_GAP
                };
                nodes.push(text(
                    format!("drawio-{}-label-marker-{number}", cell.id),
                    from - before,
                    TextAnchor::Start,
                    vec![marker],
                ));
            }
        }
        let pieces = |span: &Span| span.picture.is_some() || span.stretch > 0.0;
        if line.spans.iter().any(pieces) && runs.is_empty() {
            // Text between pictures, and the words of a justified line, are
            // placed piece by piece.
            (anchor, x) = (TextAnchor::Start, start);
        }
        let mut left = start;
        for (part, span) in line.spans.into_iter().enumerate() {
            left += span_width(&span);
            if let Some(picture) = span.picture {
                if !runs.is_empty() {
                    nodes.push(text(
                        format!("drawio-{}-label-{number}-{part}", cell.id),
                        x,
                        TextAnchor::Start,
                        std::mem::take(&mut runs),
                    ));
                }
                x = left;
                let area = picture.area(Rect {
                    x: left - picture.width,
                    y: baseline - picture.reach(span.run.font_size).0,
                    width: picture.width,
                    height: picture.height,
                });
                if let Some(href) = picture
                    .href
                    .filter(|_| area.width > 0.0 && area.height > 0.0)
                {
                    nodes.push(Node::Image {
                        id: format!("drawio-{}-label-image-{number}-{part}", cell.id),
                        href,
                        x: area.x,
                        y: area.y,
                        width: area.width,
                        height: area.height,
                        transform,
                        opacity: 1.0,
                        clip_id: clip.clone(),
                        meta: meta("drawio-label-image"),
                    });
                }
                continue;
            }
            match runs.last_mut() {
                Some(last) if same_style(last, &span.run) => last.text.push_str(&span.run.text),
                _ => runs.push(span.run),
            }
            if span.stretch > 0.0 {
                nodes.push(text(
                    format!("drawio-{}-label-{number}-{part}", cell.id),
                    x,
                    TextAnchor::Start,
                    std::mem::take(&mut runs),
                ));
                x = left;
            }
        }
        if !runs.is_empty() {
            nodes.push(text(
                format!("drawio-{}-label-{number}", cell.id),
                x,
                anchor,
                runs,
            ));
        }
        nodes.append(&mut drawn_over);
        count.lines += 1;
    }
}

/// How a label is turned with its shape: by how many degrees, and the
/// centre of the shape, about which draw.io turns both.
pub(super) type Turn = (f64, (f64, f64));

/// Which way the lines of a `textDirection=vertical-…` label follow each other.
#[derive(Clone, Copy, PartialEq)]
enum Sideways {
    RightToLeft,
    LeftToRight,
}

/// A box about the same middle with its width and height exchanged.
fn on_its_side(rect: Rect) -> Rect {
    let (x, y) = rect.center();
    Rect {
        x: x - rect.height / 2.0,
        y: y - rect.width / 2.0,
        width: rect.height,
        height: rect.width,
    }
}

/// How much of its size an alignment puts before the point it aligns to.
fn share(align: &str) -> f64 {
    match align {
        "left" | "top" => 0.0,
        "right" | "bottom" => 1.0,
        _ => 0.5,
    }
}

#[allow(clippy::too_many_lines)]
pub(super) fn draw_label(
    cell: &Cell,
    box_rect: Rect,
    turn: Turn,
    nodes: &mut Vec<Node>,
    bounds: &mut Option<Rect>,
    clips: &mut Vec<ClipPath>,
    is_edge: bool,
) {
    let style = &cell.style;
    if cell.label.trim().is_empty() || style.flag("nolabel") {
        return;
    }
    let mut base = base_span(style);
    let html = style.flag("html");
    let overflow = style.text("overflow", "visible");
    let overflow = if is_edge {
        "visible"
    } else {
        overflow.as_str()
    };
    // These three give the label the shape's whole width, without spacing.
    let stretches = matches!(overflow, "fill" | "width" | "block");
    let wrap = style.get("whitespace") == Some("wrap");
    // draw.io lays out a wrapping plain-text label with the browser too, as
    // if it were HTML.
    let browser_layout = html || wrap || stretches;
    let plain = !html && !wrap;
    let mut box_rect = box_rect;
    if !browser_layout {
        // draw.io gives a label it sets itself a box of at least one unit.
        box_rect.width = box_rect.width.max(1.0);
        box_rect.height = box_rect.height.max(1.0);
    }
    let upwards = style.get("horizontal") == Some("0");
    let downwards = match style.get("textdirection") {
        _ if is_edge || !browser_layout => None,
        Some("vertical-rl") => Some(Sideways::RightToLeft),
        Some("vertical-lr") => Some(Sideways::LeftToRight),
        _ => None,
    };
    let mut align = style.text("align", "center");
    let mut vertical = style.text("verticalalign", "middle");
    // `spacing` replaces draw.io's default inset of 2 rather than adding to
    // it; the side spacings add to it. draw.io's Graph.js adds 5 px above a
    // top-aligned label (`mxText.baseSpacingTop`).
    let spacing = style.number("spacing", LABEL_SPACING);
    let [mut left, mut right, mut top, mut bottom] = if stretches {
        [0.0; 4]
    } else {
        ["spacingleft", "spacingright", "spacingtop", "spacingbottom"]
            .map(|side| spacing + style.number(side, 0.0))
    };
    let lowered = if vertical == "top" && !stretches {
        5.0
    } else {
        0.0
    };
    top += lowered;
    // A label on its side is laid out in the box as the text sees it, and
    // turned with the text about the middle of the box.
    let (degrees, pivot) = turn;
    let at = |(x, y): (f64, f64)| Rect {
        x,
        y,
        width: 0.0,
        height: 0.0,
    };
    let mut transform = shape_transform(at(pivot), degrees, false, false);
    if upwards {
        let middle = if is_edge {
            // A connector has no box to turn: its label turns about the point
            // it is aligned to.
            let (x, y) = box_rect.center();
            (
                x + match align.as_str() {
                    "left" => left,
                    "right" => -right,
                    _ => (left - right) / 2.0,
                },
                y + match vertical.as_str() {
                    "top" => top,
                    "bottom" => -bottom,
                    _ => (top - bottom) / 2.0,
                },
            )
        } else {
            let middle = box_rect.center();
            box_rect = on_its_side(box_rect);
            middle
        };
        transform = compose(transform, shape_transform(at(middle), -90.0, false, false));
    }
    if downwards.is_some() {
        // draw.io places a vertical label by the width and height it would
        // have if it were not turned: one that hides its overflow by those of
        // its box, one that does not wrap by none for its length.
        let across = share(&align);
        let along = share(&vertical);
        if overflow == "hidden" {
            let shift = [
                1.0,
                0.0,
                0.0,
                1.0,
                across * (box_rect.width - left - right),
                along * (box_rect.height - top - bottom + lowered),
            ];
            transform = compose(transform, shift);
        }
        let middle = box_rect.center();
        transform = compose(transform, shape_transform(at(middle), 90.0, false, false));
        box_rect = on_its_side(box_rect);
        // Alignment and spacing are still those of the shape as it is seen,
        // so each side of the text takes what the side it is turned to has.
        (left, right, top, bottom) = (top, bottom, right, left);
        let turned = match align.as_str() {
            "left" => "bottom",
            "right" => "top",
            _ => "middle",
        };
        align = match vertical.as_str() {
            "top" => "left",
            "bottom" => "right",
            _ => "center",
        }
        .to_owned();
        vertical = turned.to_owned();
    }
    let mut markup = if html {
        html_label(&cell.label, &base)
    } else {
        if plain {
            // mxSvgCanvas2D sets its lines a whole number of pixels apart.
            let leading = (base.run.font_size * LINE_HEIGHT).round();
            base.leading = Leading::Pixels(leading);
        }
        plain_label(&cell.label, &base)
    };
    if markup.is_blank() {
        return;
    }
    let inside = Rect {
        x: box_rect.x + left,
        y: box_rect.y + top,
        width: box_rect.width - left - right,
        height: box_rect.height - top - bottom,
    };
    // An HTML label wraps inside a box that reaches a pixel further out on
    // each side than the inset its text is placed at, as draw.io lays it out.
    let outset = if stretches { 0.0 } else { 1.0 };
    // A browser gives the line of `labelBorderColor` room of its own round the
    // text.
    let border = style.color("labelbordercolor");
    let edge_width = if border.is_some() && browser_layout {
        1.0
    } else {
        0.0
    };
    // A connector has no width to wrap in: without a `labelWidth` each word goes
    // on a line of its own.
    let wrap_width = if is_edge {
        style.number("labelwidth", 0.0)
    } else {
        inside.width
    };
    if markup.pictures().any(|picture| picture.is_relative()) {
        // Such a picture is a share of the label's own width: that of its box
        // where it fills it, else of the text it stands with. In a label that
        // wraps, the picture's own size counts towards that too.
        let width = if stretches {
            inside.width
        } else if wrap && !is_edge {
            let own = lay_out(&markup, Room::default()).width;
            own.min(inside.width + 2.0 * outset)
        } else {
            markup.fit_pictures(0.0);
            lay_out(&markup, Room::default()).width
        };
        markup.fit_pictures(width);
    }
    let mut layout = lay_out(
        &markup,
        Room {
            wrap: wrap.then(|| (wrap_width + 2.0 * (outset - edge_width)).max(1.0)),
            fill: (overflow == "fill").then_some((
                box_rect.width - 2.0 * edge_width,
                box_rect.height - 2.0 * edge_width,
            )),
        },
    );
    if downwards == Some(Sideways::LeftToRight) {
        for line in &mut layout.lines {
            line.top = layout.height - line.top - line.height;
        }
        for element in &mut layout.boxes {
            element.top = layout.height - element.top - element.height;
        }
    }
    // A label that hides its overflow is no higher than its box, so a longer
    // one starts at the top whatever its alignment.
    let full = layout.height + 2.0 * edge_width;
    let shown = match overflow {
        "hidden" if browser_layout => {
            let lowered = if downwards.is_some() { 0.0 } else { lowered };
            let spaced = box_rect.height - top - bottom + lowered;
            full.min(spaced.max(0.0))
        }
        "width" | "block" if !plain => full.min(box_rect.height),
        "fill" => box_rect.height,
        _ => full,
    };
    // The block hugs the text, unless the text had to wrap, which stretches
    // it to the box it wrapped in.
    let own_width = layout.width + 2.0 * edge_width;
    let width = match overflow {
        "block" if !plain => inside.width + 2.0 * edge_width,
        _ if stretches && !plain => inside.width,
        _ if layout.wrapped && browser_layout && downwards.is_none() => {
            own_width.max(wrap_width + 2.0 * outset)
        }
        _ if layout.wrapped => inside.width.max(own_width),
        _ => own_width,
    };
    let (across, along) = (share(&align), share(&vertical));
    let whole = |value: f64| ((value * 1e6).round() / 1e6 + 0.5).floor();
    let (x, y) = if downwards.is_some() {
        // The same as below for a label on its side, whose lines run down the
        // page and follow each other to the left.
        let corner = (inside.x, inside.y + along * inside.height);
        let on_page = transform_point(transform, corner.0, corner.1);
        (
            corner.0 + across * (inside.width - width) + whole(on_page.1) - on_page.1,
            corner.1 - along * shown + along - 1.0 - (whole(on_page.0) - on_page.0),
        )
    } else if browser_layout {
        // draw.io gives the browser a box at the point the label is aligned to,
        // as wide as the label may be or else one unit across, and one unit
        // high. It rounds the box's corner to whole units.
        let anchor = (
            inside.x + across * inside.width,
            if stretches || vertical != "bottom" {
                inside.y + along * inside.height
            } else {
                inside.bottom() - 1.0
            },
        );
        let held = stretches || wrap || overflow == "hidden";
        let (offset, across_box) = if stretches {
            (-across * inside.width, inside.width)
        } else if held {
            let width = wrap_width + 2.0 * outset;
            (-across * width, width.round())
        } else {
            (0.0, 1.0)
        };
        let on_page = transform_point(transform, anchor.0, anchor.1);
        let corner = (
            anchor.0 + whole(on_page.0 + offset) - on_page.0,
            if overflow == "fill" {
                inside.y + whole(on_page.1 - along * inside.height)
                    - (on_page.1 - along * inside.height)
            } else {
                anchor.1 + whole(on_page.1) - on_page.1
            },
        );
        let x = match overflow {
            "block" => corner.0,
            _ => corner.0 + across * (across_box - width),
        };
        match overflow {
            "fill" => (x, corner.1),
            _ => (x, corner.1 + along * (1.0 - shown)),
        }
    } else {
        (
            inside.x + across * (inside.width - width),
            inside.y + along * (inside.height - shown),
        )
    };
    let block = Rect {
        x,
        y,
        width,
        height: shown,
    };
    if downwards.is_some() && !wrap && !stretches && overflow != "hidden" {
        let unmeasured = (inside.width - 1.0).max(0.0) * across;
        transform = compose(transform, [1.0, 0.0, 0.0, 1.0, -unmeasured, 0.0]);
    }
    // `textOpacity` thins out the whole label: text, boxes and rules together.
    let opacity = (style.number("textopacity", 100.0) / 100.0).clamp(0.0, 1.0);
    let page = nodes;
    let mut label_nodes = Vec::new();
    let nodes = &mut label_nodes;
    let background = style.color("labelbackgroundcolor");
    // draw.io draws the label box when it has a background, a border, or both.
    if background.is_some() || border.is_some() {
        // A browser puts the edges of upright boxes on whole pixels, two to the
        // unit, and draws the border inside them.
        let snap = |value: f64| {
            if browser_layout {
                (value * 2.0).round() / 2.0
            } else {
                value
            }
        };
        let (from, to) = (snap(block.y), snap(block.bottom()));
        let around = match border {
            Some(_) if browser_layout => -0.5,
            Some(_) => 1.0,
            None => 0.0,
        };
        nodes.push(Node::Path {
            id: format!("drawio-{}-label-background", cell.id),
            d: rectangle_path(
                Rect {
                    y: from,
                    height: to - from,
                    ..block
                }
                .grow(around),
            ),
            fill_rule: "nonzero".into(),
            fill: background.map_or(Paint::None, Paint::solid),
            stroke: match border {
                Some(border) => Stroke {
                    paint: Paint::solid(border),
                    width: 1.0,
                    ..Stroke::default()
                },
                None => Stroke::default(),
            },
            transform,
            clip_id: None,
            meta: SourceMeta {
                kind: "drawio-label-background".into(),
                source_id: cell.id.clone(),
                ..SourceMeta::default()
            },
        });
    }
    let clipped = match overflow {
        "hidden" if !browser_layout => Some(box_rect),
        "hidden" => Some(Rect {
            x: block.x + across * (block.width - inside.width - 2.0 * outset),
            width: inside.width + 2.0 * outset,
            ..block
        }),
        "fill" | "width" if !plain => Some(block),
        _ => None,
    };
    let clip = clipped
        .filter(|rect| rect.width > 0.0 && rect.height > 0.0)
        .map(|rect| {
            let id = unique_clip_id(clips, &format!("drawio-{}-label-clip", safe_id(&cell.id)));
            clips.push(ClipPath {
                id: id.clone(),
                d: rectangle_path(rect),
                transform,
                fill_rule: "nonzero".into(),
                parent_id: None,
                additional_paths: Vec::new(),
            });
            id
        });
    // A plain-text label is set by mxSvgCanvas2D rather than the browser: its
    // first baseline is a font size less one pixel below the top of the block,
    // and a centred one half a font size less one pixel below the middle.
    let shift = if browser_layout {
        0.0
    } else {
        let size = base.run.font_size;
        let rounded = base.leading.pixels(size) - size * LINE_HEIGHT;
        let below = match vertical.as_str() {
            "top" => 0.05 * size - 1.0 - rounded / 2.0,
            // The last baseline is 3 px above the spacing at any size.
            "bottom" => base.leading.pixels(size) / 2.0 - 0.35 * size - 3.0,
            _ => 0.15 * size - 1.0,
        };
        // That baseline is the same for every font.
        let leading = base.leading.pixels(size);
        below + (leading - size) / 2.0 + size * ASCENT - rise(&base.run, leading)
    };
    // A turned label reaches as far as its turned corners do. One that hides
    // its overflow is no larger than its shape, but its spacing can move it out.
    extend(bounds, turned_bounds(clipped.unwrap_or(block), transform));
    draw_lines(
        layout,
        &Placement {
            cell,
            area: block.grow(-edge_width),
            align: &align,
            transform,
            clip,
            shift,
            snapped: browser_layout && transform[..4] == IDENTITY[..4],
        },
        &mut Count::default(),
        nodes,
    );
    if opacity < 1.0 {
        page.push(Node::Group {
            id: format!("drawio-{}-label-group", cell.id),
            nodes: label_nodes,
            transform: IDENTITY,
            opacity,
            clip_id: None,
            meta: SourceMeta {
                kind: "drawio-label".into(),
                source_id: cell.id.clone(),
                ..SourceMeta::default()
            },
        });
    } else {
        page.append(&mut label_nodes);
    }
}

/// `value` with every character that is not a letter, digit, `-` or `_`
/// replaced, so that it can stand in `url(#...)`: a cell id such as `a b)`
/// would otherwise end the reference early and the clip would be ignored.
pub(super) fn safe_id(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

/// `base`, or `base` with a number after it, so that no two clip paths on
/// the page share an id. draw.io files edited by hand or pasted together
/// can repeat a cell id, and a second clip path with the same id would make
/// the second label or picture use the first cell's box.
pub(super) fn unique_clip_id(clips: &[ClipPath], base: &str) -> String {
    let taken = |id: &str| clips.iter().any(|clip| clip.id == id);
    if !taken(base) {
        return base.to_string();
    }
    // The clip's place on the page makes the name new in all but a
    // contrived file; each `_` added after it is another new name.
    let mut id = format!("{base}-{}", clips.len() + 1);
    while taken(&id) {
        id.push('_');
    }
    id
}
