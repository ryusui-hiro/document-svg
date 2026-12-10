//! The text of a Visio shape, split into runs by its Character rows and into
//! paragraphs by its Paragraph rows, then wrapped into lines.
//!
//! Visio keeps one plain string per shape and marks where formats change:
//! `<cp IX="1"/>` switches to Character row 1 until the next `cp`, and
//! `<pp IX="1"/>` gives the paragraph it starts Paragraph row 1. Cells of
//! row 0 are stored under their own names, cells of other rows under a
//! prefix (`1.Color`, `Para.1.HorzAlign`), so masters and styles supply them
//! row by row like any other cell.

use crate::ooxml::text_advance_factor;

/// Prefix of the cells of Paragraph rows other than row 0.
pub(super) const PARAGRAPH_PREFIX: &str = "Para.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextMark {
    Character(u32),
    Paragraph(u32),
}

/// The key prefix for the cells of row `ix`: none for row 0.
pub(super) fn row_prefix(ix: Option<String>, base: &str) -> String {
    match ix.and_then(|ix| ix.trim().parse::<u32>().ok()) {
        None | Some(0) => String::new(),
        Some(ix) => format!("{base}{ix}."),
    }
}

/// One paragraph: its Paragraph row and its characters with their
/// Character rows.
pub(super) struct Paragraph {
    pub row: u32,
    pub characters: Vec<(char, u32)>,
    /// The paragraph's bullet, if its Paragraph row sets one.
    pub bullet: Option<String>,
}

/// Splits `text` at line breaks, following the marks. A paragraph keeps
/// the Paragraph row of the last `pp` before it, and a character the
/// Character row of the last `cp` before it.
pub(super) fn paragraphs(text: &str, marks: &[(usize, TextMark)]) -> Vec<Paragraph> {
    let mut paragraphs = Vec::new();
    let mut current = Paragraph {
        row: 0,
        characters: Vec::new(),
        bullet: None,
    };
    let mut character_row = 0;
    let mut next_mark = 0;
    for (offset, character) in text.char_indices() {
        while let Some(&(at, mark)) = marks.get(next_mark) {
            if at > offset {
                break;
            }
            match mark {
                TextMark::Character(row) => character_row = row,
                TextMark::Paragraph(row) => current.row = row,
            }
            next_mark += 1;
        }
        if matches!(character, '\n' | '\u{2028}' | '\u{2029}') {
            let row = current.row;
            paragraphs.push(std::mem::replace(
                &mut current,
                Paragraph {
                    row,
                    characters: Vec::new(),
                    bullet: None,
                },
            ));
            continue;
        }
        if character == '\r' {
            continue;
        }
        current.characters.push((character, character_row));
    }
    paragraphs.push(current);
    paragraphs
}

/// The layout of a Paragraph row, in the units text is laid out in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct ParagraphFormat {
    /// `IndFirst`: added to `left` on a paragraph's first line; negative
    /// for a hanging indent.
    pub first: f64,
    /// `IndLeft` and `IndRight`.
    pub left: f64,
    pub right: f64,
    /// `SpLine`: negative is a multiple of the font size (-1.5 is 150%),
    /// positive a fixed distance, 0 single spacing (120%).
    pub line: f64,
    /// `SpBefore` and `SpAfter`.
    pub before: f64,
    pub after: f64,
}

/// A wrapped line: runs of text with the Character row of each, the
/// Paragraph row of its paragraph and its largest font size in inches.
#[derive(Debug, PartialEq)]
pub(super) struct Line {
    pub runs: Vec<(String, u32)>,
    pub paragraph: u32,
    pub size: f64,
    /// Indents of this line from the left and right of the text block.
    pub left: f64,
    pub right: f64,
    /// Space above the line, the distance to the next line, and space
    /// below it: paragraph spacing on a paragraph's first and last lines.
    pub before: f64,
    pub advance: f64,
    pub after: f64,
    /// A bullet hanging in the first-line indent, apart from the text: its
    /// text, Character row and indent from the left of the text block.
    pub bullet: Option<(String, u32, f64)>,
}

