//! Telling a strike from other lines: the rule that `docsvg prompt` and the
//! element index share for text struck through by a separate thin line, as
//! a PDF draws a strike apart from its glyphs.

use super::geometry::Point2D;

/// A thin horizontal stroke on the page: its baseline `y`, its ends and how
/// thick it is, in page units.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stroke {
    pub(crate) y: f64,
    pub(crate) start: f64,
    pub(crate) end: f64,
    pub(crate) thickness: f64,
}

/// A line of level text as a strike is judged against it: its baseline,
/// where it starts and ends, and its font size, in page units.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StrikeTarget {
    pub(crate) baseline: f64,
    pub(crate) start: f64,
    pub(crate) end: f64,
    pub(crate) size: f64,
}

/// The targets that `stroke` strikes through: a thin stroke (at most a
/// quarter of the font size thick) between 0.1 and 0.5 em above their
/// baseline, as strikes are drawn, and so not an underline or the rule
/// between two rows. The stroke may run through several targets, such as
/// the cells of a struck row, but neither end may reach more than one em
/// past the targets it crosses, so a rule across the page strikes nothing.
/// `docsvg prompt` and the element index judge strikes by this one rule.
pub(crate) fn struck_targets(stroke: &Stroke, targets: &[StrikeTarget]) -> Vec<usize> {
    let crossed: Vec<usize> = targets
        .iter()
        .enumerate()
        .filter(|(_, target)| {
            let size = target.size;
            size > 0.0
                && stroke.thickness <= size * 0.25
                && stroke.y >= target.baseline - size * 0.5
                && stroke.y <= target.baseline - size * 0.1
                && stroke.start < target.end
                && stroke.end > target.start
        })
        .map(|(index, _)| index)
        .collect();
    let Some(size) = crossed
        .iter()
        .map(|&index| targets[index].size)
        .reduce(f64::max)
    else {
        return Vec::new();
    };
    let left = crossed
        .iter()
        .map(|&index| targets[index].start)
        .fold(f64::INFINITY, f64::min);
    let right = crossed
        .iter()
        .map(|&index| targets[index].end)
        .fold(f64::NEG_INFINITY, f64::max);
    if stroke.start < left - size || stroke.end > right + size {
        return Vec::new();
    }
    crossed
}

/// Which characters of a struck target the stroke covers: those whose
/// middle lies on it, leaving out white space, with a space between two
/// struck characters struck too so a struck phrase stays one run.
/// `char_x` holds where each character starts; `end` is where the last
/// one ends.
pub(crate) fn struck_chars(
    stroke: &Stroke,
    characters: &[char],
    char_x: &[f64],
    end: f64,
    struck: &mut [bool],
) {
    for (position, character) in characters.iter().enumerate() {
        let start = char_x.get(position).copied().unwrap_or(f64::NAN);
        let finish = char_x.get(position + 1).copied().unwrap_or(end);
        let middle = (start + finish) / 2.0;
        if !character.is_whitespace()
            && middle >= stroke.start
            && middle <= stroke.end
            && let Some(flag) = struck.get_mut(position)
        {
            *flag = true;
        }
    }
    for (position, pair) in characters.windows(3).enumerate() {
        if pair[1].is_whitespace()
            && struck.get(position) == Some(&true)
            && struck.get(position + 2) == Some(&true)
            && let Some(flag) = struck.get_mut(position + 1)
        {
            *flag = true;
        }
    }
}

/// The straight segments of a path made only of moves and lines; a path
/// with a curve or an arc gives none, as it is not a strike.
pub(crate) fn straight_segments(d: &str) -> Vec<(Point2D, Point2D)> {
    let mut tokens: Vec<String> = Vec::new();
    let mut number = String::new();
    for character in d.chars() {
        let starts_number = character == '-' && !number.is_empty() && !number.ends_with(['e', 'E']);
        if character.is_ascii_alphabetic() && character != 'e' && character != 'E' {
            if !number.is_empty() {
                tokens.push(std::mem::take(&mut number));
            }
            tokens.push(character.to_string());
        } else if character.is_ascii_digit() || matches!(character, '.' | '-' | 'e' | 'E' | '+') {
            if starts_number || (character == '.' && number.contains('.')) {
                tokens.push(std::mem::take(&mut number));
            }
            number.push(character);
        } else if !number.is_empty() {
            tokens.push(std::mem::take(&mut number));
        }
    }
    if !number.is_empty() {
        tokens.push(number);
    }
    let mut segments = Vec::new();
    let mut current = Point2D::new(0.0, 0.0);
    let mut start = current;
    let mut command = 'M';
    let mut index = 0;
    let next = |index: &mut usize| -> Option<f64> {
        let value = tokens.get(*index)?.parse().ok()?;
        *index += 1;
        Some(value)
    };
    while index < tokens.len() {
        if let Some(letter) = tokens[index]
            .chars()
            .next()
            .filter(char::is_ascii_alphabetic)
        {
            command = letter;
            index += 1;
            if matches!(command, 'Z' | 'z') {
                if current.x != start.x || current.y != start.y {
                    segments.push((current, start));
                }
                current = start;
                continue;
            }
        }
        let point = match command {
            'M' | 'L' => Point2D::new(
                next(&mut index).unwrap_or(f64::NAN),
                next(&mut index).unwrap_or(f64::NAN),
            ),
            'm' | 'l' => Point2D::new(
                current.x + next(&mut index).unwrap_or(f64::NAN),
                current.y + next(&mut index).unwrap_or(f64::NAN),
            ),
            'H' => Point2D::new(next(&mut index).unwrap_or(f64::NAN), current.y),
            'h' => Point2D::new(current.x + next(&mut index).unwrap_or(f64::NAN), current.y),
            'V' => Point2D::new(current.x, next(&mut index).unwrap_or(f64::NAN)),
            'v' => Point2D::new(current.x, current.y + next(&mut index).unwrap_or(f64::NAN)),
            _ => return Vec::new(),
        };
        if point.x.is_nan() || point.y.is_nan() {
            return Vec::new();
        }
        if matches!(command, 'M' | 'm') {
            start = point;
            // Coordinates after a move are lines.
            command = if command == 'M' { 'L' } else { 'l' };
        } else {
            segments.push((current, point));
        }
        current = point;
    }
    segments
}
