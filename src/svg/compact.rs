//! Shortest spellings for the values the SVG writer emits.
//!
//! Everything here changes how a value is written, never what it means:
//! numbers are rounded to the precision the caller asked for and no further,
//! and path data keeps every segment, in order, with the same command kind
//! (a line parallel to an axis becomes `H` or `V`, which is still a line). Bigger rewrites that change the document's
//! structure (shared definitions, classes) do not belong here.

use crate::ir::Matrix;

const POW10: [f64; 13] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12,
];

/// Below this a scaled value still converts to `i64` exactly.
const EXACT_INTEGER_LIMIT: f64 = 9.0e15;

/// `value` rounded to `precision` decimals, as an integer count of
/// `10^-precision` steps, or `None` when that count is too large to be exact.
#[inline]
fn scaled(value: f64, precision: usize) -> Option<i64> {
    let scaled = (value * POW10[precision]).round();
    (scaled.abs() < EXACT_INTEGER_LIMIT).then_some(scaled as i64)
}

/// Write `value` with at most `precision` decimals and no trailing zeroes.
///
/// `compact` leaves out the zero before the decimal point (`.5`, `-.25`),
/// which every SVG number grammar allows. Non-finite values are written as
/// `0`, as the writer always has.
pub(crate) fn push_number(out: &mut String, value: f64, precision: usize, compact: bool) {
    let precision = precision.min(12);
    if !value.is_finite() {
        out.push('0');
        return;
    }
    match scaled(value, precision) {
        Some(0) => out.push('0'),
        Some(steps) => push_steps(out, steps, precision, compact),
        None => push_large(out, value, precision),
    }
}

/// `value` as an SVG number with at most `precision` decimals (12 at most).
///
/// This is the one spelling every writer of SVG numbers shares: rounded half
/// away from zero, no trailing zeroes, a `0` before the decimal point, and
/// `0` for NaN, infinity and anything that rounds to zero (never `-0`), so
/// the output is always a number an SVG reader accepts. Callers pass the
/// precision they write with; [`push_number`] appends the same spelling, or
/// the shorter one without the leading zero, to a buffer.
pub(crate) fn number(value: f64, precision: usize) -> String {
    let mut out = String::with_capacity(12);
    push_number(&mut out, value, precision, false);
    out
}

/// A number that does not fit `i64` once scaled: thousands of digits in the
/// worst case, and never seen in real pages. Formatting decides.
#[cold]
fn push_large(out: &mut String, value: f64, precision: usize) {
    let formatted = format!("{value:.precision$}");
    let trimmed = if precision == 0 {
        formatted.as_str()
    } else {
        formatted.trim_end_matches('0').trim_end_matches('.')
    };
    out.push_str(trimmed);
}

fn push_steps(out: &mut String, steps: i64, mut precision: usize, compact: bool) {
    let mut magnitude = steps.unsigned_abs();
    while precision > 0 && magnitude.is_multiple_of(10) {
        magnitude /= 10;
        precision -= 1;
    }
    let mut digits = [0u8; 24];
    let mut length = 0;
    loop {
        digits[length] = b'0' + (magnitude % 10) as u8;
        length += 1;
        magnitude /= 10;
        if magnitude == 0 {
            break;
        }
    }
    if steps < 0 {
        out.push('-');
    }
    if length <= precision {
        if !compact {
            out.push('0');
        }
        out.push('.');
        for _ in length..precision {
            out.push('0');
        }
        for index in (0..length).rev() {
            out.push(digits[index] as char);
        }
    } else {
        for index in (precision..length).rev() {
            out.push(digits[index] as char);
        }
        if precision > 0 {
            out.push('.');
            for index in (0..precision).rev() {
                out.push(digits[index] as char);
            }
        }
    }
}

/// The value a reader gets back from what [`push_number`] wrote.
#[inline]
fn rounded(value: f64, precision: usize) -> f64 {
    match scaled(value, precision) {
        Some(steps) => steps as f64 / POW10[precision],
        None => value,
    }
}