/// Wraps paragraphs at spaces into lines no wider than `max_width` inches
/// less their indents, breaking a word that is wider than a line between
/// characters. `size` gives the font size of a Character row and `format`
/// the layout of a Paragraph row. Empty paragraphs become empty lines,
/// except before the first line.
pub(super) fn wrap(
    paragraphs: &[Paragraph],
    max_width: f64,
    size: &dyn Fn(u32) -> f64,
    format: &dyn Fn(u32) -> ParagraphFormat,
) -> Vec<Line> {
    let max_width = if max_width.is_finite() {
        max_width.clamp(0.05, 100_000.0)
    } else {
        1.0
    };
    let advance = |(character, row): (char, u32)| text_advance_factor(character) * size(row);
    let mut lines = Vec::new();
    for paragraph in paragraphs {
        let layout = format(paragraph.row);
        let first_line = lines.len();
        let has_text = paragraph
            .characters
            .iter()
            .any(|(character, _)| !character.is_whitespace());
        // A bullet hangs in a negative first-line indent when it fits there,
        // with the text at the left indent as in Visio; otherwise it starts
        // the text.
        let row = paragraph.characters.first().map_or(0, |(_, row)| *row);
        let mut bulleted = Vec::new();
        let mut hanging = None;
        if let Some(bullet) = paragraph.bullet.as_ref().filter(|_| has_text) {
            let mark: Vec<(char, u32)> = bullet.chars().chain([' ']).map(|c| (c, row)).collect();
            let width: f64 = mark.iter().copied().map(advance).sum();
            if layout.first < 0.0 && width <= -layout.first + 1e-9 {
                hanging = Some((bullet.clone(), row, layout.left + layout.first));
            } else {
                bulleted = mark;
                bulleted.extend_from_slice(&paragraph.characters);
            }
        }
        let characters_of = if bulleted.is_empty() {
            &paragraph.characters
        } else {
            &bulleted
        };
        let indent = |first: bool| {
            layout.left
                + if first && hanging.is_none() {
                    layout.first
                } else {
                    0.0
                }
        };
        let room = |first: bool| (max_width - indent(first) - layout.right).max(0.05);
        let finish = |characters: &mut Vec<(char, u32)>, lines: &mut Vec<Line>| {
            let characters = std::mem::take(characters);
            let first = lines.len() == first_line;
            let mut line = line_from(&characters, paragraph.row, size);
            line.left = indent(first);
            line.right = layout.right;
            if first {
                line.bullet = hanging.clone();
            }
            lines.push(line);
        };
        if paragraph
            .characters
            .iter()
            .all(|(character, _)| character.is_whitespace())
        {
            if !lines.is_empty() {
                let row = paragraph.characters.first().map_or(0, |(_, row)| *row);
                lines.push(Line {
                    runs: Vec::new(),
                    paragraph: paragraph.row,
                    size: size(row),
                    left: 0.0,
                    right: 0.0,
                    before: 0.0,
                    advance: 0.0,
                    after: 0.0,
                    bullet: None,
                });
                space(&mut lines[first_line..], layout);
            }
            continue;
        }
        let mut line: Vec<(char, u32)> = Vec::new();
        let mut width = 0.0;
        let characters = characters_of;
        let mut start = 0;
        while start < characters.len() {
            if characters[start].0.is_whitespace() {
                start += 1;
                continue;
            }
            let end = characters[start..]
                .iter()
                .position(|(character, _)| character.is_whitespace())
                .map_or(characters.len(), |length| start + length);
            let word = &characters[start..end];
            // The space before a word keeps the format of the space in the
            // text, so a run that ends in a space ends there.
            let space = (' ', characters[start.saturating_sub(1)].1);
            start = end;
            // Japanese and Chinese have no spaces: a line may also break
            // between their characters, as the line-breaking rules allow.
            for (index, chunk) in chunks(word).into_iter().enumerate() {
                let gap = (index == 0 && !line.is_empty()).then_some(space);
                let chunk_width: f64 = chunk.iter().copied().map(advance).sum();
                let gap_width = gap.map_or(0.0, advance);
                let max_width = room(lines.len() == first_line);
                if !line.is_empty() && width + gap_width + chunk_width > max_width {
                    finish(&mut line, &mut lines);
                    width = 0.0;
                }
                if let Some(gap) = gap
                    && !line.is_empty()
                {
                    line.push(gap);
                    width += advance(gap);
                }
                let max_width = room(lines.len() == first_line);
                if chunk_width <= max_width {
                    line.extend_from_slice(chunk);
                    width += chunk_width;
                    continue;
                }
                for &character in chunk {
                    let character_width = advance(character);
                    let max_width = room(lines.len() == first_line);
                    if !line.is_empty() && width + character_width > max_width {
                        finish(&mut line, &mut lines);
                        width = 0.0;
                    }
                    line.push(character);
                    width += character_width;
                }
            }
        }
        if !line.is_empty() {
            finish(&mut line, &mut lines);
        }
        space(&mut lines[first_line..], layout);
    }
    lines
}

