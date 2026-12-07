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
}

/// Splits `text` at line breaks, following the marks. A paragraph keeps
/// the Paragraph row of the last `pp` before it, and a character the
/// Character row of the last `cp` before it.
pub(super) fn paragraphs(text: &str, marks: &[(usize, TextMark)]) -> Vec<Paragraph> {
    let mut paragraphs = Vec::new();
    let mut current = Paragraph {
        row: 0,
        characters: Vec::new(),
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

/// A wrapped line: runs of text with the Character row of each, the
/// Paragraph row of its paragraph and its largest font size in inches.
#[derive(Debug, PartialEq)]
pub(super) struct Line {
    pub runs: Vec<(String, u32)>,
    pub paragraph: u32,
    pub size: f64,
}

/// Wraps paragraphs at spaces into lines no wider than `max_width` inches,
/// breaking a word that is wider than a line between characters. `size`
/// gives the font size of a Character row. Empty paragraphs become empty
/// lines, except before the first line.
pub(super) fn wrap(
    paragraphs: &[Paragraph],
    max_width: f64,
    size: &dyn Fn(u32) -> f64,
) -> Vec<Line> {
    let max_width = if max_width.is_finite() {
        max_width.clamp(0.05, 100_000.0)
    } else {
        1.0
    };
    let advance = |(character, row): (char, u32)| text_advance_factor(character) * size(row);
    let mut lines = Vec::new();
    for paragraph in paragraphs {
        let finish = |characters: &mut Vec<(char, u32)>, lines: &mut Vec<Line>| {
            let characters = std::mem::take(characters);
            lines.push(line_from(&characters, paragraph.row, size));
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
                });
            }
            continue;
        }
        let mut line: Vec<(char, u32)> = Vec::new();
        let mut width = 0.0;
        let characters = &paragraph.characters;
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
            let word_width: f64 = word.iter().copied().map(advance).sum();
            let space_width = if line.is_empty() { 0.0 } else { advance(space) };
            if !line.is_empty() && width + space_width + word_width > max_width {
                finish(&mut line, &mut lines);
                width = 0.0;
            }
            if word_width <= max_width {
                if !line.is_empty() {
                    line.push(space);
                    width += advance(space);
                }
                line.extend_from_slice(word);
                width += word_width;
                continue;
            }
            for &character in word {
                let character_width = advance(character);
                if !line.is_empty() && width + character_width > max_width {
                    finish(&mut line, &mut lines);
                    width = 0.0;
                }
                line.push(character);
                width += character_width;
            }
        }
        if !line.is_empty() {
            finish(&mut line, &mut lines);
        }
    }
    lines
}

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
    }
}

/// Baselines of `lines` in a text block whose content starts at `top` and
/// stacks downward (y points up), each line 1.2 times its font size high.
/// `ascent` places a line's baseline below its top, as a share of its size.
pub(super) fn baselines(lines: &[Line], top: f64, ascent: f64) -> Vec<f64> {
    let mut y = top;
    lines
        .iter()
        .map(|line| {
            let baseline = y - ascent * line.size;
            y -= line.size * 1.2;
            baseline
        })
        .collect()
}

/// The height of `lines` stacked, each 1.2 times its font size.
pub(super) fn block_height(lines: &[Line]) -> f64 {
    lines.iter().map(|line| line.size * 1.2).sum()
}

#[cfg(test)]
mod tests {
    use super::{Paragraph, TextMark, baselines, paragraphs, wrap};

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
        let lines = wrap(&split, 100.0, &|row| if row == 1 { 0.25 } else { 0.125 });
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
        }];
        let lines = wrap(&split, 0.3, &|_| 0.1);
        assert!(lines.len() > 1);
        let joined: String = lines
            .iter()
            .flat_map(|line| line.runs.iter().map(|(text, _)| text.as_str()))
            .collect();
        assert_eq!(joined, "abcdefghij");
    }
}
