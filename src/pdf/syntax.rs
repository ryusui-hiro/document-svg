//! Reading PDF objects from bytes (ISO 32000-1 7.2 and 7.3), leniently:
//! what a damaged or careless file leaves out is skipped or taken as the
//! empty value, so that one bad token costs that token and not the rest of
//! the page. Used for content streams, for the dictionaries of inline
//! images and for the objects of files whose structure is broken.

use lopdf::content::Operation;
use lopdf::{Dictionary, Object, StringFormat};

/// Brackets nested deeper than this are passed over.
pub(super) const MAX_DEPTH: usize = 100;

fn is_white(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

fn is_regular(byte: u8) -> bool {
    !is_white(byte) && !is_delimiter(byte)
}

/// One thing read from the data.
#[derive(Debug, PartialEq)]
pub(super) enum Token<'a> {
    Object(Object),
    /// Anything that is not an object: an operator, `obj`, `stream`.
    Word(&'a [u8]),
    /// A bracket that closes nothing.
    Stray,
}

/// A position in PDF data.
pub(super) struct Syntax<'a> {
    data: &'a [u8],
    pub(super) position: usize,
    /// Whether `12 0 R` is a reference. In a content stream it is not.
    references: bool,
    /// Whether something was nested deeper than is read.
    too_deep: bool,
}

impl<'a> Syntax<'a> {
    /// Reads objects of a file, where references may appear.
    pub(super) fn of_file(data: &'a [u8], position: usize) -> Self {
        Self {
            data,
            position,
            references: true,
            too_deep: false,
        }
    }

    /// Reads a content stream, which has no references.
    pub(super) fn of_content(data: &'a [u8]) -> Self {
        Self {
            data,
            position: 0,
            references: false,
            too_deep: false,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.position).copied()
    }

    /// Passes white space and comments.
    pub(super) fn skip_white(&mut self) {
        while let Some(byte) = self.peek() {
            if is_white(byte) {
                self.position += 1;
            } else if byte == b'%' {
                while self
                    .peek()
                    .is_some_and(|byte| !matches!(byte, b'\r' | b'\n'))
                {
                    self.position += 1;
                }
            } else {
                break;
            }
        }
    }

