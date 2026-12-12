//! Vertical text shared by the Office readers: which characters stand
//! upright in a line set top to bottom, and the split of a turned line into
//! those upright characters and the turned runs between them. PowerPoint's
//! `eaVert` and Word's `tbRl` text direction both draw text this way.

use crate::ir::{Matrix, Node, TextAnchor, TextRun, compose};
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

/// Splits one line of `eaVert` text, which is turned a quarter to run top to
/// bottom, so that each upright character is a node of its own turned back
/// about its own centre. Latin letters and digits stay turned with the line,
/// as PowerPoint draws them.
pub(crate) fn stand_east_asian_characters_upright(line: Node) -> Vec<Node> {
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
    let advance = |run: &TextRun, character: char| run.font_size * text_advance_factor(character);
    if !runs
        .iter()
        .any(|run| run.text.chars().any(stands_upright_in_vertical_text))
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
    let width = runs
        .iter()
        .flat_map(|run| {
            run.text
                .chars()
                .map(move |character| advance(run, character))
        })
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
    for run in &runs {
        for character in run.text.chars() {
            let width = advance(run, character);
            if stands_upright_in_vertical_text(character) {
                flush(&mut nodes, &mut pending, pending_x);
                // The middle of the character's em box: its advance across,
                // and about 0.38 em above the baseline. A full stop or comma
                // sits in the top right of its square in vertical text rather
                // than the bottom left; along the turned line that is back
                // and up by 0.6 em.
                let shift = if matches!(character, '。' | '、' | '，' | '．') {
                    run.font_size * 0.6
                } else {
                    0.0
                };
                let center_x = cursor + width / 2.0 - shift;
                let center_y = y - run.font_size * 0.38 - shift;
                nodes.push(Node::Text {
                    id: format!("{id}-{}", nodes.len() + 1),
                    x: center_x,
                    y: y - shift,
                    runs: vec![TextRun {
                        text: character.to_string(),
                        glyph_x_offsets: Vec::new(),
                        target_advance: None,
                        ..run.clone()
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
            match pending.last_mut() {
                Some(last)
                    if last.font_size == run.font_size
                        && last.fill == run.fill
                        && last.font_family == run.font_family
                        && last.bold == run.bold
                        && last.italic == run.italic =>
                {
                    last.text.push(character);
                    // Hold the turned letters to the room the layout gave
                    // them, so the next upright character does not overlap.
                    *last.target_advance.get_or_insert(0.0) += width;
                }
                _ => pending.push(TextRun {
                    text: character.to_string(),
                    glyph_x_offsets: Vec::new(),
                    target_advance: Some(width),
                    ..run.clone()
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