/// Decimals to write in a coordinate system that `scale` maps onto the page,
/// so that the rounding error on the page stays what `precision` promises.
///
/// Glyph outlines in font units shown at a hundredth of their size need two
/// decimals fewer; a drawing in metres scaled up a thousand times needs three
/// more.
pub(crate) fn local_precision(precision: usize, scale: f64) -> usize {
    let precision = precision.min(12);
    if !scale.is_finite() || scale <= 0.0 {
        return precision;
    }
    let adjustment = scale.log10().ceil();
    if !adjustment.is_finite() {
        return precision;
    }
    (precision as f64 + adjustment).clamp(0.0, 12.0) as usize
}

/// How much `matrix` enlarges lengths at most (the longer column).
pub(crate) fn matrix_scale(matrix: Matrix) -> f64 {
    let [a, b, c, d, _, _] = matrix;
    (a * a + b * b).sqrt().max((c * c + d * d).sqrt())
}

/// Whether [`transform`] leaves `matrix` out, without building its spelling.
pub(crate) fn writes_as_identity(matrix: Matrix, precision: usize) -> bool {
    let linear_precision = (precision + 3).min(12);
    let precision = precision.min(12);
    let [a, b, c, d, e, f] = matrix;
    [a, b, c, d].map(|value| rounded(value, linear_precision)) == [1.0, 0.0, 0.0, 1.0]
        && rounded(e, precision) == 0.0
        && rounded(f, precision) == 0.0
}

/// `transform` attribute value for `matrix`, or `None` for the identity.
///
/// A pure translation is written as `translate(...)` and a uniform or
/// axis-aligned scale as `scale(...)`; anything else stays a `matrix(...)`.
/// Translation is written with the writer's precision, the linear part with
/// three more decimals, as before.
pub(crate) fn transform(matrix: Matrix, precision: usize) -> Option<String> {
    if writes_as_identity(matrix, precision) {
        return None;
    }
    let linear_precision = (precision + 3).min(12);
    let precision = precision.min(12);
    let [a, b, c, d, e, f] = matrix;
    let linear = [a, b, c, d].map(|value| rounded(value, linear_precision));
    let (e_rounded, f_rounded) = (rounded(e, precision), rounded(f, precision));
    let mut out = String::with_capacity(48);
    if linear == [1.0, 0.0, 0.0, 1.0] {
        out.push_str("translate(");
        push_number(&mut out, e, precision, true);
        if f_rounded != 0.0 {
            out.push(' ');
            push_number(&mut out, f, precision, true);
        }
        out.push(')');
        return Some(out);
    }
    if linear[1] == 0.0 && linear[2] == 0.0 && e_rounded == 0.0 && f_rounded == 0.0 {
        out.push_str("scale(");
        push_number(&mut out, a, linear_precision, true);
        if linear[0] != linear[3] {
            out.push(' ');
            push_number(&mut out, d, linear_precision, true);
        }
        out.push(')');
        return Some(out);
    }
    out.push_str("matrix(");
    for (index, value) in matrix.iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        let digits = if index < 4 {
            linear_precision
        } else {
            precision
        };
        push_number(&mut out, *value, digits, true);
    }
    out.push(')');
    Some(out)
}

// ---------------------------------------------------------------------------
// Path data
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Move,
    Line,
    Horizontal,
    Vertical,
    Cubic,
    SmoothCubic,
    Quadratic,
    SmoothQuadratic,
    Arc,
    Close,
}

impl Kind {
    fn from_letter(letter: u8) -> Option<(Kind, bool)> {
        let relative = letter.is_ascii_lowercase();
        let kind = match letter.to_ascii_uppercase() {
            b'M' => Kind::Move,
            b'L' => Kind::Line,
            b'H' => Kind::Horizontal,
            b'V' => Kind::Vertical,
            b'C' => Kind::Cubic,
            b'S' => Kind::SmoothCubic,
            b'Q' => Kind::Quadratic,
            b'T' => Kind::SmoothQuadratic,
            b'A' => Kind::Arc,
            b'Z' => Kind::Close,
            _ => return None,
        };
        Some((kind, relative))
    }

    fn arguments(self) -> usize {
        match self {
            Kind::Close => 0,
            Kind::Horizontal | Kind::Vertical => 1,
            Kind::Move | Kind::Line | Kind::SmoothQuadratic => 2,
            Kind::SmoothCubic | Kind::Quadratic => 4,
            Kind::Cubic => 6,
            Kind::Arc => 7,
        }
    }