    pub(super) fn next(&mut self) -> Option<Token<'a>> {
        self.token(0)
    }

    /// The next object, or `None` when something else comes next.
    pub(super) fn object(&mut self) -> Option<Object> {
        let start = self.position;
        match self.next() {
            Some(Token::Object(object)) => Some(object),
            _ => {
                self.position = start;
                None
            }
        }
    }

    fn token(&mut self, depth: usize) -> Option<Token<'a>> {
        self.skip_white();
        let byte = self.peek()?;
        Some(match byte {
            b'/' => Token::Object(Object::Name(self.name())),
            b'(' => Token::Object(self.literal_string()),
            b'<' if self.data.get(self.position + 1) == Some(&b'<') => {
                self.position += 2;
                if depth >= MAX_DEPTH {
                    self.too_deep = true;
                    return Some(Token::Stray);
                }
                Token::Object(self.dictionary(depth + 1))
            }
            b'<' => Token::Object(self.hexadecimal_string()),
            b'[' => {
                self.position += 1;
                if depth >= MAX_DEPTH {
                    self.too_deep = true;
                    return Some(Token::Stray);
                }
                Token::Object(self.array(depth + 1))
            }
            b'>' if self.data.get(self.position + 1) == Some(&b'>') => {
                self.position += 2;
                Token::Stray
            }
            b']' | b')' | b'>' | b'{' | b'}' => {
                self.position += 1;
                Token::Stray
            }
            b'0'..=b'9' | b'+' | b'-' | b'.' => Token::Object(self.number()),
            _ => {
                let start = self.position;
                while self.peek().is_some_and(is_regular) {
                    self.position += 1;
                }
                match &self.data[start..self.position] {
                    b"true" => Token::Object(Object::Boolean(true)),
                    b"false" => Token::Object(Object::Boolean(false)),
                    b"null" => Token::Object(Object::Null),
                    word => Token::Word(word),
                }
            }
        })
    }

    /// A number. A sign or a point alone is zero, as other viewers read it,
    /// and what follows a second sign or point is dropped.
    fn number(&mut self) -> Object {
        let start = self.position;
        let mut negative = false;
        while let Some(sign @ (b'+' | b'-')) = self.peek() {
            negative |= sign == b'-';
            self.position += 1;
        }
        let digits_start = self.position;
        let mut digits = String::new();
        let mut fraction = false;
        let mut dropped = false;
        while let Some(byte) = self.peek() {
            match byte {
                b'0'..=b'9' if !dropped => digits.push(byte as char),
                b'0'..=b'9' => {}
                b'.' if !fraction && !dropped => {
                    fraction = true;
                    digits.push('.');
                }
                b'.' | b'-' | b'+' => dropped = true,
                _ => break,
            }
            self.position += 1;
        }
        // `1.5e-3`, which the standard does not allow, is written all the
        // same. No operator is an `e` in front of a digit or a sign.
        if matches!(self.peek(), Some(b'e' | b'E')) && self.position > digits_start {
            let mut end = self.position + 1;
            if matches!(self.data.get(end), Some(b'+' | b'-')) {
                end += 1;
            }
            let exponent = end;
            while self.data.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
            if end > exponent {
                digits.push_str(&String::from_utf8_lossy(&self.data[self.position..end]));
                fraction = true;
                self.position = end;
            }
        }
        debug_assert!(self.position > start);
        if !fraction {
            if digits.is_empty() {
                return Object::Integer(0);
            }
            if let Ok(value) = digits.parse::<i64>() {
                return Object::Integer(if negative { -value } else { value });
            }
        }
        let value = digits.parse::<f32>().unwrap_or(0.0);
        let value = if value.is_finite() { value } else { f32::MAX };
        Object::Real(if negative { -value } else { value })
    }

    fn name(&mut self) -> Vec<u8> {
        self.position += 1;
        let mut name = Vec::new();
        while let Some(byte) = self.peek().filter(|byte| is_regular(*byte)) {
            self.position += 1;
            if byte == b'#'
                && let Some(value) = self
                    .data
                    .get(self.position..self.position + 2)
                    .and_then(|pair| std::str::from_utf8(pair).ok())
                    .filter(|pair| pair.bytes().all(|digit| digit.is_ascii_hexdigit()))
                    .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            {
                name.push(value);
                self.position += 2;
            } else {
                name.push(byte);
            }
        }
        name
    }

    fn literal_string(&mut self) -> Object {
        self.position += 1;
        let mut bytes = Vec::new();
        let mut depth = 1usize;
        while let Some(byte) = self.peek() {
            self.position += 1;
            match byte {
                b'(' => {
                    depth += 1;
                    bytes.push(byte);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    bytes.push(byte);
                }
                b'\\' => {
                    let Some(escaped) = self.peek() else {
                        break;
                    };
                    self.position += 1;
                    match escaped {
                        b'n' => bytes.push(b'\n'),
                        b'r' => bytes.push(b'\r'),
                        b't' => bytes.push(b'\t'),
                        b'b' => bytes.push(8),
                        b'f' => bytes.push(12),
                        b'0'..=b'7' => {
                            let mut value = u32::from(escaped - b'0');
                            for _ in 0..2 {
                                let Some(digit @ b'0'..=b'7') = self.peek() else {
                                    break;
                                };
                                value = value * 8 + u32::from(digit - b'0');
                                self.position += 1;
                            }
                            // High-order overflow is ignored (7.3.4.2).
                            bytes.push(value as u8);
                        }
                        // An escaped line end continues the string.
                        b'\r' => {
                            if self.peek() == Some(b'\n') {
                                self.position += 1;
                            }
                        }
                        b'\n' => {}
                        other => bytes.push(other),
                    }
                }
                // Any line end inside a string is a line feed.
                b'\r' => {
                    if self.peek() == Some(b'\n') {
                        self.position += 1;
                    }
                    bytes.push(b'\n');
                }
                _ => bytes.push(byte),
            }
        }
        Object::String(bytes, StringFormat::Literal)
    }

    fn hexadecimal_string(&mut self) -> Object {
        self.position += 1;
        let mut bytes = Vec::new();
        let mut high = None;
        while let Some(byte) = self.peek() {
            self.position += 1;
            if byte == b'>' {
                break;
            }
            let Some(digit) = (byte as char).to_digit(16) else {
                continue;
            };
            let digit = digit as u8;
            match high.take() {
                Some(high) => bytes.push(high << 4 | digit),
                None => high = Some(digit),
            }
        }
        if let Some(high) = high {
            bytes.push(high << 4);
        }
        Object::String(bytes, StringFormat::Hexadecimal)
    }

    /// The items up to `]`. An operator written among them is left out. When
    /// the bracket is never closed, the array ends at the first operator.
    fn array(&mut self, depth: usize) -> Object {
        let mut items = Vec::new();
        let mut first_word = None;
        loop {
            self.skip_white();
            if self.peek() == Some(b']') {
                self.position += 1;
                return Object::Array(items);
            }
            let start = self.position;
            let word = match self.token(depth) {
                None => {
                    if let Some((position, count)) = first_word {
                        self.position = position;
                        items.truncate(count);
                    }
                    return Object::Array(items);
                }
                Some(Token::Object(object)) => {
                    items.push(object);
                    continue;
                }
                Some(Token::Stray) => {
                    // `[ 1 2 3 >>`: the dictionary around the array ends.
                    if self.references && self.data[start] == b'>' {
                        self.position = start;
                        return Object::Array(items);
                    }
                    continue;
                }
                Some(Token::Word(word)) => word,
            };
            if self.references {
                if word == b"R" {
                    self.reference(&mut items);
                } else if matches!(word, b"endobj" | b"stream" | b"endstream") {
                    self.position = start;
                    return Object::Array(items);
                }
            } else {
                first_word.get_or_insert((start, items.len()));
            }
        }
    }

    /// Turns the last two items into the reference that `R` makes of them.
    fn reference(&self, items: &mut Vec<Object>) {
        if let [.., Object::Integer(number), Object::Integer(generation)] = items[..]
            && let Ok(number) = u32::try_from(number)
        {
            // Generations past 65,535 are damage; objects are found by number.
            let generation = u16::try_from(generation).unwrap_or(0);
            items.truncate(items.len() - 2);
            items.push(Object::Reference((number, generation)));
        }
    }

    fn dictionary(&mut self, depth: usize) -> Object {
        let mut dictionary = Dictionary::new();
        let mut key: Option<Vec<u8>> = None;
        let mut values: Vec<Object> = Vec::new();
        let mut finish = |key: &mut Option<Vec<u8>>, values: &mut Vec<Object>| {
            if let Some(key) = key.take() {
                let value = values.drain(..).next().unwrap_or(Object::Null);
                dictionary.set(key, value);
            }
            values.clear();
        };
        loop {
            self.skip_white();
            let start = self.position;
            match self.token(depth) {
                None => break,
                Some(Token::Stray) if self.data[start] == b'>' => break,
                Some(Token::Stray) => {}
                // A name is the next key, unless a key still waits for its
                // value.
                Some(Token::Object(Object::Name(name))) => {
                    if key.is_some() && values.is_empty() {
                        values.push(Object::Name(name));
                    } else {
                        finish(&mut key, &mut values);
                        key = Some(name);
                    }
                }
                Some(Token::Object(object)) => values.push(object),
                Some(Token::Word(word)) => {
                    if self.references && word == b"R" {
                        self.reference(&mut values);
                    } else if matches!(word, b"endobj" | b"stream" | b"endstream") {
                        self.position = start;
                        break;
                    }
                }
            }
        }
        finish(&mut key, &mut values);
        Object::Dictionary(dictionary)
    }
}