/// Sets the line and paragraph spacing of one paragraph's lines.
fn space(lines: &mut [Line], layout: ParagraphFormat) {
    let count = lines.len();
    for (index, line) in lines.iter_mut().enumerate() {
        line.advance = if layout.line < 0.0 {
            -layout.line * line.size
        } else if layout.line > 0.0 {
            layout.line
        } else {
            line.size * 1.2
        };
        line.before = if index == 0 { layout.before } else { 0.0 };
        line.after = if index + 1 == count {
            layout.after
        } else {
            0.0
        };
    }
}

/// Splits a word at the places a line may break inside it: before and
/// after CJK characters, except before closing punctuation, small kana and
/// the long vowel mark, and after opening brackets, which keep to their
/// neighbours (kinsoku). A word with no CJK characters stays whole.
fn chunks(word: &[(char, u32)]) -> Vec<&[(char, u32)]> {
    let mut chunks = Vec::new();
    let mut from = 0;
    for index in 1..word.len() {
        let (before, after) = (word[index - 1].0, word[index].0);
        if (breaks_around(before) || breaks_around(after))
            && !NO_LINE_START.contains(after)
            && !NO_LINE_END.contains(before)
        {
            chunks.push(&word[from..index]);
            from = index;
        }
    }
    chunks.push(&word[from..]);
    chunks
}

/// Characters a line may break before or after: kana, CJK ideographs,
/// CJK punctuation and full-width forms.
fn breaks_around(character: char) -> bool {
    matches!(character as u32,
        0x2E80..=0x303F
        | 0x3040..=0x30FF
        | 0x31F0..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFFEF
        | 0x20000..=0x3FFFF)
}

/// Characters that do not start a line, and that do not end one.
const NO_LINE_START: &str = "、。，．・：；？！ー）」』】〕〉》｝〙〗ゝゞヽヾ々ぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶ〜～…‥)]},.!?:;%";
const NO_LINE_END: &str = "（「『【〔〈《｛〘〖([{";

fn line_from(characters: &[(char, u32)], paragraph: u32, size: &dyn Fn(u32) -> f64) -> Line {
    let mut runs: Vec<(String, u32)> = Vec::new();
    let mut largest: f64 = 0.0;
    for &(character, row) in characters {
        largest = largest.max(size(row));
        match runs.last_mut() {
            Some((text, last)) if *last == row => text.push(character),
            _ => runs.push((character.to_string(), row)),
        }
    }
    Line {
        runs,
        paragraph,
        size: if largest > 0.0 { largest } else { size(0) },
        left: 0.0,
        right: 0.0,
        before: 0.0,
        advance: 0.0,
        after: 0.0,
        bullet: None,
    }
}

/// Baselines of `lines` in a text block whose content starts at `top` and
/// stacks downward (y points up), each line its spacing high.
/// `ascent` places a line's baseline below its top, as a share of its size.
pub(super) fn baselines(lines: &[Line], top: f64, ascent: f64) -> Vec<f64> {
    let mut y = top;
    lines
        .iter()
        .map(|line| {
            y -= line.before;
            let baseline = y - ascent * line.size;
            y -= line.advance + line.after;
            baseline
        })
        .collect()
}