    fn letter(self, relative: bool) -> char {
        let upper = match self {
            Kind::Move => 'M',
            Kind::Line => 'L',
            Kind::Horizontal => 'H',
            Kind::Vertical => 'V',
            Kind::Cubic => 'C',
            Kind::SmoothCubic => 'S',
            Kind::Quadratic => 'Q',
            Kind::SmoothQuadratic => 'T',
            Kind::Arc => 'A',
            Kind::Close => 'Z',
        };
        if relative {
            upper.to_ascii_lowercase()
        } else {
            upper
        }
    }
}

/// One segment with every coordinate absolute.
struct Segment {
    kind: Kind,
    values: [f64; 7],
}

struct Scanner<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl Scanner<'_> {
    fn skip_separators(&mut self) {
        while let Some(byte) = self.bytes.get(self.position) {
            if byte.is_ascii_whitespace() || *byte == b',' {
                self.position += 1;
            } else {
                break;
            }
        }
    }

    fn at_number(&mut self) -> bool {
        self.skip_separators();
        matches!(
            self.bytes.get(self.position),
            Some(b'0'..=b'9' | b'.' | b'-' | b'+')
        )
    }

    fn number(&mut self) -> Option<f64> {
        self.skip_separators();
        let start = self.position;
        let bytes = self.bytes;
        let mut index = start;
        if matches!(bytes.get(index), Some(b'+' | b'-')) {
            index += 1;
        }
        let mut digits = 0;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
            digits += 1;
        }
        if bytes.get(index) == Some(&b'.') {
            index += 1;
            while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            return None;
        }
        if matches!(bytes.get(index), Some(b'e' | b'E')) {
            let mut exponent = index + 1;
            if matches!(bytes.get(exponent), Some(b'+' | b'-')) {
                exponent += 1;
            }
            let exponent_start = exponent;
            while bytes.get(exponent).is_some_and(u8::is_ascii_digit) {
                exponent += 1;
            }
            if exponent > exponent_start {
                index = exponent;
            }
        }
        let value = std::str::from_utf8(&bytes[start..index])
            .ok()?
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())?;
        self.position = index;
        Some(value)
    }

    /// An arc flag: a single `0` or `1`, which may be written with no
    /// separator before the next number.
    fn flag(&mut self) -> Option<f64> {
        self.skip_separators();
        let value = match self.bytes.get(self.position)? {
            b'0' => 0.0,
            b'1' => 1.0,
            _ => return None,
        };
        self.position += 1;
        Some(value)
    }
}

/// Parse `d` into absolute segments. `None` for anything this parser does not
/// understand completely, including data a renderer would stop part-way
/// through: such paths are written exactly as they came.
fn parse(d: &str) -> Option<Vec<Segment>> {
    let mut scanner = Scanner {
        bytes: d.as_bytes(),
        position: 0,
    };
    let mut segments = Vec::with_capacity(d.len() / 8);
    let (mut x, mut y) = (0.0f64, 0.0f64);
    let (mut start_x, mut start_y) = (0.0f64, 0.0f64);
    let mut current: Option<(Kind, bool)> = None;
    loop {
        scanner.skip_separators();
        let Some(&byte) = scanner.bytes.get(scanner.position) else {
            break;
        };
        let (kind, relative) = if byte.is_ascii_alphabetic() {
            scanner.position += 1;
            let command = Kind::from_letter(byte)?;
            if segments.is_empty() && command.0 != Kind::Move {
                return None;
            }
            command
        } else {
            // Implicit repetition of the previous command; after a moveto
            // the repeats are linetos.
            match current? {
                (Kind::Close, _) => return None,
                (Kind::Move, relative) => (Kind::Line, relative),
                other => other,
            }
        };
        current = Some((kind, relative));
        if kind == Kind::Close {
            segments.push(Segment {
                kind,
                values: [0.0; 7],
            });
            x = start_x;
            y = start_y;
            continue;
        }
        let mut values = [0.0f64; 7];
        for (index, value) in values.iter_mut().take(kind.arguments()).enumerate() {
            *value = if kind == Kind::Arc && (index == 3 || index == 4) {
                scanner.flag()?
            } else {
                scanner.number()?
            };
        }
        if relative {
            match kind {
                Kind::Horizontal => values[0] += x,
                Kind::Vertical => values[0] += y,
                Kind::Arc => {
                    values[5] += x;
                    values[6] += y;
                }
                _ => {
                    for pair in values[..kind.arguments()].chunks_mut(2) {
                        pair[0] += x;
                        pair[1] += y;
                    }
                }
            }
        }
        match kind {
            Kind::Horizontal => x = values[0],
            Kind::Vertical => y = values[0],
            Kind::Arc => {
                x = values[5];
                y = values[6];
            }
            _ => {
                let count = kind.arguments();
                x = values[count - 2];
                y = values[count - 1];
            }
        }
        if kind == Kind::Move {
            start_x = x;
            start_y = y;
        }
        segments.push(Segment { kind, values });
        // A number right after a segment continues it; anything else must be
        // a command letter, checked at the top of the loop.
        if !scanner.at_number() {
            scanner.skip_separators();
            if let Some(&next) = scanner.bytes.get(scanner.position)
                && !next.is_ascii_alphabetic()
            {
                return None;
            }
        }
    }
    (!segments.is_empty()).then_some(segments)
}