/// The operators of a content stream (ISO 32000-1 Annex A).
fn is_operator(word: &[u8]) -> bool {
    matches!(
        word,
        b"b" | b"B"
            | b"b*"
            | b"B*"
            | b"BDC"
            | b"BI"
            | b"BMC"
            | b"BT"
            | b"BX"
            | b"c"
            | b"cm"
            | b"CS"
            | b"cs"
            | b"d"
            | b"d0"
            | b"d1"
            | b"Do"
            | b"DP"
            | b"EI"
            | b"EMC"
            | b"ET"
            | b"EX"
            | b"f"
            | b"F"
            | b"f*"
            | b"G"
            | b"g"
            | b"gs"
            | b"h"
            | b"i"
            | b"ID"
            | b"j"
            | b"J"
            | b"K"
            | b"k"
            | b"l"
            | b"m"
            | b"M"
            | b"MP"
            | b"n"
            | b"q"
            | b"Q"
            | b"re"
            | b"RG"
            | b"rg"
            | b"ri"
            | b"s"
            | b"S"
            | b"SC"
            | b"sc"
            | b"SCN"
            | b"scn"
            | b"sh"
            | b"T*"
            | b"Tc"
            | b"Td"
            | b"TD"
            | b"Tf"
            | b"Tj"
            | b"TJ"
            | b"TL"
            | b"Tm"
            | b"Tr"
            | b"Ts"
            | b"Tw"
            | b"Tz"
            | b"v"
            | b"w"
            | b"W"
            | b"W*"
            | b"y"
            | b"'"
            | b"\""
    )
}

/// How many bytes at the start of an unknown word are operators run
/// together (`Qq`, `ETBT`) or an operator that a number follows (`re10`).
fn leading_operator(word: &[u8]) -> Option<usize> {
    (1..word.len().min(4)).rev().find(|length| {
        let (operator, rest) = word.split_at(*length);
        is_operator(operator)
            && (matches!(rest[0], b'0'..=b'9' | b'-' | b'.')
                || is_operator(rest)
                || leading_operator(rest).is_some())
    })
}

