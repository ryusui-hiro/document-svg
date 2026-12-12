//! Cell labels: the HTML subset draw.io writes into them, word wrapping by
//! script-aware character widths, and placement inside the label's own box.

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

pub(super) fn base_run(style: &Style) -> TextRun {
    let bits = style.number("fontstyle", 0.0) as i64;
    let opacity = (style.number("textopacity", 100.0) / 100.0).clamp(0.0, 1.0);
    TextRun {
        text: String::new(),
        font_family: font_family(style),
        font_size: label_font_size(style.number("fontsize", DEFAULT_FONT_SIZE)),
        bold: bits & 1 != 0,
        italic: bits & 2 != 0,
        fill: Paint::Solid {
            color: style
                .color("fontcolor")
                .unwrap_or_else(|| "#000000".to_owned()),
            opacity,
        },
        ..TextRun::default()
    }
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

/// Advance widths of printable ASCII in Helvetica, in thousandths of an em,
/// from the font's AFM metrics. Helvetica is draw.io's default label font,
/// and Arial, which stands in for it on most systems, has the same widths,
/// so wrapping with these breaks lines where draw.io does.
const HELVETICA: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

/// The same for Helvetica Bold.
const HELVETICA_BOLD: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 722, 722, 722, 722, 667,
    611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556,
    278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 334, 260, 334, 584,
];

/// The advance of one character of a label, as a fraction of the font size.
pub(super) fn advance(character: char, bold: bool) -> f64 {
    match u32::from(character) {
        code @ 0x20..=0x7e => {
            let table = if bold { &HELVETICA_BOLD } else { &HELVETICA };
            f64::from(table[(code - 0x20) as usize]) / 1000.0
        }
        _ => text_advance_factor(character),
    }
}

pub(super) fn run_width(run: &TextRun) -> f64 {
    run.text
        .chars()
        .map(|character| run.font_size * advance(character, run.bold))
        .sum()
}

pub(super) fn line_width(line: &[TextRun]) -> f64 {
    line.iter().map(run_width).sum()
}

/// Stands in the text for an `<hr>`: a line of its own that is drawn as a
/// rule across the label rather than as text. A private-use character, so
/// no label means it.
pub(super) const RULE: char = '\u{E000}';

/// The height an `<hr>` takes: its 1 px line between two 8 px margins, as
/// draw.io's labels show it.
const RULE_HEIGHT: f64 = 17.0;

fn is_rule(line: &[TextRun]) -> bool {
    line.len() == 1 && line[0].text.chars().eq([RULE])
}

/// The height a line of a label takes.
fn line_advance(line: &[TextRun], fallback: f64) -> f64 {
    if is_rule(line) {
        RULE_HEIGHT
    } else {
        line_height(line, fallback) * LINE_HEIGHT
    }
}

pub(super) fn line_height(line: &[TextRun], fallback: f64) -> f64 {
    line.iter()
        .map(|run| run.font_size)
        .fold(fallback, f64::max)
}

/// Split runs into lines, breaking on explicit newlines and, when `wrap` is
/// set, on the last word boundary that still fits `width`.
///
/// The paragraph each line belongs to comes with it: paragraphs are counted
/// by the explicit newlines before the line.
pub(super) fn wrap_paragraphs(
    runs: &[TextRun],
    width: f64,
    wrap: bool,
) -> Vec<(Vec<TextRun>, usize)> {
    // The index of the first line of each paragraph.
    let mut starts: Vec<usize> = vec![0];
    let mut lines: Vec<Vec<TextRun>> = vec![Vec::new()];
    let mut used = 0.0;
    let mut word: Vec<(char, TextRun)> = Vec::new();
    let mut word_width = 0.0;
    let mut space: Vec<(char, TextRun)> = Vec::new();
    let mut space_width = 0.0;
    let flush_word = |lines: &mut Vec<Vec<TextRun>>,
                      used: &mut f64,
                      word: &mut Vec<(char, TextRun)>,
                      word_width: &mut f64,
                      space: &mut Vec<(char, TextRun)>,
                      space_width: &mut f64| {
        if word.is_empty() {
            return;
        }
        let fits = !wrap || width <= 0.0 || *used + *space_width + *word_width <= width;
        if fits || *used == 0.0 {
            if *used > 0.0 || !wrap {
                append(lines.last_mut().expect("line"), space);
                *used += *space_width;
            }
        } else {
            lines.push(Vec::new());
            *used = 0.0;
        }
        append(lines.last_mut().expect("line"), word);
        *used += *word_width;
        word.clear();
        *word_width = 0.0;
        space.clear();
        *space_width = 0.0;
    };
    for run in runs {
        for character in run.text.chars() {
            if character == '\n' {
                flush_word(
                    &mut lines,
                    &mut used,
                    &mut word,
                    &mut word_width,
                    &mut space,
                    &mut space_width,
                );
                space.clear();
                space_width = 0.0;
                lines.push(Vec::new());
                starts.push(lines.len() - 1);
                used = 0.0;
                continue;
            }
            let advance = run.font_size * advance(character, run.bold);
            if character.is_whitespace() {
                flush_word(
                    &mut lines,
                    &mut used,
                    &mut word,
                    &mut word_width,
                    &mut space,
                    &mut space_width,
                );
                space.push((character, run.clone()));
                space_width += advance;
            } else {
                // Chinese, Japanese and Korean text may break between any two
                // characters, as a browser breaks it, except before closing
                // punctuation or after an opening bracket.
                let previous = word.last().map(|(previous, _)| *previous);
                if wrap && previous.is_some_and(|previous| breaks_between(previous, character)) {
                    flush_word(
                        &mut lines,
                        &mut used,
                        &mut word,
                        &mut word_width,
                        &mut space,
                        &mut space_width,
                    );
                }
                word.push((character, run.clone()));
                word_width += advance;
            }
        }
    }
    flush_word(
        &mut lines,
        &mut used,
        &mut word,
        &mut word_width,
        &mut space,
        &mut space_width,
    );
    lines
        .into_iter()
        .enumerate()
        .map(|(index, line)| (line, starts.partition_point(|&start| start <= index) - 1))
        .collect()
}