/// Accumulates path data, choosing separators the way a reader needs them.
struct PathWriter {
    out: String,
    /// The last thing written was a number containing a decimal point, so a
    /// following `.5` needs no separator.
    last_had_point: bool,
    /// Nothing has been written after the last command letter.
    after_letter: bool,
    last_letter: Option<char>,
}

impl PathWriter {
    fn letter(&mut self, letter: char) {
        self.out.push(letter);
        self.after_letter = true;
        self.last_had_point = false;
        self.last_letter = Some(letter);
    }

    fn spelling(&mut self, spelling: &Spelling) {
        let joins = self.after_letter
            || spelling.first == b'-'
            || (spelling.first == b'.' && self.last_had_point);
        if !joins {
            self.out.push(' ');
        }
        self.out.push_str(&spelling.text);
        self.after_letter = false;
        self.last_had_point = spelling.last_had_point;
    }
}

/// A command's arguments in one of its two spellings, separated as a reader
/// needs them, with the point a reader reaches at its end.
struct Spelling {
    text: String,
    first: u8,
    last_had_point: bool,
    end: (f64, f64),
}

impl Spelling {
    fn new() -> Self {
        Self {
            text: String::with_capacity(64),
            first: b'0',
            last_had_point: false,
            end: (0.0, 0.0),
        }
    }

    fn spell(&mut self, values: &[f64], precision: usize, arc: bool) {
        self.text.clear();
        let mut previous_point = false;
        for (index, value) in values.iter().enumerate() {
            let start = self.text.len();
            if arc && (index == 3 || index == 4) {
                self.text.push(if *value != 0.0 { '1' } else { '0' });
            } else {
                push_number(&mut self.text, *value, precision, true);
            }
            let first = self.text.as_bytes()[start];
            let has_point = self.text.as_bytes()[start..].contains(&b'.');
            if index == 0 {
                self.first = first;
            } else if !(first == b'-' || (first == b'.' && previous_point)) {
                self.text.insert(start, ' ');
            }
            previous_point = has_point;
        }
        self.last_had_point = previous_point;
    }
}

/// Whether path data already has no separator a reader could do without, as
/// the raster tracer writes it. Rewriting such data gains little and costs
/// the most time, since traced pages hold megabytes of it.
fn already_compact(d: &str) -> bool {
    let bytes = d.as_bytes();
    !bytes.windows(2).any(|pair| {
        pair[0] == b','
            || (pair[0] == b' ' && (pair[1].is_ascii_alphabetic() || pair[1] == b' '))
            || (pair[0].is_ascii_alphabetic() && pair[1] == b' ')
    })
}

/// Rewrite path data in its shortest equivalent form: absolute or relative
/// per segment, whichever is shorter, `H`/`V` for axis-parallel lines,
/// repeated command letters left out, and only the separators a reader needs.
///
/// Relative offsets are measured from the point a reader will actually reach
/// after the rounded numbers before them, so rounding errors do not add up
/// along the path: every point is within half a `10^-precision` step of
/// where the input put it. Returns `None` when `d` cannot be parsed in full,
/// or when the result would be no shorter than `d` itself.
pub(crate) fn path_data(d: &str, precision: usize) -> Option<String> {
    if already_compact(d) {
        return None;
    }
    let precision = precision.min(12);
    let segments = parse(d)?;
    let spelled = spell(&segments, precision, d.len());
    (spelled.len() < d.len()).then_some(spelled)
}

