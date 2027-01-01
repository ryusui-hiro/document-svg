//! Vertical text shared by the Office readers: which characters stand
//! upright in a line set top to bottom, and the split of a turned line into
//! those upright characters and the turned runs between them. PowerPoint's
//! `eaVert` and Word's `tbRl` text direction both draw text this way.

use crate::ir::{Matrix, Node, TextAnchor, TextRun, compose};
use crate::ooxml::font_metrics::{FontMetrics, plain_name};
use crate::ooxml::text_advance_factor;

/// A quarter turn anticlockwise about (`center_x`, `center_y`), which stands a
/// character of a line turned a quarter clockwise upright again.
fn quarter_turn_back(center_x: f64, center_y: f64) -> Matrix {
    [
        0.0,
        -1.0,
        1.0,
        0.0,
        center_x - center_y,
        center_y + center_x,
    ]
}

/// Characters that `eaVert` text shows upright: kana, CJK ideographs,
/// Hangul and full-width forms. Brackets, dashes and the long vowel mark
/// stay turned with the line, which is how vertical text draws them.
pub(crate) fn stands_upright_in_vertical_text(character: char) -> bool {
    if matches!(
        character,
        '（' | '）'
            | '「'
            | '」'
            | '『'
            | '』'
            | '【'
            | '】'
            | '〔'
            | '〕'
            | '［'
            | '］'
            | '｛'
            | '｝'
            | '〈'
            | '〉'
            | '《'
            | '》'
            | 'ー'
            | '－'
            | '～'
            | '〜'
            | '…'
            | '‥'
            | '—'
            | '―'
    ) {
        return false;
    }
    matches!(
        u32::from(character),
        0x1100..=0x11FF
            | 0x2E80..=0x2FDF
            | 0x3000..=0x30FF
            | 0x3130..=0x318F
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2FFFF
    )
}

/// Opens and closes a run set horizontally inside vertical text (Word's
/// `w:eastAsianLayout w:vert`, 縦中横). These control characters cannot occur
/// in XML text, measure nothing, and are taken out before a page is written.
pub(crate) const HORIZONTAL_IN_VERTICAL_START: char = '\u{2}';
pub(crate) const HORIZONTAL_IN_VERTICAL_END: char = '\u{3}';

/// One piece of a line: a character, or a run of characters set horizontally
/// in one em of the vertical line.
enum Piece {
    Character(char),
    Group(String),
}

fn pieces(text: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match character {
            HORIZONTAL_IN_VERTICAL_START => {
                let group: String = characters
                    .by_ref()
                    .take_while(|&character| character != HORIZONTAL_IN_VERTICAL_END)
                    .collect();
                if !group.is_empty() {
                    pieces.push(Piece::Group(group));
                }
            }
            HORIZONTAL_IN_VERTICAL_END => {}
            _ => pieces.push(Piece::Character(character)),
        }
    }
    pieces
}

fn has_group(runs: &[TextRun]) -> bool {
    runs.iter()
        .any(|run| run.text.contains(HORIZONTAL_IN_VERTICAL_START))
}

/// Splits one line of `eaVert` text, which is turned a quarter to run top to
/// bottom, so that each upright character is a node of its own turned back
/// about its own centre. Latin letters and digits stay turned with the line,
/// as PowerPoint draws them.
pub(crate) fn stand_east_asian_characters_upright(line: Node) -> Vec<Node> {
    split_line(line, true, |_| ABOVE_BASELINE)
}

/// The same for a line of a shape, with the characters where PowerPoint has
/// them across the line.
pub(crate) fn stand_upright_in_shape(line: Node) -> Vec<Node> {
    split_line(line, true, |run| {
        let name = run.font_family.split(',').next().unwrap_or_default();
        match plain_name(name).as_str() {
            "meiryo" | "メイリオ" => (0.0, 0.567),
            _ => (0.36, ABOVE_BASELINE.1),
        }
    })
}

/// Takes the marks of horizontal-in-vertical runs out of a line that is
/// not split, turning each such run a quarter back on its own as Word turns
/// it in horizontal text.
pub(crate) fn settle_horizontal_in_vertical(line: Node) -> Vec<Node> {
    match &line {
        Node::Text { runs, .. } if has_group(runs) => split_line(line, false, |_| ABOVE_BASELINE),
        _ => vec![line],
    }
}

/// How far the middle of an upright character is above the baseline of its
/// line, and above its own, as shares of the font size.
const ABOVE_BASELINE: (f64, f64) = (0.38, 0.38);

/// The room that each piece of a run takes along the line: up to the next
/// character where the layout gave every character its place.
fn advances(run: &TextRun, pieces: Vec<Piece>) -> Vec<(Piece, f64)> {
    let count = run.text.chars().count();
    let placed = run.glyph_x_offsets.len() == count
        && pieces.len() == count
        && pieces
            .iter()
            .all(|piece| matches!(piece, Piece::Character(_)));
    let metrics = FontMetrics::of(&run.font_family).bold(run.bold);
    pieces
        .into_iter()
        .enumerate()
        .map(|(index, piece)| {
            let natural = match &piece {
                // Brackets and letters lie on their side, as wide as they are.
                Piece::Character(character) if !stands_upright_in_vertical_text(*character) => {
                    run.font_size * metrics.advance(*character)
                }
                Piece::Character(character) => run.font_size * text_advance_factor(*character),
                Piece::Group(_) => run.font_size,
            };
            let placed = placed
                .then(|| Some(run.glyph_x_offsets.get(index + 1)? - run.glyph_x_offsets[index]))
                .flatten()
                .filter(|advance| *advance > 0.0);
            (piece, placed.unwrap_or(natural))
        })
        .collect()
}