/// The height of `lines` stacked with their spacing.
pub(super) fn block_height(lines: &[Line]) -> f64 {
    lines
        .iter()
        .map(|line| line.before + line.advance + line.after)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::{Paragraph, ParagraphFormat, TextMark, baselines, paragraphs, wrap};

    fn single(_: u32) -> ParagraphFormat {
        ParagraphFormat::default()
    }

    #[test]
    fn marks_split_runs_and_paragraphs() {
        let text = "Bold and plain\nSecond";
        let marks = [
            (0, TextMark::Character(1)),
            (4, TextMark::Character(0)),
            (15, TextMark::Paragraph(2)),
        ];
        let split = paragraphs(text, &marks);
        assert_eq!(split.len(), 2);
        assert_eq!(split[0].row, 0);
        assert_eq!(split[1].row, 2);
        assert_eq!(split[0].characters[0], ('B', 1));
        assert_eq!(split[0].characters[4], (' ', 0));
        let lines = wrap(
            &split,
            100.0,
            &|row| if row == 1 { 0.25 } else { 0.125 },
            &single,
        );
        assert_eq!(
            lines[0].runs,
            [("Bold".to_owned(), 1), (" and plain".to_owned(), 0)]
        );
        assert_eq!(lines[0].size, 0.25);
        assert_eq!(lines[1].paragraph, 2);
        let ys = baselines(&lines, 1.0, 0.85);
        assert!((ys[0] - (1.0 - 0.85 * 0.25)).abs() < 1e-12);
        assert!((ys[1] - (1.0 - 0.3 - 0.85 * 0.125)).abs() < 1e-12);
    }

    #[test]
    fn long_words_break_between_characters() {
        let split = vec![Paragraph {
            row: 0,
            characters: "abcdefghij"
                .chars()
                .map(|character| (character, 0))
                .collect(),
            bullet: None,
        }];
        let lines = wrap(&split, 0.3, &|_| 0.1, &single);
        assert!(lines.len() > 1);
        let joined: String = lines
            .iter()
            .flat_map(|line| line.runs.iter().map(|(text, _)| text.as_str()))
            .collect();
        assert_eq!(joined, "abcdefghij");
    }

    #[test]
    fn indents_narrow_lines_and_spacing_stacks_paragraphs() {
        let split = paragraphs("aaa aaa aaa aaa\nb", &[(16, TextMark::Paragraph(1))]);
        let format = |row: u32| {
            if row == 0 {
                ParagraphFormat {
                    first: -0.1,
                    left: 0.3,
                    right: 0.2,
                    line: -2.0,
                    before: 0.05,
                    after: 0.25,
                }
            } else {
                ParagraphFormat {
                    line: 0.4,
                    ..ParagraphFormat::default()
                }
            }
        };
        // Each "aaa" is about 0.17 wide at size 0.1: two fit in 1.0 less
        // the indents only on the first line, where IndFirst gives room back.
        let lines = wrap(&split, 1.0, &|_| 0.1, &format);
        assert!(lines.len() >= 3, "{lines:?}");
        assert!((lines[0].left - 0.2).abs() < 1e-12);
        assert!((lines[1].left - 0.3).abs() < 1e-12);
        assert_eq!(lines[0].right, 0.2);
        assert!((lines[0].advance - 0.2).abs() < 1e-12);
        let last = lines.len() - 1;
        assert_eq!(lines[last].advance, 0.4);
        assert_eq!(lines[0].before, 0.05);
        assert_eq!(lines[1].before, 0.0);
        assert_eq!(lines[last - 1].after, 0.25);
        let ys = baselines(&lines, 0.0, 1.0);
        assert!((ys[0] + 0.05 + 0.1).abs() < 1e-12);
        assert!((ys[1] - ys[0] + 0.2).abs() < 1e-12);
        let gap = ys[last - 1] - ys[last];
        assert!((gap - (0.2 + 0.25 + 0.1 - 0.1)).abs() < 1e-12, "{gap}");

        // A bullet that fits in a hanging indent stands apart; one that
        // does not starts the text.
        let mut split = paragraphs("item", &[]);
        split[0].bullet = Some("\u{2022}".into());
        let hanging = |_: u32| ParagraphFormat {
            first: -0.25,
            left: 0.25,
            ..ParagraphFormat::default()
        };
        let lines = wrap(&split, 2.0, &|_| 0.1, &hanging);
        assert_eq!(lines[0].bullet, Some(("\u{2022}".into(), 0, 0.0)));
        assert_eq!(lines[0].left, 0.25);
        assert_eq!(lines[0].runs, [("item".to_owned(), 0)]);
        let lines = wrap(&split, 2.0, &|_| 0.1, &single);
        assert_eq!(lines[0].bullet, None);
        assert_eq!(lines[0].runs, [("\u{2022} item".to_owned(), 0)]);
    }

    #[test]
    fn japanese_breaks_between_characters_but_keeps_numbers_and_closing_marks() {
        let joined = |lines: &[super::Line]| {
            lines
                .iter()
                .map(|line| {
                    line.runs
                        .iter()
                        .map(|(text, _)| text.as_str())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        };
        // Each character is 0.1 wide at size 0.1 or so; five fit on a line.
        let split = paragraphs("これは2026年版です。", &[]);
        let lines = joined(&wrap(&split, 0.52, &|_| 0.1, &single));
        assert!(
            lines.iter().all(|line| !line.starts_with('。')),
            "{lines:?}"
        );
        assert!(lines.iter().any(|line| line.contains("2026")), "{lines:?}");
        assert_eq!(lines.concat(), "これは2026年版です。");
        let split = paragraphs("「かっこ」とちょっと", &[]);
        let lines = joined(&wrap(&split, 0.32, &|_| 0.1, &single));
        assert!(
            lines.iter().all(|line| !line.ends_with('「')
                && !line.starts_with('」')
                && !line.starts_with('ょ')),
            "{lines:?}"
        );
    }
}