/// `d` with an axis-aligned `matrix` (no rotation or skew) applied to every
/// point, in the shortest spelling, so that the element needs no `transform`.
///
/// Lines stay lines, curves keep their control points, and an arc keeps its
/// shape: its radii scale with the axes, and a mirror reverses its rotation
/// and sweep. An arc that is rotated in its own frame is only exact under a
/// uniform scale, so under a non-uniform one this returns `None`, as it does
/// for data it cannot parse in full and for any other matrix.
pub(crate) fn baked_path_data(d: &str, matrix: Matrix, precision: usize) -> Option<String> {
    let [a, b, c, dy, e, f] = matrix;
    if b != 0.0
        || c != 0.0
        || a == 0.0
        || dy == 0.0
        || !matrix.iter().all(|value| value.is_finite())
    {
        return None;
    }
    let mut segments = parse(d)?;
    let uniform = (a.abs() - dy.abs()).abs() <= 1e-12 * a.abs().max(dy.abs());
    let mirrored = (a < 0.0) != (dy < 0.0);
    for segment in &mut segments {
        let values = &mut segment.values;
        match segment.kind {
            Kind::Close => {}
            Kind::Horizontal => values[0] = a * values[0] + e,
            Kind::Vertical => values[0] = dy * values[0] + f,
            Kind::Arc => {
                let rotation = values[2].rem_euclid(180.0);
                let (rx, ry) = if uniform {
                    (values[0] * a.abs(), values[1] * a.abs())
                } else if rotation == 0.0 {
                    (values[0] * a.abs(), values[1] * dy.abs())
                } else if rotation == 90.0 {
                    (values[0] * dy.abs(), values[1] * a.abs())
                } else {
                    return None;
                };
                values[0] = rx;
                values[1] = ry;
                if mirrored {
                    values[2] = -values[2];
                    values[4] = 1.0 - values[4];
                }
                values[5] = a * values[5] + e;
                values[6] = dy * values[6] + f;
            }
            kind => {
                for pair in values[..kind.arguments()].chunks_mut(2) {
                    pair[0] = a * pair[0] + e;
                    pair[1] = dy * pair[1] + f;
                }
            }
        }
    }
    Some(spell(&segments, precision.min(12), d.len()))
}

