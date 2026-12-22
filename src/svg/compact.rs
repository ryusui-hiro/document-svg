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
    let product = value * POW10[precision];
    // `f64::round` is a call into libm that took a tenth of the time of
    // writing a page of glyph outlines. Below 2^52 the fraction a truncation
    // leaves is exact, so rounding half away from zero by hand gives the
    // same integer; NaN and anything near the limit take the long way.
    if product.abs() < 4.0e15 {
        let whole = product as i64;
        let fraction = product - whole as f64;
        return Some(if fraction >= 0.5 {
            whole + 1
        } else if fraction <= -0.5 {
            whole - 1
        } else {
            whole
        });
    }
    let scaled = product.round();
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
        Some(steps) => {
            let (spelled, used) = spell_steps(steps, precision, compact);
            // Only ASCII digits, `-` and `.` were written.
            out.push_str(std::str::from_utf8(&spelled[..used]).unwrap_or_default());
        }
        None => push_large(out, value, precision),
    }
}

/// [`push_number`] for a byte buffer, which needs no check that the
/// spelling is text: the path writer, which writes most numbers, keeps its
/// output as bytes until the end.
fn push_number_bytes(out: &mut Vec<u8>, value: f64, precision: usize, compact: bool) {
    let precision = precision.min(12);
    if !value.is_finite() {
        out.push(b'0');
        return;
    }
    match scaled(value, precision) {
        Some(0) => out.push(b'0'),
        Some(steps) => {
            let (spelled, used) = spell_steps(steps, precision, compact);
            out.extend_from_slice(&spelled[..used]);
        }
        None => {
            let mut large = String::new();
            push_large(&mut large, value, precision);
            out.extend_from_slice(large.as_bytes());
        }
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

/// Powers of ten as integers, up to the largest a `u64` holds.
const POW10_U64: [u64; 20] = {
    let mut table = [1u64; 20];
    let mut index = 1;
    while index < 20 {
        table[index] = table[index - 1] * 10;
        index += 1;
    }
    table
};

/// `00` to `99`, for writing two digits at a time.
const DIGIT_PAIRS: [u8; 200] = {
    let mut table = [0u8; 200];
    let mut index = 0;
    while index < 100 {
        table[index * 2] = b'0' + (index / 10) as u8;
        table[index * 2 + 1] = b'0' + (index % 10) as u8;
        index += 1;
    }
    table
};

/// How many decimal digits `value` has (1 for zero).
#[inline]
fn decimal_digits(value: u64) -> usize {
    let mut digits = 1;
    while digits < 20 && value >= POW10_U64[digits] {
        digits += 1;
    }
    digits
}

/// Write `value` into the end of `slot`, two digits at a time; what is left
/// at the front of `slot` keeps the `0` it was filled with.
#[inline]
fn write_digits(slot: &mut [u8], mut value: u64) {
    let mut end = slot.len();
    while value >= 100 && end >= 2 {
        let pair = (value % 100) as usize * 2;
        value /= 100;
        slot[end - 2..end].copy_from_slice(&DIGIT_PAIRS[pair..pair + 2]);
        end -= 2;
    }
    if value >= 10 && end >= 2 {
        let pair = value as usize * 2;
        slot[end - 2..end].copy_from_slice(&DIGIT_PAIRS[pair..pair + 2]);
    } else if end >= 1 {
        slot[end - 1] = b'0' + value as u8;
    }
}

/// The spelling of `steps` steps of `10^-precision`, and its length.
///
/// The spelling is assembled in place and appended in one piece: a `push`
/// per character, and a division per digit, were most of the cost of
/// writing a page of glyph outlines.
fn spell_steps(steps: i64, precision: usize, compact: bool) -> ([u8; 36], usize) {
    let trimmed = Trimmed::of(steps, precision);
    spell_trimmed(trimmed, compact)
}

/// A count of steps with the zeroes it ends in taken off: `magnitude` steps
/// of `10^-decimals`, `digits` long.
#[derive(Clone, Copy)]
struct Trimmed {
    negative: bool,
    magnitude: u64,
    decimals: usize,
    digits: usize,
}

impl Trimmed {
    #[inline]
    fn of(steps: i64, mut precision: usize) -> Self {
        let mut magnitude = steps.unsigned_abs();
        while precision > 0 && magnitude.is_multiple_of(10) {
            magnitude /= 10;
            precision -= 1;
        }
        Self {
            negative: steps < 0,
            magnitude,
            decimals: precision,
            digits: decimal_digits(magnitude),
        }
    }
}

fn spell_trimmed(trimmed: Trimmed, compact: bool) -> ([u8; 36], usize) {
    let Trimmed {
        negative,
        magnitude,
        decimals: precision,
        digits: length,
    } = trimmed;
    // At most a sign, `0.`, 12 zeroes and 20 digits. The zeroes a spelling
    // pads with are already there.
    let mut spelled = [b'0'; 36];
    let mut used = 0;
    if negative {
        spelled[0] = b'-';
        used = 1;
    }
    if length <= precision {
        if !compact {
            used += 1;
        }
        spelled[used] = b'.';
        used += 1 + precision - length;
        write_digits(&mut spelled[used..used + length], magnitude);
        used += length;
    } else if precision == 0 {
        write_digits(&mut spelled[used..used + length], magnitude);
        used += length;
    } else {
        let whole_digits = length - precision;
        let divisor = POW10_U64[precision];
        write_digits(&mut spelled[used..used + whole_digits], magnitude / divisor);
        used += whole_digits;
        spelled[used] = b'.';
        used += 1;
        write_digits(&mut spelled[used..used + precision], magnitude % divisor);
        used += precision;
    }
    (spelled, used)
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
        let value = match exact_decimal(&bytes[start..index]) {
            Some(value) => value,
            None => std::str::from_utf8(&bytes[start..index])
                .ok()?
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())?,
        };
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

/// Powers of ten that an `f64` holds exactly.
const EXACT_POW10: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

/// A plain decimal such as `-12.375` read without the general parser, when
/// the result is certain to be the same: with at most 15 digits the digits
/// form an integer an `f64` holds exactly, and with at most 22 decimals the
/// power of ten is exact too, so the one division rounds correctly, as
/// `str::parse` does (Clinger's fast path). Anything else, an exponent
/// included, is `None` and goes to `str::parse`.
#[inline]
fn exact_decimal(text: &[u8]) -> Option<f64> {
    let (negative, digits) = match text.split_first()? {
        (b'-', rest) => (true, rest),
        (b'+', rest) => (false, rest),
        _ => (false, text),
    };
    let mut mantissa = 0u64;
    let mut count = 0usize;
    let mut decimals = None;
    for (index, byte) in digits.iter().enumerate() {
        match byte {
            b'0'..=b'9' => {
                mantissa = mantissa * 10 + u64::from(byte - b'0');
                count += 1;
                if count > 15 {
                    return None;
                }
            }
            b'.' if decimals.is_none() => decimals = Some(index),
            _ => return None,
        }
    }
    if count == 0 {
        return None;
    }
    let decimals = decimals.map_or(0, |point| digits.len() - point - 1);
    let magnitude = mantissa as f64 / *EXACT_POW10.get(decimals)?;
    Some(if negative { -magnitude } else { magnitude })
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
    /// Only ASCII is written, so this becomes a `String` at the end.
    out: Vec<u8>,
    /// The last thing written was a number containing a decimal point, so a
    /// following `.5` needs no separator.
    last_had_point: bool,
    /// Nothing has been written after the last command letter.
    after_letter: bool,
    last_letter: Option<char>,
}

impl PathWriter {
    fn letter(&mut self, letter: char) {
        self.out.push(letter as u8);
        self.after_letter = true;
        self.last_had_point = false;
        self.last_letter = Some(letter);
    }

    fn spelling(&mut self, spelling: &Spelling) {
        let joins = self.after_letter
            || spelling.first == b'-'
            || (spelling.first == b'.' && self.last_had_point);
        if !joins {
            self.out.push(b' ');
        }
        spelling.write(&mut self.out);
        self.after_letter = false;
        self.last_had_point = spelling.last_had_point;
    }
}

/// A command's arguments in one of its two spellings, separated as a reader
/// needs them, with the point a reader reaches at its end.
///
/// Every segment is weighed in both spellings but written in one, so a
/// spelling is measured from its numbers without being written; [`write`]
/// spells the chosen one.
///
/// [`write`]: Spelling::write
struct Spelling {
    values: [f64; 7],
    /// Each value as measured, which is also how it is written.
    shapes: [NumberShape; 7],
    count: usize,
    precision: usize,
    arc: bool,
    /// The length of the text [`Spelling::write`] appends.
    length: usize,
    first: u8,
    last_had_point: bool,
    end: (f64, f64),
}

impl Spelling {
    fn new() -> Self {
        Self {
            values: [0.0; 7],
            shapes: [NumberShape::ZERO; 7],
            count: 0,
            precision: 0,
            arc: false,
            length: 0,
            first: b'0',
            last_had_point: false,
            end: (0.0, 0.0),
        }
    }

    fn is_flag(&self, index: usize) -> bool {
        self.arc && (index == 3 || index == 4)
    }

    fn spell(&mut self, values: &[f64], precision: usize, arc: bool) {
        self.values[..values.len()].copy_from_slice(values);
        self.count = values.len();
        self.precision = precision;
        self.arc = arc;
        let mut length = 0;
        let mut previous_point = false;
        for (index, value) in values.iter().enumerate() {
            let shape = if self.is_flag(index) {
                let flag = if *value != 0.0 { b'1' } else { b'0' };
                NumberShape {
                    length: 1,
                    first: flag,
                    has_point: false,
                    spelled: Spelled::Flag(flag),
                }
            } else {
                number_shape(*value, precision)
            };
            self.shapes[index] = shape;
            if index == 0 {
                self.first = shape.first;
            } else if !(shape.first == b'-' || (shape.first == b'.' && previous_point)) {
                length += 1;
            }
            length += shape.length;
            previous_point = shape.has_point;
        }
        self.length = length;
        self.last_had_point = previous_point;
    }

    /// Append the spelling that [`Spelling::spell`] measured.
    fn write(&self, out: &mut Vec<u8>) {
        let mut previous_point = false;
        for (index, (value, shape)) in self.values[..self.count]
            .iter()
            .zip(&self.shapes)
            .enumerate()
        {
            // A flag is never first and is a digit, so it is separated.
            if index > 0 && !(shape.first == b'-' || (shape.first == b'.' && previous_point)) {
                out.push(b' ');
            }
            match shape.spelled {
                Spelled::Zero => out.push(b'0'),
                Spelled::Flag(flag) => out.push(flag),
                Spelled::Steps(trimmed) => {
                    let (spelled, used) = spell_trimmed(trimmed, true);
                    out.extend_from_slice(&spelled[..used]);
                }
                Spelled::Large => push_number_bytes(out, *value, self.precision, true),
            }
            previous_point = shape.has_point;
        }
    }
}

/// What [`push_number`] would append in its compact spelling: how many
/// characters, the first of them, and whether there is a decimal point.
#[derive(Clone, Copy)]
struct NumberShape {
    length: usize,
    first: u8,
    has_point: bool,
    /// What writes it, so that the number is not rounded and measured again.
    spelled: Spelled,
}

#[derive(Clone, Copy)]
enum Spelled {
    /// `0`, also for NaN and infinity.
    Zero,
    /// An arc flag, `0` or `1`.
    Flag(u8),
    Steps(Trimmed),
    /// Too large for whole steps; [`push_number_bytes`] spells it.
    Large,
}

impl NumberShape {
    const ZERO: Self = Self {
        length: 1,
        first: b'0',
        has_point: false,
        spelled: Spelled::Zero,
    };
}

fn number_shape(value: f64, precision: usize) -> NumberShape {
    let precision = precision.min(12);
    if !value.is_finite() {
        return NumberShape::ZERO;
    }
    match scaled(value, precision) {
        Some(0) => NumberShape::ZERO,
        Some(steps) => {
            let trimmed = Trimmed::of(steps, precision);
            let Trimmed {
                negative,
                magnitude,
                decimals,
                digits,
            } = trimmed;
            let sign = usize::from(negative);
            let spelled = Spelled::Steps(trimmed);
            if digits <= decimals {
                NumberShape {
                    length: sign + 1 + decimals,
                    first: if negative { b'-' } else { b'.' },
                    has_point: true,
                    spelled,
                }
            } else {
                NumberShape {
                    length: sign + digits + usize::from(decimals > 0),
                    first: if negative {
                        b'-'
                    } else {
                        b'0' + (magnitude / POW10_U64[digits - 1]) as u8
                    },
                    has_point: decimals > 0,
                    spelled,
                }
            }
        }
        None => {
            let mut spelled = String::new();
            push_large(&mut spelled, value, precision);
            NumberShape {
                length: spelled.len(),
                first: spelled.as_bytes().first().copied().unwrap_or(b'0'),
                has_point: spelled.contains('.'),
                spelled: Spelled::Large,
            }
        }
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
        out: Vec::with_capacity(capacity),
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
            let length = spelling.length;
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
    String::from_utf8(writer.out).expect("path data is written in ASCII")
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

    #[test]
    fn the_fast_decimal_reader_agrees_with_str_parse() {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut checked = 0;
        for _ in 0..200_000 {
            let digits = (next() % 18 + 1) as usize;
            let mut text = String::new();
            match next() % 3 {
                0 => text.push('-'),
                1 if next() % 4 == 0 => text.push('+'),
                _ => {}
            }
            let point = (next() % (digits as u64 + 2)) as usize;
            for index in 0..digits {
                if index == point {
                    text.push('.');
                }
                text.push(char::from(b'0' + (next() % 10) as u8));
            }
            if point == digits {
                text.push('.');
            }
            let expected = text.parse::<f64>().unwrap();
            if let Some(actual) = exact_decimal(text.as_bytes()) {
                assert_eq!(actual.to_bits(), expected.to_bits(), "{text}");
                checked += 1;
            }
        }
        assert!(checked > 100_000);
        for text in ["-0", "0.", ".5", "-.25", "+3", "007.50", "123456789012345"] {
            assert_eq!(
                exact_decimal(text.as_bytes()).map(f64::to_bits),
                Some(text.parse::<f64>().unwrap().to_bits()),
                "{text}"
            );
        }
        for text in ["", "-", ".", "1e5", "1234567890123456", "1.2.3"] {
            assert_eq!(exact_decimal(text.as_bytes()), None, "{text}");
        }
    }

    /// The writer as it was before it assembled each number in one piece.
    fn reference_steps(out: &mut String, steps: i64, mut precision: usize, compact: bool) {
        let mut magnitude = steps.unsigned_abs();
        while precision > 0 && magnitude.is_multiple_of(10) {
            magnitude /= 10;
            precision -= 1;
        }
        let mut digits = Vec::new();
        loop {
            digits.push(b'0' + (magnitude % 10) as u8);
            magnitude /= 10;
            if magnitude == 0 {
                break;
            }
        }
        let length = digits.len();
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

    #[test]
    fn numbers_spelled_in_one_piece_match_the_character_writer() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut steps = vec![
            1,
            -1,
            10,
            -10,
            1_000_000,
            i64::from(i32::MAX),
            8_999_999_999_999_999,
        ];
        for _ in 0..20_000 {
            let raw = next() as i64;
            steps.push(raw >> (next() % 60));
        }
        for step in steps.into_iter().filter(|step| *step != 0) {
            for precision in 0..=12 {
                for compact in [false, true] {
                    let (spelled, used) = spell_steps(step, precision, compact);
                    let actual = std::str::from_utf8(&spelled[..used]).unwrap().to_string();
                    let mut expected = String::new();
                    reference_steps(&mut expected, step, precision, compact);
                    assert_eq!(actual, expected, "{step} {precision} {compact}");
                }
            }
        }
    }

    #[test]
    fn a_measured_number_matches_the_written_one() {
        let mut state = 0x5851_f42d_4c95_7f2du64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut values = vec![
            0.0,
            -0.0,
            0.5,
            -0.5,
            1.0,
            9.99999,
            -9.999995,
            0.000_004,
            1e300,
            -1e300,
            f64::NAN,
            f64::INFINITY,
            1e15,
            123_456.789,
        ];
        for _ in 0..50_000 {
            let mantissa = (next() as i64 >> 11) as f64;
            values.push(mantissa / 10f64.powi((next() % 24) as i32));
        }
        for value in values {
            for precision in 0..=12 {
                let mut written = String::new();
                push_number(&mut written, value, precision, true);
                let shape = number_shape(value, precision);
                assert_eq!(shape.length, written.len(), "{value} {precision}");
                assert_eq!(shape.first, written.as_bytes()[0], "{value} {precision}");
                assert_eq!(
                    shape.has_point,
                    written.contains('.'),
                    "{value} {precision}"
                );
            }
        }
    }

    /// The spelling as it was written before spellings were measured.
    fn reference_spelling(values: &[f64], precision: usize, arc: bool) -> (String, u8, bool) {
        let mut text = String::new();
        let mut first = b'0';
        let mut previous_point = false;
        for (index, value) in values.iter().enumerate() {
            let start = text.len();
            if arc && (index == 3 || index == 4) {
                text.push(if *value != 0.0 { '1' } else { '0' });
            } else {
                push_number(&mut text, *value, precision, true);
            }
            let leading = text.as_bytes()[start];
            let has_point = text.as_bytes()[start..].contains(&b'.');
            if index == 0 {
                first = leading;
            } else if !(leading == b'-' || (leading == b'.' && previous_point)) {
                text.insert(start, ' ');
            }
            previous_point = has_point;
        }
        (text, first, previous_point)
    }

    #[test]
    fn a_measured_spelling_writes_what_it_measured() {
        let mut state = 0x1405_7b7e_f767_814fu64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut spelling = Spelling::new();
        for _ in 0..20_000 {
            let arc = next() % 4 == 0;
            let count = if arc {
                7
            } else {
                [1, 2, 4, 6][(next() % 4) as usize]
            };
            let values: Vec<f64> = (0..count)
                .map(|_| match next() % 5 {
                    0 => 0.0,
                    1 => ((next() % 2000) as f64 - 1000.0) / 7.0,
                    2 => ((next() % 200) as f64 - 100.0) / 100_000.0,
                    3 => (next() % 2) as f64,
                    _ => ((next() as i64) >> 20) as f64 / 1e6,
                })
                .collect();
            let precision = (next() % 8) as usize;
            spelling.spell(&values, precision, arc);
            let mut written = Vec::new();
            spelling.write(&mut written);
            let written = String::from_utf8(written).unwrap();
            let (expected, first, last_had_point) = reference_spelling(&values, precision, arc);
            assert_eq!(written, expected, "{values:?} {precision}");
            assert_eq!(spelling.length, expected.len());
            assert_eq!(spelling.first, first);
            assert_eq!(spelling.last_had_point, last_had_point);
        }
    }

    #[test]
    fn rounding_by_hand_matches_f64_round() {
        let mut state = 0xd1b5_4a32_d192_ed03u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let reference = |value: f64, precision: usize| {
            let scaled = (value * POW10[precision]).round();
            (scaled.abs() < EXACT_INTEGER_LIMIT).then_some(scaled as i64)
        };
        let mut values = vec![
            0.5,
            -0.5,
            1.5,
            -1.5,
            2.5,
            0.499_999_999_999_999_94,
            -0.499_999_999_999_999_94,
            4.0e15,
            -4.0e15,
            3.999_999_999_999_999e15,
            8.999_999_999_999_999e15,
            9.0e15,
            1e300,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -0.0,
            0.0,
        ];
        for _ in 0..200_000 {
            values.push(f64::from_bits(next()));
            values.push((next() as i64 >> (next() % 64)) as f64 / 2f64.powi((next() % 40) as i32));
            values.push(((next() % 2_000_001) as f64 - 1_000_000.0) / 2.0);
        }
        for value in values {
            for precision in 0..=12 {
                assert_eq!(
                    scaled(value, precision),
                    reference(value, precision),
                    "{value:e} {precision}"
                );
            }
        }
    }
}