/// Splits a line into nodes so that each piece that stands upright against
/// the line is turned back a quarter about its own centre: kana, kanji and
/// full-width forms when `stand_east_asian` is set, and every run set
/// horizontally in vertical text (縦中横), which takes one em of the line.
fn split_line(
    line: Node,
    stand_east_asian: bool,
    above_baseline: fn(&TextRun) -> (f64, f64),
) -> Vec<Node> {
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
    } = line
    else {
        return vec![line];
    };
    let upright = |piece: &Piece| match piece {
        Piece::Character(character) => {
            stand_east_asian && stands_upright_in_vertical_text(*character)
        }
        Piece::Group(_) => true,
    };
    let split: Vec<(&TextRun, Vec<(Piece, f64)>)> = runs
        .iter()
        .map(|run| (run, advances(run, pieces(&run.text))))
        .collect();
    if !split
        .iter()
        .any(|(_, pieces)| pieces.iter().any(|(piece, _)| upright(piece)))
    {
        return vec![Node::Text {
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
        }];
    }
    let width = split
        .iter()
        .flat_map(|(_, pieces)| pieces.iter().map(|(_, advance)| advance))
        .sum::<f64>();
    let mut cursor = match anchor {
        TextAnchor::Start => x,
        TextAnchor::Middle => x - width / 2.0,
        TextAnchor::End => x - width,
    };
    let mut nodes = Vec::new();
    let mut pending = Vec::<TextRun>::new();
    let mut pending_x = cursor;
    let flush = |nodes: &mut Vec<Node>, pending: &mut Vec<TextRun>, start_x: f64| {
        if pending.is_empty() {
            return;
        }
        nodes.push(Node::Text {
            id: format!("{id}-{}", nodes.len() + 1),
            x: start_x,
            y,
            runs: std::mem::take(pending),
            anchor: TextAnchor::Start,
            transform,
            opacity,
            stroke: stroke.clone(),
            clip_id: clip_id.clone(),
            meta: meta.clone(),
        });
    };
    for (run, pieces) in &split {
        for (piece, width) in pieces {
            let width = *width;
            if upright(piece) {
                flush(&mut nodes, &mut pending, pending_x);
                // The middle of the piece's em box: its advance across, and
                // somewhat above the baseline. A full stop or comma sits
                // in the top right of its square in vertical text rather
                // than the bottom left; along the turned line that is back
                // and up by 0.6 em.
                let shift = if matches!(piece, Piece::Character('。' | '、' | '，' | '．')) {
                    run.font_size * 0.6
                } else {
                    0.0
                };
                let center_x = cursor + width / 2.0 - shift;
                let (from_line, own) = above_baseline(run);
                let center_y = y - run.baseline_shift - run.font_size * from_line - shift;
                // Word does not press a wide run into its em (it ignores
                // `vertCompress`); the run reaches across the column.
                let text = match piece {
                    Piece::Character(character) => character.to_string(),
                    Piece::Group(text) => text.clone(),
                };
                nodes.push(Node::Text {
                    id: format!("{id}-{}", nodes.len() + 1),
                    x: center_x,
                    y: center_y + run.font_size * own,
                    runs: vec![TextRun {
                        text,
                        glyph_x_offsets: Vec::new(),
                        target_advance: None,
                        baseline_shift: 0.0,
                        ..(*run).clone()
                    }],
                    anchor: TextAnchor::Middle,
                    transform: compose(transform, quarter_turn_back(center_x, center_y)),
                    opacity,
                    stroke: stroke.clone(),
                    clip_id: clip_id.clone(),
                    meta: meta.clone(),
                });
                cursor += width;
                pending_x = cursor;
                continue;
            }
            let Piece::Character(character) = piece else {
                continue;
            };
            match pending.last_mut() {
                Some(last)
                    if last.font_size == run.font_size
                        && last.fill == run.fill
                        && last.font_family == run.font_family
                        && last.bold == run.bold
                        && last.italic == run.italic =>
                {
                    last.text.push(*character);
                    // Hold the turned letters to the room the layout gave
                    // them, so the next upright character does not overlap.
                    *last.target_advance.get_or_insert(0.0) += width;
                }
                _ => pending.push(TextRun {
                    text: character.to_string(),
                    glyph_x_offsets: Vec::new(),
                    target_advance: Some(width),
                    ..(*run).clone()
                }),
            }
            cursor += width;
        }
    }
    flush(&mut nodes, &mut pending, pending_x);
    nodes
}

/// Carries `node` through `matrix`, the turn that sets a block of text on its
/// side, and with `stand_upright` stands its kana and kanji back up one by
/// one, as vertical East Asian text draws them.
pub(crate) fn turn_node(mut node: Node, matrix: Matrix, stand_upright: bool) -> Vec<Node> {
    // The clips of what is in a group are turned by themselves, and the
    // group's transform would turn them once more.
    if let Node::Group {
        nodes, transform, ..
    } = &mut node
        && *transform == crate::ir::IDENTITY
        && !nodes.is_empty()
    {
        *nodes = std::mem::take(nodes)
            .into_iter()
            .flat_map(|node| turn_node(node, matrix, stand_upright))
            .collect();
        return vec![node];
    }
    let (Node::Path { transform, .. }
    | Node::Text { transform, .. }
    | Node::Image { transform, .. }
    | Node::Group { transform, .. }) = &mut node;
    *transform = compose(matrix, *transform);
    if stand_upright && matches!(node, Node::Text { .. }) {
        stand_east_asian_characters_upright(node)
    } else {
        vec![node]
    }
}