/// The shortest spelling of parsed segments at `precision`.
fn spell(segments: &[Segment], precision: usize, capacity: usize) -> String {
    let tolerance = 0.5 / POW10[precision];
    let mut writer = PathWriter {
        out: String::with_capacity(capacity),
        last_had_point: false,
        after_letter: false,
        last_letter: None,
    };
    let mut absolute = Spelling::new();
    let mut relative = Spelling::new();
    // Where a reader is after what has been written so far.
    let (mut x, mut y) = (0.0f64, 0.0f64);
    let (mut start_x, mut start_y) = (0.0f64, 0.0f64);
    for (index, segment) in segments.iter().enumerate() {
        if segment.kind == Kind::Close {
            writer.letter('Z');
            x = start_x;
            y = start_y;
            continue;
        }
        let values = &segment.values;
        // Axis-parallel lines drop the coordinate that does not change.
        let (kind, absolute_values, count) = match segment.kind {
            Kind::Line if (values[1] - y).abs() < tolerance => (
                Kind::Horizontal,
                [values[0], 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                1,
            ),
            Kind::Line if (values[0] - x).abs() < tolerance => {
                (Kind::Vertical, [values[1], 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 1)
            }
            kind => (kind, *values, kind.arguments()),
        };
        let mut relative_values = absolute_values;
        match kind {
            Kind::Horizontal => relative_values[0] -= x,
            Kind::Vertical => relative_values[0] -= y,
            Kind::Arc => {
                relative_values[5] -= x;
                relative_values[6] -= y;
            }
            _ => {
                for pair in relative_values[..count].chunks_mut(2) {
                    pair[0] -= x;
                    pair[1] -= y;
                }
            }
        }
        let end_of = |values: &[f64], relative: bool| -> (f64, f64) {
            let (dx, dy) = if relative { (x, y) } else { (0.0, 0.0) };
            match kind {
                Kind::Horizontal => (rounded(values[0], precision) + dx, y),
                Kind::Vertical => (x, rounded(values[0], precision) + dy),
                _ => (
                    rounded(values[count - 2], precision) + dx,
                    rounded(values[count - 1], precision) + dy,
                ),
            }
        };
        let arc = kind == Kind::Arc;
        absolute.spell(&absolute_values[..count], precision, arc);
        absolute.end = end_of(&absolute_values[..count], false);
        relative.spell(&relative_values[..count], precision, arc);
        relative.end = end_of(&relative_values[..count], true);
        let implicit_after = |letter: char| match writer.last_letter {
            Some(previous) if previous == letter => kind != Kind::Move,
            Some('M') => letter == 'L',
            Some('m') => letter == 'l',
            _ => false,
        };
        // What a spelling costs here: its own characters, plus either its
        // command letter or the separator that replaces the letter.
        let cost = |spelling: &Spelling, relative: bool| {
            let length = spelling.text.len();
            if !implicit_after(kind.letter(relative)) {
                return length + 1;
            }
            let joins = spelling.first == b'-' || (spelling.first == b'.' && writer.last_had_point);
            length + usize::from(!joins)
        };
        // The first moveto is always absolute: a relative one at the start
        // means the same, but some readers get it wrong. Otherwise a tie
        // goes to the relative spelling, whose small repeated offsets
        // compress better.
        let is_relative = index > 0 && cost(&relative, true) <= cost(&absolute, false);
        let spelling = if is_relative { &relative } else { &absolute };
        let letter = kind.letter(is_relative);
        if implicit_after(letter) {
            // Still the same command for the next repetition check, except
            // that a moveto's repeats are linetos.
            if matches!(writer.last_letter, Some('M' | 'm')) {
                writer.last_letter = Some(letter);
            }
        } else {
            writer.letter(letter);
        }
        writer.spelling(spelling);
        (x, y) = spelling.end;
        if kind == Kind::Move {
            start_x = x;
            start_y = y;
        }
    }
    writer.out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(value: f64, precision: usize, compact: bool) -> String {
        let mut out = String::new();
        push_number(&mut out, value, precision, compact);
        out
    }

    #[test]
    fn numbers_are_rounded_trimmed_and_optionally_lose_the_leading_zero() {
        assert_eq!(number(13.442, 5, false), "13.442");
        assert_eq!(number(0.5, 5, false), "0.5");
        assert_eq!(number(0.5, 5, true), ".5");
        assert_eq!(number(-0.25, 5, true), "-.25");
        assert_eq!(number(-0.000001, 5, true), "0");
        assert_eq!(number(100.0, 0, true), "100");
        assert_eq!(number(10.4, 0, true), "10");
        assert_eq!(number(0.000123, 5, true), ".00012");
        assert_eq!(number(-120.0, 3, true), "-120");
        assert_eq!(number(f64::NAN, 3, true), "0");
        assert_eq!(number(1e300, 2, true).len(), 301);
        assert_eq!(number(792.0, 5, false), "792");
    }

    #[test]
    fn the_shared_number_rounds_trims_and_never_writes_what_svg_cannot_read() {
        // Precision is the caller's, up to twelve decimals.
        assert_eq!(super::number(1.234_567, 2), "1.23");
        assert_eq!(super::number(1.234_567, 4), "1.2346");
        assert_eq!(super::number(1.234_567, 0), "1");
        assert_eq!(super::number(0.125, 2), "0.13");
        assert_eq!(super::number(-0.125, 2), "-0.13");
        assert_eq!(super::number(0.1, 20), "0.1");
        assert_eq!(super::number(1.0 / 3.0, 20), "0.333333333333");
        // Trailing zeroes and a bare decimal point are left out; the leading
        // zero stays.
        assert_eq!(super::number(2.5, 4), "2.5");
        assert_eq!(super::number(2.0, 4), "2");
        assert_eq!(super::number(120.0, 3), "120");
        assert_eq!(super::number(-0.5, 3), "-0.5");
        assert_eq!(super::number(0.000_123, 5), "0.00012");
        // NaN, infinity and negative zero, or what rounds to it, are `0`.
        assert_eq!(super::number(f64::NAN, 4), "0");
        assert_eq!(super::number(f64::INFINITY, 4), "0");
        assert_eq!(super::number(f64::NEG_INFINITY, 4), "0");
        assert_eq!(super::number(-0.0, 4), "0");
        assert_eq!(super::number(-0.000_01, 4), "0");
        assert_eq!(super::number(-0.004, 2), "0");
        // Values too large for the fast path still come out whole.
        assert_eq!(super::number(1e20, 2), "100000000000000000000");
        assert_eq!(super::number(-1e20, 2), "-100000000000000000000");
    }

    #[test]
    fn baking_a_transform_moves_every_point_and_keeps_arcs_round() {
        let flip = [1.0, 0.0, 0.0, -1.0, 0.0, 792.0];
        assert_eq!(
            baked_path_data("M 36 740 L 576 740 L 576 770 L 36 770 Z", flip, 5).unwrap(),
            "M36 52h540V22H36Z"
        );
        assert_eq!(
            baked_path_data("M 1 2 C 3 4 5 6 7 8", [2.0, 0.0, 0.0, 3.0, 10.0, 20.0], 5).unwrap(),
            "M12 26c4 6 8 12 12 18"
        );
        // A mirror reverses the sweep and the rotation; radii follow the axes.
        assert_eq!(
            baked_path_data("M 0 0 A 10 5 30 0 1 20 0", flip, 5).unwrap(),
            "M0 792a10 5-30 0 0 20 0"
        );
        assert_eq!(
            baked_path_data("M 0 0 A 10 5 0 1 0 20 0", [2.0, 0.0, 0.0, 3.0, 0.0, 0.0], 5).unwrap(),
            "M0 0a20 15 0 1 0 40 0"
        );
        // An ellipse rotated in its own frame is no ellipse of the same kind
        // once the axes stretch differently, and a skew moves no point alone.
        assert_eq!(
            baked_path_data(
                "M 0 0 A 10 5 30 0 1 20 0",
                [2.0, 0.0, 0.0, 3.0, 0.0, 0.0],
                5
            ),
            None
        );
        assert_eq!(
            baked_path_data("M 0 0 L 1 1", [1.0, 0.5, 0.0, 1.0, 0.0, 0.0], 5),
            None
        );
        assert_eq!(baked_path_data("M 0 0 L 1", flip, 5), None);
    }

    #[test]
    fn transforms_drop_the_identity_and_prefer_short_forms() {
        assert_eq!(transform([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 5), None);
        assert_eq!(
            transform([1.0, 0.0, 0.0, 1.0, 48.0, 34.0], 5).unwrap(),
            "translate(48 34)"
        );
        assert_eq!(
            transform([1.0, 0.0, 0.0, 1.0, 48.0, 0.0], 5).unwrap(),
            "translate(48)"
        );
        assert_eq!(
            transform([0.5, 0.0, 0.0, 0.5, 0.0, 0.0], 5).unwrap(),
            "scale(.5)"
        );
        assert_eq!(
            transform([1.0, 0.0, 0.0, -1.0, 0.0, 0.0], 5).unwrap(),
            "scale(1 -1)"
        );
        assert_eq!(
            transform([1.0, 0.0, 0.0, -1.0, 0.0, 792.0], 5).unwrap(),
            "matrix(1 0 0 -1 0 792)"
        );
        assert_eq!(transform([1.0, 0.0, 0.0, 1.0, 1e-9, 0.0], 5), None);
    }

    #[test]
    fn local_precision_follows_the_scale_onto_the_page() {
        assert_eq!(local_precision(5, 1.0), 5);
        assert_eq!(local_precision(5, 0.012), 4);
        assert_eq!(local_precision(5, 0.0009), 2);
        assert_eq!(local_precision(5, 999.0), 8);
        assert_eq!(local_precision(5, 0.0), 5);
        assert_eq!(local_precision(5, f64::NAN), 5);
        assert_eq!(local_precision(2, 1e-9), 0);
        assert_eq!(local_precision(11, 1e9), 12);
    }

    #[test]
    fn path_data_uses_short_commands_and_separators() {
        assert_eq!(
            path_data("M 0 742 L 612 742 L 612 792 L 0 792 Z", 5).unwrap(),
            "M0 742h612v50H0Z"
        );
        assert_eq!(
            path_data("M 10 10 L 20 20 L 30 30 L 40 40", 5).unwrap(),
            "M10 10l10 10 10 10 10 10"
        );
        assert_eq!(
            path_data("M 100.5 100.5 L 101.5 101.25 L 102.75 102", 5).unwrap(),
            "M100.5 100.5l1 .75 1.25.75"
        );
        assert_eq!(
            path_data("M 0 0 C 1 2 3 4 5 6 C 7 8 9 10 11 12", 5).unwrap(),
            "M0 0c1 2 3 4 5 6 2 2 4 4 6 6"
        );
        assert_eq!(
            path_data("M1000 1000 C 1001 1002 1003 1004 1005 1006", 5).unwrap(),
            "M1000 1000c1 2 3 4 5 6"
        );
        assert_eq!(
            path_data("M 0 0 A 5 5 0 1 0 10 0 Z M 20 20 L 30 30", 5).unwrap(),
            "M0 0a5 5 0 1 0 10 0Zm20 20 10 10"
        );
        assert_eq!(
            path_data("m 10 10 l 5 0 l 0 5 z m 5 5 l 1 1", 5).unwrap(),
            "M10 10h5v5Zm5 5 1 1"
        );
        assert_eq!(
            path_data("M 0 0 a5 5 0 1010 0 ", 5).unwrap(),
            "M0 0a5 5 0 1 0 10 0"
        );
        assert_eq!(
            path_data("M 0,0 A 5,5 0 1,0 10,0", 5).unwrap(),
            "M0 0a5 5 0 1 0 10 0"
        );
        // Already as short as it gets, as the raster tracer writes it.
        assert_eq!(path_data("M10 10c2 0 2-2 4-2h4z", 5), None);
        assert_eq!(path_data("M 1 2", 5).unwrap(), "M1 2");
        assert_eq!(path_data("M 1e2 0 L 0 1E2", 5).unwrap(), "M100 0 0 100");
    }

    #[test]
    fn path_data_does_not_accumulate_rounding_error() {
        // Many short relative steps whose rounded offsets would drift.
        let mut d = String::from("M 0 0");
        let mut points = Vec::new();
        for index in 1..=2000 {
            let x = index as f64 * 0.333_333_3 + 1000.0;
            let y = (index as f64 * 0.1).sin() * 10.0 + 1000.0;
            d.push_str(&format!(" L {x} {y}"));
            points.push((x, y));
        }
        let compact = path_data(&d, 2).unwrap();
        let reread = crate::svg::decompose_svg_path(&compact);
        let reread = &reread[0].0;
        assert_eq!(reread.len(), points.len() + 1);
        for (read, (x, y)) in reread[1..].iter().zip(&points) {
            assert!((read.x - x).abs() <= 0.005 + 1e-9, "{} vs {x}", read.x);
            assert!((read.y - y).abs() <= 0.005 + 1e-9, "{} vs {y}", read.y);
        }
    }

    #[test]
    fn unparseable_path_data_is_left_alone() {
        assert_eq!(path_data("", 5), None);
        assert_eq!(path_data("L 1 2", 5), None);
        assert_eq!(path_data("M 1 2 L 3", 5), None);
        assert_eq!(path_data("M 1 2 X 3 4", 5), None);
        assert_eq!(path_data("M 1 2 L 3 4 #", 5), None);
        assert_eq!(path_data("M 1 2 Z 3 4", 5), None);
        assert_eq!(path_data("M 0 0 A 5 5 0 2 0 10 0", 5), None);
    }

    #[test]
    fn path_data_round_trips_every_command() {
        let d = "M 10 20 L 30 40 H 50 V 60 C 70 80 90 100 110 120 S 130 140 150 160 \
                 Q 170 180 190 200 T 210 220 A 5 6 30 0 1 230 240 Z \
                 m 1 1 l 2 2 h 3 v 4 c 1 1 2 2 3 3 s 4 4 5 5 q 6 6 7 7 t 8 8 a 1 2 3 1 0 4 5 z";
        let compact = path_data(d, 5).unwrap();
        let original = crate::svg::decompose_svg_path(d);
        let reread = crate::svg::decompose_svg_path(&compact);
        assert_eq!(original.len(), reread.len());
        for ((a, closed_a), (b, closed_b)) in original.iter().zip(&reread) {
            assert_eq!(closed_a, closed_b);
            assert_eq!(a.len(), b.len());
            for (p, q) in a.iter().zip(b) {
                assert!(
                    (p.x - q.x).abs() < 1e-6 && (p.y - q.y).abs() < 1e-6,
                    "{compact}"
                );
            }
        }
    }
}