/// Whether a line may break between two characters with no space between
/// them: around a Chinese, Japanese or Korean character, unless the second
/// may not start a line or the first may not end one. Small kana and the
/// long vowel mark may start a line, as Chromium, which draws draw.io's
/// labels, allows by default.
pub(super) fn breaks_between(previous: char, next: char) -> bool {
    const NO_LINE_START: &str =
        "、。，．・：；？！）〕］｝〉》」』】〙〗〟ゝゞヽヾ々〻!),.:;?]}%’”";
    const NO_LINE_END: &str = "（〔［｛〈《「『【〘〖〝([{‘“";
    (is_cjk(previous) || is_cjk(next))
        && !NO_LINE_START.contains(next)
        && !NO_LINE_END.contains(previous)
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

/// Append characters to a line, merging each stretch that shares a style into
/// one run so the SVG writer emits one tspan per style change, not per glyph.
pub(super) fn append(line: &mut Vec<TextRun>, characters: &[(char, TextRun)]) {
    for (character, style) in characters {
        let same = line.last().is_some_and(|last| {
            last.font_family == style.font_family
                && last.font_size == style.font_size
                && last.bold == style.bold
                && last.italic == style.italic
                && last.fill == style.fill
                && last.baseline_shift == style.baseline_shift
        });
        if same {
            line.last_mut().expect("run").text.push(*character);
        } else {
            let mut run = style.clone();
            run.text.clear();
            run.text.push(*character);
            line.push(run);
        }
    }
}

#[allow(clippy::too_many_lines)]
pub(super) fn draw_label(
    cell: &Cell,
    box_rect: Rect,
    rotation: f64,
    nodes: &mut Vec<Node>,
    bounds: &mut Option<Rect>,
    clips: &mut Vec<ClipPath>,
    is_edge: bool,
) {
    if cell.label.trim().is_empty() {
        return;
    }
    let style = &cell.style;
    let base = base_run(style);
    let html = cell.label_is_html || style.flag("html");
    let (runs, aligns) = if html {
        html_label(&cell.label, &base)
    } else {
        (
            vec![TextRun {
                text: cell.label.replace("\r\n", "\n").replace('\r', "\n"),
                ..base.clone()
            }],
            Vec::new(),
        )
    };
    if runs.iter().all(|run| run.text.trim().is_empty()) {
        return;
    }
    // `spacing` replaces draw.io's default inset of 2 rather than adding to
    // it; the side spacings add to it.
    let spacing = style.number("spacing", LABEL_SPACING);
    let left = spacing + style.number("spacingleft", 0.0);
    let right = spacing + style.number("spacingright", 0.0);
    let top = spacing + style.number("spacingtop", 0.0);
    let bottom = spacing + style.number("spacingbottom", 0.0);
    if html
        && !is_edge
        && cell.label.to_ascii_lowercase().contains("<table")
        && draw_table_label(
            cell,
            &base,
            box_rect,
            (left, right, top, bottom),
            rotation,
            nodes,
            bounds,
        )
    {
        return;
    }
    // `overflow=hidden` keeps a label inside the shape it belongs to; `fill`
    // and `width` both bind the text to the shape's width.
    let overflow = style.text("overflow", "visible");
    let wrap = (style.get("whitespace") == Some("wrap")
        || matches!(overflow.as_str(), "fill" | "width"))
        && !is_edge;
    // An HTML label wraps inside a box that reaches a pixel further out on
    // each side than the inset its text is placed at, as draw.io lays it out.
    // draw.io lays out a wrapping plain-text label with the browser too, as
    // if it were HTML.
    let browser_layout = html || (wrap && style.get("whitespace") == Some("wrap"));
    let wrap_box = if wrap && browser_layout {
        Some((
            box_rect.x + left - 1.0,
            (box_rect.width - left - right + 2.0).max(1.0),
        ))
    } else {
        None
    };
    let available = wrap_box.map_or((box_rect.width - left - right).max(1.0), |(_, width)| width);
    let (lines, line_aligns): (Vec<_>, Vec<_>) = wrap_paragraphs(&runs, available, wrap)
        .into_iter()
        .filter(|(line, _)| !line.is_empty())
        .map(|(line, paragraph)| (line, aligns.get(paragraph).cloned().flatten()))
        .unzip();
    if lines.is_empty() {
        return;
    }
    let total = lines
        .iter()
        .map(|line| line_advance(line, base.font_size))
        .sum::<f64>();
    let vertical = style.text("verticalalign", "middle");
    // draw.io's Graph.js adds 5 px above a top-aligned label
    // (`mxText.baseSpacingTop`).
    let block_top = match vertical.as_str() {
        "top" => box_rect.y + top + 5.0,
        "bottom" => box_rect.bottom() - bottom - total,
        _ => box_rect.center().1 - total / 2.0,
    };
    let align = style.text("align", "center");
    let (anchor, anchor_x) = match align.as_str() {
        "left" => (TextAnchor::Start, box_rect.x + left),
        "right" => (TextAnchor::End, box_rect.right() - right),
        _ => (TextAnchor::Middle, box_rect.center().0),
    };
    let widest = lines
        .iter()
        .filter(|line| !is_rule(line))
        .map(|line| line_width(line))
        .fold(0.0, f64::max);
    let block = Rect {
        x: match anchor {
            TextAnchor::Start => anchor_x,
            TextAnchor::End => anchor_x - widest,
            TextAnchor::Middle => anchor_x - widest / 2.0,
        },
        y: block_top,
        width: widest,
        height: total,
    };
    // A label rotated with its shape, or turned on its side inside a swimlane
    // title, has to carry the same transform as the text it belongs to.
    let vertical_label = style.get("horizontal") == Some("0") && !is_edge;
    let transform = shape_transform(
        block,
        rotation + if vertical_label { -90.0 } else { 0.0 },
        false,
        false,
    );
    let background = style.color("labelbackgroundcolor");
    let border = style.color("labelbordercolor");
    // draw.io draws the label box when it has a background, a border, or both.
    if background.is_some() || border.is_some() {
        let wrapped = wrap_box.is_some_and(|(_, width)| {
            wrap_paragraphs(&runs, width, false)
                .iter()
                .any(|(line, _)| line_width(line) > width)
        });
        nodes.push(Node::Path {
            id: format!("drawio-{}-label-background", cell.id),
            // The background is the label's inline block: it hugs the text,
            // unless the text had to wrap, which stretches it to the wrap box.
            d: rectangle_path(match wrap_box.filter(|_| wrapped) {
                Some((x, width)) => Rect {
                    x,
                    width,
                    ..block.grow(1.0)
                },
                None => block.grow(1.0),
            }),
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
    let clip = (overflow == "hidden" && !is_edge && box_rect.width > 0.0).then(|| {
        let id = unique_clip_id(clips, &format!("drawio-{}-label-clip", safe_id(&cell.id)));
        clips.push(ClipPath {
            id: id.clone(),
            d: rectangle_path(box_rect),
            transform,
            fill_rule: "nonzero".into(),
            parent_id: None,
            additional_paths: Vec::new(),
        });
        id
    });
    // A plain-text label is set by mxSvgCanvas2D rather than the browser: its
    // first baseline is a font size less one pixel below the top of the block,
    // and a centred one sits 2 px low, half the difference between draw.io's
    // extra top and bottom spacing.
    let plain_shift = if browser_layout {
        0.0
    } else {
        match vertical.as_str() {
            "top" => 0.1 * base.font_size - 1.0,
            "bottom" => 0.0,
            _ => 1.0 + 0.1 * base.font_size,
        }
    };
    let mut offset = 0.0;
    for (index, (line, own_align)) in lines.into_iter().zip(line_aligns).enumerate() {
        if is_rule(&line) {
            let y = block_top + offset + RULE_HEIGHT / 2.0;
            offset += RULE_HEIGHT;
            nodes.push(Node::Path {
                id: format!("drawio-{}-label-rule-{index}", cell.id),
                d: line_path((box_rect.x, y), (box_rect.right(), y)),
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                // A browser's `<hr>` is grey whatever the text colour.
                stroke: Stroke {
                    paint: Paint::solid("#808080"),
                    width: 1.0,
                    ..Stroke::default()
                },
                transform,
                clip_id: clip.clone(),
                meta: SourceMeta {
                    kind: "drawio-label-rule".into(),
                    source_id: cell.id.clone(),
                    ..SourceMeta::default()
                },
            });
            continue;
        }
        let size = line_height(&line, base.font_size);
        let baseline =
            block_top + offset + size * (LINE_HEIGHT - 1.0) / 2.0 + size * 0.8 + plain_shift;
        offset += size * LINE_HEIGHT;
        // A paragraph with its own `text-align` lines up inside the block,
        // which is as wide as its widest line and placed by the style's align.
        let (anchor, x) = match own_align.as_deref() {
            Some("left" | "justify" | "start") => (TextAnchor::Start, block.x),
            Some("right" | "end") => (TextAnchor::End, block.right()),
            Some("center") => (TextAnchor::Middle, block.center().0),
            _ => (anchor, anchor_x),
        };
        nodes.push(Node::Text {
            id: format!("drawio-{}-label-{index}", cell.id),
            x,
            y: baseline,
            runs: line,
            anchor,
            transform,
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: clip.clone(),
            meta: SourceMeta {
                kind: "drawio-label".into(),
                source_id: cell.id.clone(),
                ..SourceMeta::default()
            },
        });
    }
    // A clipped label cannot make the page bigger than the shape it sits in.
    if clip.is_none() {
        // A turned label reaches as far as its turned corners do.
        extend(bounds, turned_bounds(block, transform));
    }
}

/// Read the small HTML subset draw.io writes into a label into styled runs.
///
/// Anything outside `<br>`, `<div>`, `<p>`, `<b>`, `<i>` and `<font>` keeps its
/// text and loses its markup, which is what a preview needs: the words are all
/// there and no tag ever reaches the SVG as literal text.
///
/// Next to the runs comes the `text-align` of each paragraph (the text
/// between two line breaks), when a `div` or `p` around it sets one.
/// `value` with every character that is not a letter, digit, `-` or `_`
/// replaced, so that it can stand in `url(#...)`: a cell id such as `a b)`
/// would otherwise end the reference early and the clip would be ignored.
fn safe_id(value: &str) -> String {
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
/// the second label use the first cell's box.
fn unique_clip_id(clips: &[ClipPath], base: &str) -> String {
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

pub(super) fn html_label(text: &str, base: &TextRun) -> (Vec<TextRun>, Vec<Option<String>>) {
    let mut aligns: Vec<Option<String>> = vec![None];
    let mut align_stack: Vec<Option<String>> = Vec::new();
    // Whether the current paragraph has had no text yet, so the first text
    // to arrive decides its alignment.
    let mut fresh = true;
    let mut runs = Vec::new();
    let mut current = base.clone();
    let mut pending = String::new();
    let mut bold = 0usize;
    let mut italic = 0usize;
    let mut fonts = Vec::<TextRun>::new();
    // Open lists, innermost last: `None` for a bulleted list, the number of
    // the next item for a numbered one.
    let mut lists = Vec::<Option<u32>>::new();
    let mut characters = text.chars().peekable();
    let flush = |pending: &mut String, run: &TextRun, runs: &mut Vec<TextRun>| {
        if pending.is_empty() {
            return;
        }
        runs.push(TextRun {
            text: std::mem::take(pending),
            ..run.clone()
        });
    };
    while let Some(character) = characters.next() {
        match character {
            '<' => {
                let mut tag = String::new();
                for next in characters.by_ref() {
                    if next == '>' {
                        break;
                    }
                    tag.push(next);
                }
                let closing = tag.starts_with('/');
                let body = tag.trim_start_matches('/').trim();
                let name = body
                    .split(|character: char| character.is_whitespace() || character == '/')
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                match name.as_str() {
                    "br" => {
                        pending.push('\n');
                        aligns.push(None);
                        fresh = true;
                    }
                    // A rule is a paragraph of its own, drawn as a line.
                    "hr" if !closing => {
                        if !pending.is_empty() || !runs.is_empty() {
                            pending.push('\n');
                            aligns.push(None);
                        }
                        pending.push(RULE);
                        pending.push('\n');
                        aligns.push(None);
                        fresh = true;
                    }
                    "div" | "p" | "li" | "tr" => {
                        if !closing && (!pending.is_empty() || !runs.is_empty()) {
                            pending.push('\n');
                            aligns.push(None);
                            fresh = true;
                        }
                        if matches!(name.as_str(), "div" | "p") {
                            if closing {
                                align_stack.pop();
                            } else if align_stack.len() < 64 {
                                let inherited = align_stack.last().cloned().flatten();
                                align_stack.push(text_align(body).or(inherited));
                            }
                        }
                        // An item starts with its list's marker, as a browser
                        // draws it.
                        if name == "li" && !closing {
                            if fresh {
                                *aligns.last_mut().expect("paragraph") =
                                    align_stack.last().cloned().flatten();
                                fresh = false;
                            }
                            match lists.last_mut() {
                                Some(Some(number)) => {
                                    pending.push_str(&format!("{number}. "));
                                    *number = number.saturating_add(1);
                                }
                                _ => pending.push_str("\u{2022} "),
                            }
                        }
                    }
                    "ul" | "ol" => {
                        if closing {
                            lists.pop();
                        } else if lists.len() < 32 {
                            lists.push((name == "ol").then(|| {
                                html_attributes(body)
                                    .into_iter()
                                    .find(|(key, _)| key == "start")
                                    .and_then(|(_, value)| value.trim().parse().ok())
                                    .unwrap_or(1)
                            }));
                        }
                    }
                    "b" | "strong" => {
                        flush(&mut pending, &current, &mut runs);
                        if closing {
                            bold = bold.saturating_sub(1);
                        } else {
                            bold += 1;
                        }
                        current.bold = base.bold || bold > 0;
                    }
                    "i" | "em" => {
                        flush(&mut pending, &current, &mut runs);
                        if closing {
                            italic = italic.saturating_sub(1);
                        } else {
                            italic += 1;
                        }
                        current.italic = base.italic || italic > 0;
                    }
                    // Smaller text, raised or lowered, as a browser draws
                    // `sup` and `sub`.
                    "sup" | "sub" => {
                        flush(&mut pending, &current, &mut runs);
                        if closing {
                            if let Some(previous) = fonts.pop() {
                                current = previous;
                            }
                        } else {
                            fonts.push(current.clone());
                            let size = current.font_size;
                            current.font_size = size * 0.83;
                            current.baseline_shift += if name == "sup" {
                                size * 0.35
                            } else {
                                -size * 0.2
                            };
                        }
                    }
                    // A heading is a block of its own, bold, at a browser's
                    // sizes for its level. Its margins are not reproduced.
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        flush(&mut pending, &current, &mut runs);
                        if !pending.is_empty() || !runs.is_empty() {
                            pending.push('\n');
                            aligns.push(None);
                            fresh = true;
                        }
                        if closing {
                            if let Some(previous) = fonts.pop() {
                                current = previous;
                            }
                        } else {
                            fonts.push(current.clone());
                            current.font_size *= match name.as_str() {
                                "h1" => 2.0,
                                "h2" => 1.5,
                                "h3" => 1.17,
                                "h4" => 1.0,
                                "h5" => 0.83,
                                _ => 0.67,
                            };
                            current.bold = true;
                        }
                    }
                    // `<small>` and `<big>` are a browser's `smaller` and
                    // `larger`, a step of 1.2 each way; `<code>` and `<tt>`
                    // are in its monospace font.
                    "small" | "big" | "code" | "tt" | "kbd" | "samp" => {
                        flush(&mut pending, &current, &mut runs);
                        if closing {
                            if let Some(previous) = fonts.pop() {
                                current = previous;
                            }
                        } else {
                            fonts.push(current.clone());
                            match name.as_str() {
                                "small" => current.font_size /= 1.2,
                                "big" => current.font_size *= 1.2,
                                _ => current.font_family = "monospace".to_owned(),
                            }
                        }
                    }
                    "font" | "span" | "a" => {
                        flush(&mut pending, &current, &mut runs);
                        if closing {
                            if let Some(previous) = fonts.pop() {
                                current = previous;
                            }
                        } else {
                            fonts.push(current.clone());
                            // A link is in the browser's link blue unless its
                            // own style colours it. Its underline is not drawn.
                            if name == "a" {
                                current.fill = Paint::solid("#0000EE".to_owned());
                            }
                            apply_inline_style(body, &mut current);
                        }
                    }
                    _ => {}
                }
            }
            '&' => {
                if fresh {
                    *aligns.last_mut().expect("paragraph") = align_stack.last().cloned().flatten();
                    fresh = false;
                }
                let mut entity = String::new();
                let mut terminated = false;
                while let Some(&next) = characters.peek() {
                    if next == ';' {
                        characters.next();
                        terminated = true;
                        break;
                    }
                    if entity.len() >= 12 || next == '<' || next == '&' || next.is_whitespace() {
                        break;
                    }
                    entity.push(next);
                    characters.next();
                }
                // A label that already went through XML unescaping can hold a
                // bare ampersand, which is text and not the start of a
                // reference.
                if terminated && !entity.is_empty() {
                    pending.push_str(&decode_entity(&entity));
                } else if terminated {
                    pending.push_str("&;");
                } else {
                    pending.push_str(&decode_unterminated_entity(&entity));
                }
            }
            '\n' => {
                pending.push(character);
                aligns.push(None);
                fresh = true;
            }
            _ => {
                if fresh && !character.is_whitespace() {
                    *aligns.last_mut().expect("paragraph") = align_stack.last().cloned().flatten();
                    fresh = false;
                }
                pending.push(character);
            }
        }
    }
    flush(&mut pending, &current, &mut runs);
    if runs.is_empty() {
        runs.push(base.clone());
    }
    (runs, aligns)
}

/// The `text-align` a tag's `style` (or old `align` attribute) sets.
fn text_align(tag: &str) -> Option<String> {
    let attributes = html_attributes(tag);
    let from_style = attributes
        .iter()
        .filter(|(name, _)| name == "style")
        .flat_map(|(_, value)| value.split(';'))
        .filter_map(|declaration| declaration.split_once(':'))
        .find(|(property, _)| property.trim().eq_ignore_ascii_case("text-align"))
        .map(|(_, value)| value.trim().to_ascii_lowercase());
    from_style
        .or_else(|| {
            attributes
                .iter()
                .find(|(name, _)| name == "align")
                .map(|(_, value)| value.trim().to_ascii_lowercase())
        })
        .filter(|value| {
            matches!(
                value.as_str(),
                "left" | "right" | "center" | "justify" | "start" | "end"
            )
        })
}

/// Pull colour, face and size out of a `font` or `span` tag's attributes.
pub(super) fn apply_inline_style(tag: &str, run: &mut TextRun) {
    for (name, value) in html_attributes(tag) {
        match name.as_str() {
            "color" => {
                if let Some(color) = parse_color(&value) {
                    run.fill = Paint::solid(color);
                }
            }
            "face" => run.font_family = font_family(&Style::parse(&format!("fontFamily={value}"))),
            "size" => {
                // HTML font sizes are 1-7 steps, not points.
                if let Ok(step) = value.trim().parse::<f64>()
                    && (1.0..=7.0).contains(&step)
                {
                    run.font_size = DEFAULT_FONT_SIZE * (0.75 + step * 0.125);
                }
            }
            "style" => {
                for declaration in value.split(';') {
                    let Some((property, setting)) = declaration.split_once(':') else {
                        continue;
                    };
                    let setting = setting.trim();
                    match property.trim().to_ascii_lowercase().as_str() {
                        "color" => {
                            if let Some(color) = parse_color(setting) {
                                run.fill = Paint::solid(color);
                            }
                        }
                        "font-size" => {
                            if let Ok(size) = setting.trim_end_matches("px").trim().parse::<f64>()
                                && size > 0.0
                            {
                                run.font_size = label_font_size(size);
                            }
                        }
                        "font-weight" => {
                            run.bold = setting == "bold"
                                || setting.parse::<f64>().is_ok_and(|weight| weight >= 600.0);
                        }
                        "font-style" => run.italic = setting == "italic",
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn html_attributes(tag: &str) -> Vec<(String, String)> {
    let mut attributes = Vec::new();
    let mut characters = tag.chars().peekable();
    // Skip the element name.
    while characters
        .peek()
        .is_some_and(|character| !character.is_whitespace())
    {
        characters.next();
    }
    loop {
        while characters
            .peek()
            .is_some_and(|character| character.is_whitespace())
        {
            characters.next();
        }
        let mut name = String::new();
        while let Some(&character) = characters.peek() {
            if character == '=' || character.is_whitespace() {
                break;
            }
            name.push(character);
            characters.next();
        }
        if name.is_empty() {
            break;
        }
        if characters.peek() != Some(&'=') {
            continue;
        }
        characters.next();
        let mut value = String::new();
        match characters.peek().copied() {
            Some(quote @ ('"' | '\'')) => {
                characters.next();
                for character in characters.by_ref() {
                    if character == quote {
                        break;
                    }
                    value.push(character);
                }
            }
            _ => {
                while let Some(&character) = characters.peek() {
                    if character.is_whitespace() {
                        break;
                    }
                    value.push(character);
                    characters.next();
                }
            }
        }
        attributes.push((name.trim_matches('/').to_ascii_lowercase(), value));
    }
    attributes
}

pub(super) fn decode_entity(entity: &str) -> String {
    if let Some(character) = named_entity(entity) {
        return character.to_string();
    }
    match entity.to_ascii_lowercase().as_str() {
        "amp" => return "&".into(),
        "lt" => return "<".into(),
        "gt" => return ">".into(),
        "quot" => return "\"".into(),
        "apos" | "#39" => return "'".into(),
        "nbsp" | "#160" => return "\u{a0}".into(),
        _ => {}
    }
    if let Some((character, "")) = numeric_entity(entity) {
        return character.to_string();
    }
    // A browser reads the longest legacy name at the start of an unknown one,
    // so `&copyright;` is `©right;`.
    match legacy_prefix(entity) {
        Some((character, rest)) => format!("{character}{rest};"),
        None => format!("&{entity};"),
    }
}

/// A reference with no semicolon, read as a browser reads one: a numeric
/// reference still counts, and so does one of the HTML 4 Latin-1 names and the
/// four markup escapes, but no other name. `&copy 2026` is `© 2026`, while
/// `&rarr next` stays as it is.
fn decode_unterminated_entity(entity: &str) -> String {
    if let Some((character, rest)) = numeric_entity(entity) {
        return format!("{character}{rest}");
    }
    match legacy_prefix(entity) {
        Some((character, rest)) => format!("{character}{rest}"),
        None => format!("&{entity}"),
    }
}

/// `#169` or `#x2192`, with whatever follows the digits.
fn numeric_entity(entity: &str) -> Option<(char, &str)> {
    let digits = entity.strip_prefix('#')?;
    let (radix, digits) = match digits.strip_prefix(['x', 'X']) {
        Some(hex) => (16, hex),
        None => (10, digits),
    };
    let end = digits
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(digits.len());
    let value = u32::from_str_radix(&digits[..end], radix).ok()?;
    Some((char::from_u32(value).unwrap_or('\u{fffd}'), &digits[end..]))
}

/// The HTML 4 Latin-1 names, U+00A0 to U+00FF in order. A browser accepts
/// these, and only these and the markup escapes, without a semicolon.
const LATIN1_ENTITIES: [&str; 96] = [
    "nbsp", "iexcl", "cent", "pound", "curren", "yen", "brvbar", "sect", "uml", "copy", "ordf",
    "laquo", "not", "shy", "reg", "macr", "deg", "plusmn", "sup2", "sup3", "acute", "micro",
    "para", "middot", "cedil", "sup1", "ordm", "raquo", "frac14", "frac12", "frac34", "iquest",
    "Agrave", "Aacute", "Acirc", "Atilde", "Auml", "Aring", "AElig", "Ccedil", "Egrave", "Eacute",
    "Ecirc", "Euml", "Igrave", "Iacute", "Icirc", "Iuml", "ETH", "Ntilde", "Ograve", "Oacute",
    "Ocirc", "Otilde", "Ouml", "times", "Oslash", "Ugrave", "Uacute", "Ucirc", "Uuml", "Yacute",
    "THORN", "szlig", "agrave", "aacute", "acirc", "atilde", "auml", "aring", "aelig", "ccedil",
    "egrave", "eacute", "ecirc", "euml", "igrave", "iacute", "icirc", "iuml", "eth", "ntilde",
    "ograve", "oacute", "ocirc", "otilde", "ouml", "divide", "oslash", "ugrave", "uacute", "ucirc",
    "uuml", "yacute", "thorn", "yuml",
];

/// The longest legacy name at the start of `entity`, and what follows it.
fn legacy_prefix(entity: &str) -> Option<(char, &str)> {
    let escapes = [
        ("amp", '&'),
        ("AMP", '&'),
        ("lt", '<'),
        ("LT", '<'),
        ("gt", '>'),
        ("GT", '>'),
        ("quot", '"'),
        ("QUOT", '"'),
        ("COPY", '\u{a9}'),
        ("REG", '\u{ae}'),
    ];
    LATIN1_ENTITIES
        .iter()
        .enumerate()
        .filter_map(|(index, name)| {
            char::from_u32(0xa0 + index as u32).map(|character| (*name, character))
        })
        .chain(escapes)
        .filter(|(name, _)| entity.starts_with(name))
        .max_by_key(|(name, _)| name.len())
        .map(|(name, character)| (character, &entity[name.len()..]))
}

/// The HTML named character references a label is likely to hold, by their
/// case-sensitive names.
pub(crate) fn named_entity(name: &str) -> Option<char> {
    const GREEK_UPPER: [&str; 25] = [
        "Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta", "Eta", "Theta", "Iota", "Kappa",
        "Lambda", "Mu", "Nu", "Xi", "Omicron", "Pi", "Rho", "", "Sigma", "Tau", "Upsilon", "Phi",
        "Chi", "Psi", "Omega",
    ];
    const GREEK_LOWER: [&str; 25] = [
        "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa",
        "lambda", "mu", "nu", "xi", "omicron", "pi", "rho", "sigmaf", "sigma", "tau", "upsilon",
        "phi", "chi", "psi", "omega",
    ];
    if let Some(index) = LATIN1_ENTITIES.iter().position(|entity| *entity == name) {
        return char::from_u32(0xa0 + index as u32);
    }
    for (table, start) in [(GREEK_UPPER, 0x391), (GREEK_LOWER, 0x3b1)] {
        if let Some(index) = table
            .iter()
            .position(|entity| !entity.is_empty() && *entity == name)
        {
            return char::from_u32(start + index as u32);
        }
    }
    let code = match name {
        "OElig" => 0x152,
        "oelig" => 0x153,
        "Scaron" => 0x160,
        "scaron" => 0x161,
        "Yuml" => 0x178,
        "fnof" => 0x192,
        "circ" => 0x2c6,
        "tilde" => 0x2dc,
        "thetasym" => 0x3d1,
        "upsih" => 0x3d2,
        "piv" => 0x3d6,
        "ensp" => 0x2002,
        "emsp" => 0x2003,
        "thinsp" => 0x2009,
        "zwnj" => 0x200c,
        "zwj" => 0x200d,
        "lrm" => 0x200e,
        "rlm" => 0x200f,
        "ndash" => 0x2013,
        "mdash" => 0x2014,
        "lsquo" => 0x2018,
        "rsquo" => 0x2019,
        "sbquo" => 0x201a,
        "ldquo" => 0x201c,
        "rdquo" => 0x201d,
        "bdquo" => 0x201e,
        "dagger" => 0x2020,
        "Dagger" => 0x2021,
        "bull" => 0x2022,
        "hellip" => 0x2026,
        "permil" => 0x2030,
        "prime" => 0x2032,
        "Prime" => 0x2033,
        "lsaquo" => 0x2039,
        "rsaquo" => 0x203a,
        "oline" => 0x203e,
        "frasl" => 0x2044,
        "euro" => 0x20ac,
        "image" => 0x2111,
        "weierp" => 0x2118,
        "real" => 0x211c,
        "trade" | "TRADE" => 0x2122,
        "alefsym" => 0x2135,
        "larr" => 0x2190,
        "uarr" => 0x2191,
        "rarr" => 0x2192,
        "darr" => 0x2193,
        "harr" => 0x2194,
        "crarr" => 0x21b5,
        "lArr" => 0x21d0,
        "uArr" => 0x21d1,
        "rArr" => 0x21d2,
        "dArr" => 0x21d3,
        "hArr" => 0x21d4,
        "forall" => 0x2200,
        "part" => 0x2202,
        "exist" => 0x2203,
        "empty" => 0x2205,
        "nabla" => 0x2207,
        "isin" => 0x2208,
        "notin" => 0x2209,
        "ni" => 0x220b,
        "prod" => 0x220f,
        "sum" => 0x2211,
        "minus" => 0x2212,
        "lowast" => 0x2217,
        "radic" => 0x221a,
        "prop" => 0x221d,
        "infin" => 0x221e,
        "ang" => 0x2220,
        "and" => 0x2227,
        "or" => 0x2228,
        "cap" => 0x2229,
        "cup" => 0x222a,
        "int" => 0x222b,
        "there4" => 0x2234,
        "sim" => 0x223c,
        "cong" => 0x2245,
        "asymp" => 0x2248,
        "ne" => 0x2260,
        "equiv" => 0x2261,
        "le" => 0x2264,
        "ge" => 0x2265,
        "sub" => 0x2282,
        "sup" => 0x2283,
        "nsub" => 0x2284,
        "sube" => 0x2286,
        "supe" => 0x2287,
        "oplus" => 0x2295,
        "otimes" => 0x2297,
        "perp" => 0x22a5,
        "sdot" => 0x22c5,
        "lceil" => 0x2308,
        "rceil" => 0x2309,
        "lfloor" => 0x230a,
        "rfloor" => 0x230b,
        "lang" => 0x27e8,
        "rang" => 0x27e9,
        "loz" => 0x25ca,
        "spades" => 0x2660,
        "clubs" => 0x2663,
        "hearts" => 0x2665,
        "diams" => 0x2666,
        "check" | "checkmark" => 0x2713,
        "cross" => 0x2717,
        "starf" => 0x2605,
        "star" => 0x2606,
        "percnt" => 0x25,
        "excl" => 0x21,
        "num" => 0x23,
        "dollar" => 0x24,
        "lpar" => 0x28,
        "rpar" => 0x29,
        "ast" => 0x2a,
        "plus" => 0x2b,
        "comma" => 0x2c,
        "period" => 0x2e,
        "sol" => 0x2f,
        "colon" => 0x3a,
        "semi" => 0x3b,
        "equals" => 0x3d,
        "quest" => 0x3f,
        "commat" => 0x40,
        "lsqb" | "lbrack" => 0x5b,
        "bsol" => 0x5c,
        "rsqb" | "rbrack" => 0x5d,
        "Hat" => 0x5e,
        "lowbar" => 0x5f,
        "grave" => 0x60,
        "lcub" | "lbrace" => 0x7b,
        "verbar" | "vert" => 0x7c,
        "rcub" | "rbrace" => 0x7d,
        _ => return None,
    };
    char::from_u32(code)
}