/// The operations of a piece of a content stream, and whether some of its
/// arrays or dictionaries were nested too deeply to read.
pub(super) fn operations(data: &[u8]) -> (Vec<Operation>, bool) {
    let mut syntax = Syntax::of_content(data);
    let mut operations = Vec::new();
    let mut operands = Vec::new();
    loop {
        match syntax.next() {
            None => break,
            Some(Token::Stray) => {}
            Some(Token::Object(object)) => operands.push(object),
            Some(Token::Word(word)) => {
                // Long words are junk; do not search them again and again.
                let length = if is_operator(word) || word.len() > 12 {
                    word.len()
                } else {
                    leading_operator(word).unwrap_or(word.len())
                };
                syntax.position -= word.len() - length;
                operations.push(Operation {
                    operator: String::from_utf8_lossy(&word[..length]).into_owned(),
                    operands: std::mem::take(&mut operands),
                });
            }
        }
    }
    (operations, syntax.too_deep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(content: &str) -> Vec<(String, String)> {
        operations(content.as_bytes())
            .0
            .into_iter()
            .map(|operation| {
                let operands = operation
                    .operands
                    .iter()
                    .map(|operand| format!("{operand:?}"))
                    .collect::<Vec<_>>();
                (operation.operator, operands.join(" "))
            })
            .collect()
    }

    fn numbers(content: &str) -> Vec<f32> {
        operations(content.as_bytes())
            .0
            .iter()
            .flat_map(|operation| &operation.operands)
            .map(|operand| operand.as_float().expect("a number"))
            .collect()
    }

    #[test]
    fn numbers_written_carelessly_still_count() {
        assert_eq!(
            numbers("- .  -.5 --3 4. +7 cm"),
            [0.0, 0.0, -0.5, -3.0, 4.0, 7.0]
        );
        assert_eq!(numbers("1.5e-1 12-34 1.2.3 rg"), [0.15, 12.0, 1.2]);
        assert_eq!(numbers("99999999999999999999 w"), [1e20]);
    }

    #[test]
    fn operators_run_together_are_told_apart() {
        let names = |content| {
            read(content)
                .into_iter()
                .map(|(operator, _)| operator)
                .collect::<Vec<_>>()
        };
        assert_eq!(names("QqBT ETQ"), ["Q", "q", "BT", "ET", "Q"]);
        assert_eq!(names("0 0 10 10 re10 w f"), ["re", "w", "f"]);
        assert_eq!(names("1 0 0 1 2 3cm d0 1 2 d1"), ["cm", "d0", "d1"]);
        // An operator nobody knows stays whole.
        assert_eq!(names("foo Tq scnx"), ["foo", "Tq", "scnx"]);
    }

    #[test]
    fn an_operator_inside_an_array_does_not_end_the_text() {
        let found = operations(b"[(a) 0 Tc -250 (b)] TJ ET").0;
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].operator, "TJ");
        assert_eq!(found[0].operands[0].as_array().expect("array").len(), 4);
    }

    #[test]
    fn an_array_that_never_ends_stops_at_the_first_operator() {
        let found = operations(b"[(a) -250 (b) TJ 1 0 0 rg").0;
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].operator, "TJ");
        assert_eq!(found[0].operands[0].as_array().expect("array").len(), 3);
        assert_eq!(found[1].operator, "rg");
    }

    #[test]
    fn strings_keep_their_escapes_and_brackets() {
        let mut syntax = Syntax::of_content(b"(a\\(b(c)\\051\\\r\nd\\7) <48 656C6C 6F7> /A#20B#zz");
        let bytes = |object: Option<Object>| {
            object.and_then(|value| value.as_str().map(<[u8]>::to_vec).ok())
        };
        assert_eq!(bytes(syntax.object()).expect("string"), b"a(b(c))d\x07");
        assert_eq!(bytes(syntax.object()).expect("string"), b"Hellop");
        assert_eq!(syntax.object(), Some(Object::Name(b"A B#zz".to_vec())));
    }

    #[test]
    fn dictionaries_survive_missing_and_extra_values() {
        let mut syntax = Syntax::of_file(
            b"<< /A /B /C 1 0 R /D [2 0 R 3] /E 4 5 /F << /G true >> /H >>",
            0,
        );
        let Some(Object::Dictionary(found)) = syntax.object() else {
            panic!("a dictionary");
        };
        assert_eq!(found.get(b"A").and_then(Object::as_name).expect("A"), b"B");
        assert_eq!(
            found.get(b"C").and_then(Object::as_reference).expect("C"),
            (1, 0)
        );
        assert_eq!(
            found.get(b"D").and_then(Object::as_array).expect("D").len(),
            2
        );
        assert_eq!(found.get(b"E").and_then(Object::as_i64).expect("E"), 4);
        assert!(found.get(b"F").and_then(Object::as_dict).is_ok());
        assert!(found.get(b"H").expect("H").is_null());
    }

    #[test]
    fn deep_nesting_is_cut_off() {
        let mut data = vec![b'['; 5_000];
        data.extend(vec![b']'; 5_000]);
        let mut syntax = Syntax::of_content(&data[..]);
        assert!(syntax.object().is_some());
    }
}
