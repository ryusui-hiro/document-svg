//! A lossless ISO 10303-21 reader for SXF drawings.
//!
//! The mechanical STEP reader in [`crate::cad::step`] reads lines and keeps
//! only the curve entities it draws; strings lose their bytes and unknown
//! records are dropped. A drawing needs every record, every string byte and
//! every reference, so this reader keeps the whole exchange structure:
//! header records, simple and complex (external mapping) instances, typed
//! parameters, enumerations, lists and raw string bytes. String escapes are
//! decoded later by [`super::strings`], where the record they belong to is
//! known for the report.

use std::collections::HashMap;

use crate::error::{Error, Result};

/// Instances in one file.
pub(crate) const MAX_RECORDS: usize = 500_000;
/// Parameters across all instances, nested list members included.
pub(crate) const MAX_PARAMETERS: usize = 8_000_000;
/// List nesting inside one parameter.
pub(crate) const MAX_LIST_DEPTH: usize = 32;
/// Bytes of one string literal.
pub(crate) const MAX_STRING_BYTES: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Param {
    /// Raw string bytes: `''` is already one apostrophe and line breaks are
    /// removed; backslash escapes are kept for [`super::strings::decode`].
    Str(Vec<u8>),
    Int(i64),
    Real(f64),
    Enum(String),
    Ref(u64),
    List(Vec<Param>),
    Typed(String, Box<Param>),
    Unset,
    Derived,
    Binary(String),
}

impl Param {
    pub(crate) fn number(&self) -> Option<f64> {
        match self {
            Self::Int(value) => Some(*value as f64),
            Self::Real(value) => Some(*value),
            Self::Typed(_, inner) => inner.number(),
            _ => None,
        }
    }

    pub(crate) fn reference(&self) -> Option<u64> {
        match self {
            Self::Ref(id) => Some(*id),
            _ => None,
        }
    }

    pub(crate) fn list(&self) -> Option<&[Param]> {
        match self {
            Self::List(items) => Some(items),
            _ => None,
        }
    }

    pub(crate) fn enumeration(&self) -> Option<&str> {
        match self {
            Self::Enum(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn string(&self) -> Option<&[u8]> {
        match self {
            Self::Str(bytes) => Some(bytes),
            _ => None,
        }
    }
}

/// One partial entity record: an entity name and its own attributes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Record {
    pub(crate) name: String,
    pub(crate) params: Vec<Param>,
}

/// A data section instance: one record, or the partial records of a complex
/// instance in external mapping (`#1=(A() B(...));`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Instance {
    pub(crate) records: Vec<Record>,
    pub(crate) complex: bool,
}

impl Instance {
    /// The record of entity `name` (upper case), simple or partial.
    pub(crate) fn record(&self, name: &str) -> Option<&Record> {
        self.records.iter().find(|record| record.name == name)
    }

    pub(crate) fn has(&self, name: &str) -> bool {
        self.record(name).is_some()
    }

    /// The simple entity name, or the partial names joined with `+`.
    pub(crate) fn type_name(&self) -> String {
        if self.complex {
            let names: Vec<&str> = self.records.iter().map(|r| r.name.as_str()).collect();
            format!("({})", names.join(" "))
        } else {
            self.records
                .first()
                .map(|record| record.name.clone())
                .unwrap_or_default()
        }
    }

    /// The simple record, when the instance is not complex.
    pub(crate) fn simple(&self) -> Option<&Record> {
        if self.complex {
            None
        } else {
            self.records.first()
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Exchange {
    pub(crate) header: Vec<Record>,
    pub(crate) instances: HashMap<u64, Instance>,
    /// Instance ids in file order.
    pub(crate) order: Vec<u64>,
}

impl Exchange {
    pub(crate) fn header_record(&self, name: &str) -> Option<&Record> {
        self.header.iter().find(|record| record.name == name)
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    parameters: usize,
}

fn syntax(message: impl Into<String>, offset: usize) -> Error {
    Error::InvalidInput(format!(
        "Part 21 syntax error at byte {offset}: {}",
        message.into()
    ))
}

impl<'a> Parser<'a> {
    fn skip_space(&mut self) -> Result<()> {
        loop {
            while self
                .bytes
                .get(self.pos)
                .is_some_and(|byte| byte.is_ascii_whitespace())
            {
                self.pos += 1;
            }
            if self.bytes.get(self.pos) == Some(&b'/')
                && self.bytes.get(self.pos + 1) == Some(&b'*')
            {
                let start = self.pos;
                self.pos += 2;
                loop {
                    match self.bytes.get(self.pos) {
                        None => return Err(syntax("unterminated comment", start)),
                        Some(b'*') if self.bytes.get(self.pos + 1) == Some(&b'/') => {
                            self.pos += 2;
                            break;
                        }
                        Some(_) => self.pos += 1,
                    }
                }
                continue;
            }
            return Ok(());
        }
    }

    fn peek(&mut self) -> Result<Option<u8>> {
        self.skip_space()?;
        Ok(self.bytes.get(self.pos).copied())
    }

    fn expect(&mut self, byte: u8) -> Result<()> {
        match self.peek()? {
            Some(found) if found == byte => {
                self.pos += 1;
                Ok(())
            }
            Some(found) => Err(syntax(
                format!("expected '{}', found '{}'", byte as char, found as char),
                self.pos,
            )),
            None => Err(syntax(
                format!("expected '{}', found end of file", byte as char),
                self.pos,
            )),
        }
    }

    /// A keyword: standard (`LINE`) or user-defined (`!VENDOR_THING`).
    fn keyword(&mut self) -> Result<String> {
        self.skip_space()?;
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'!') {
            self.pos += 1;
        }
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
        {
            self.pos += 1;
        }
        if self.pos == start {
            return Err(syntax("expected a keyword", start));
        }
        Ok(String::from_utf8_lossy(&self.bytes[start..self.pos]).to_ascii_uppercase())
    }

    fn count(&mut self) -> Result<()> {
        self.parameters += 1;
        if self.parameters > MAX_PARAMETERS {
            return Err(Error::LimitExceeded(format!(
                "Part 21 file has more than {MAX_PARAMETERS} parameters"
            )));
        }
        Ok(())
    }

    fn parameter_list(&mut self, depth: usize) -> Result<Vec<Param>> {
        if depth > MAX_LIST_DEPTH {
            return Err(Error::LimitExceeded(format!(
                "Part 21 list nesting deeper than {MAX_LIST_DEPTH}"
            )));
        }
        self.expect(b'(')?;
        let mut params = Vec::new();
        if self.peek()? == Some(b')') {
            self.pos += 1;
            return Ok(params);
        }
        loop {
            params.push(self.parameter(depth)?);
            match self.peek()? {
                Some(b',') => self.pos += 1,
                Some(b')') => {
                    self.pos += 1;
                    return Ok(params);
                }
                Some(other) => {
                    return Err(syntax(
                        format!("expected ',' or ')', found '{}'", other as char),
                        self.pos,
                    ));
                }
                None => return Err(syntax("unterminated parameter list", self.pos)),
            }
        }
    }

    fn parameter(&mut self, depth: usize) -> Result<Param> {
        self.count()?;
        let start = self.pos;
        let Some(byte) = self.peek()? else {
            return Err(syntax("expected a parameter", start));
        };
        match byte {
            b'$' => {
                self.pos += 1;
                Ok(Param::Unset)
            }
            b'*' => {
                self.pos += 1;
                Ok(Param::Derived)
            }
            b'(' => Ok(Param::List(self.parameter_list(depth + 1)?)),
            b'\'' => self.string().map(Param::Str),
            b'"' => {
                self.pos += 1;
                let begin = self.pos;
                while self.bytes.get(self.pos).is_some_and(|b| *b != b'"') {
                    self.pos += 1;
                }
                if self.bytes.get(self.pos).is_none() {
                    return Err(syntax("unterminated binary", begin));
                }
                let value = String::from_utf8_lossy(&self.bytes[begin..self.pos]).into_owned();
                self.pos += 1;
                Ok(Param::Binary(value))
            }
            b'.' => {
                self.pos += 1;
                let begin = self.pos;
                while self
                    .bytes
                    .get(self.pos)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
                {
                    self.pos += 1;
                }
                if self.bytes.get(self.pos) != Some(&b'.') {
                    return Err(syntax("unterminated enumeration", begin));
                }
                let value =
                    String::from_utf8_lossy(&self.bytes[begin..self.pos]).to_ascii_uppercase();
                self.pos += 1;
                Ok(Param::Enum(value))
            }
            b'#' => {
                self.pos += 1;
                let id = self.digits()?;
                Ok(Param::Ref(id))
            }
            b'+' | b'-' | b'0'..=b'9' => self.number(),
            b'!' | b'A'..=b'Z' | b'a'..=b'z' => {
                let name = self.keyword()?;
                let mut inner = self.parameter_list(depth + 1)?;
                if inner.len() != 1 {
                    return Err(syntax(
                        format!("typed parameter {name} must hold one value"),
                        start,
                    ));
                }
                Ok(Param::Typed(name, Box::new(inner.remove(0))))
            }
            other => Err(syntax(
                format!("unexpected '{}' in a parameter", other as char),
                start,
            )),
        }
    }

    fn digits(&mut self) -> Result<u64> {
        let start = self.pos;
        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| syntax("expected an instance number", start))
    }

    fn number(&mut self) -> Result<Param> {
        let start = self.pos;
        if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
            self.pos += 1;
        }
        let mut real = false;
        while let Some(byte) = self.bytes.get(self.pos) {
            match byte {
                b'0'..=b'9' => {}
                b'.' => real = true,
                b'E' | b'e' => {
                    real = true;
                    if matches!(self.bytes.get(self.pos + 1), Some(b'+' | b'-')) {
                        self.pos += 1;
                    }
                }
                _ => break,
            }
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).unwrap_or("");
        let parsed = if real {
            // `1.` and `1.E3` are Part 21 reals; Rust wants a digit after
            // the point.
            let fixed = text.replace(".E", ".0E").replace(".e", ".0e");
            let fixed = if fixed.ends_with('.') {
                format!("{fixed}0")
            } else {
                fixed
            };
            fixed.parse::<f64>().ok().map(Param::Real)
        } else {
            text.parse::<i64>().ok().map(Param::Int)
        };
        match parsed {
            Some(Param::Real(value)) if !value.is_finite() => {
                Err(syntax(format!("number {text} is not finite"), start))
            }
            Some(param) => Ok(param),
            None => Err(syntax(format!("malformed number {text:?}"), start)),
        }
    }

    fn string(&mut self) -> Result<Vec<u8>> {
        let start = self.pos;
        self.pos += 1;
        let mut value = Vec::new();
        loop {
            match self.bytes.get(self.pos) {
                None => return Err(syntax("unterminated string", start)),
                Some(b'\'') if self.bytes.get(self.pos + 1) == Some(&b'\'') => {
                    value.push(b'\'');
                    self.pos += 2;
                }
                Some(b'\'') => {
                    self.pos += 1;
                    return Ok(value);
                }
                // Line breaks inside a string are layout, not content.
                Some(b'\r' | b'\n') => self.pos += 1,
                Some(byte) => {
                    value.push(*byte);
                    self.pos += 1;
                }
            }
            if value.len() > MAX_STRING_BYTES {
                return Err(Error::LimitExceeded(format!(
                    "Part 21 string longer than {MAX_STRING_BYTES} bytes"
                )));
            }
        }
    }

    fn record(&mut self) -> Result<Record> {
        let name = self.keyword()?;
        let params = self.parameter_list(0)?;
        Ok(Record { name, params })
    }

    fn section_keyword(&mut self) -> Result<String> {
        self.skip_space()?;
        let start = self.pos;
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
        {
            self.pos += 1;
        }
        Ok(String::from_utf8_lossy(&self.bytes[start..self.pos]).to_ascii_uppercase())
    }
}

/// Reads a whole exchange structure. Anything that is not well-formed Part
/// 21 is an error: a drawing with a broken record is not previewed.
pub(crate) fn parse(bytes: &[u8]) -> Result<Exchange> {
    let mut parser = Parser {
        bytes,
        pos: 0,
        parameters: 0,
    };
    if parser.section_keyword()? != "ISO-10303-21" {
        return Err(syntax("missing ISO-10303-21 start", parser.pos));
    }
    parser.expect(b';')?;
    if parser.section_keyword()? != "HEADER" {
        return Err(syntax("missing HEADER section", parser.pos));
    }
    parser.expect(b';')?;
    let mut exchange = Exchange::default();
    loop {
        let save = parser.pos;
        let keyword = parser.keyword()?;
        if keyword == "ENDSEC" {
            parser.expect(b';')?;
            break;
        }
        parser.pos = save;
        let record = parser.record()?;
        parser.expect(b';')?;
        exchange.header.push(record);
    }
    loop {
        let keyword = parser.section_keyword()?;
        match keyword.as_str() {
            "END-ISO-10303-21" => {
                parser.expect(b';')?;
                break;
            }
            "DATA" => {
                // Edition 3 allows a named data section: `DATA('name',(schema));`
                if parser.peek()? == Some(b'(') {
                    parser.parameter_list(0)?;
                }
                parser.expect(b';')?;
                data_section(&mut parser, &mut exchange)?;
            }
            "ANCHOR" | "REFERENCE" | "SIGNATURE" => {
                return Err(Error::Unsupported(format!(
                    "Part 21 {keyword} sections (edition 3) are not read"
                )));
            }
            "" => return Err(syntax("missing END-ISO-10303-21", parser.pos)),
            other => return Err(syntax(format!("unexpected section {other}"), parser.pos)),
        }
    }
    Ok(exchange)
}

fn data_section(parser: &mut Parser<'_>, exchange: &mut Exchange) -> Result<()> {
    loop {
        let start = parser.pos;
        match parser.peek()? {
            Some(b'#') => {
                parser.pos += 1;
                let id = parser.digits()?;
                parser.expect(b'=')?;
                let instance = if parser.peek()? == Some(b'(') {
                    parser.pos += 1;
                    let mut records = Vec::new();
                    while parser.peek()? != Some(b')') {
                        records.push(parser.record()?);
                    }
                    parser.pos += 1;
                    if records.is_empty() {
                        return Err(syntax(format!("#{id} is an empty complex instance"), start));
                    }
                    Instance {
                        records,
                        complex: true,
                    }
                } else {
                    Instance {
                        records: vec![parser.record()?],
                        complex: false,
                    }
                };
                parser.expect(b';')?;
                if exchange.instances.len() >= MAX_RECORDS {
                    return Err(Error::LimitExceeded(format!(
                        "Part 21 file has more than {MAX_RECORDS} instances"
                    )));
                }
                if exchange.instances.insert(id, instance).is_some() {
                    return Err(syntax(format!("instance #{id} is defined twice"), start));
                }
                exchange.order.push(id);
            }
            Some(_) => {
                let keyword = parser.section_keyword()?;
                if keyword == "ENDSEC" {
                    parser.expect(b';')?;
                    return Ok(());
                }
                return Err(syntax(
                    format!("expected an instance or ENDSEC, found {keyword:?}"),
                    start,
                ));
            }
            None => return Err(syntax("unterminated DATA section", start)),
        }
    }
}

/// Every schema identifier FILE_SCHEMA names, upper case, without the
/// object identifier in braces.
pub(crate) fn schema_names(exchange: &Exchange) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(record) = exchange.header_record("FILE_SCHEMA")
        && let Some(list) = record.params.first().and_then(Param::list)
    {
        for item in list {
            if let Some(bytes) = item.string() {
                let text = String::from_utf8_lossy(bytes);
                if let Some(name) = text
                    .split(|c: char| c.is_whitespace() || c == '{')
                    .find(|token| !token.is_empty())
                {
                    names.push(name.to_ascii_uppercase());
                }
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_strings_typed_values_and_complex_instances() {
        let source = b"ISO-10303-21;\nHEADER;\nFILE_SCHEMA(('ASSOCIATIVE_DRAUGHTING { 1 0 10303 202 }'));\nENDSEC;\nDATA;\n#1=TEXT('It''s \\X2\\5E73\\X0\\',(1.,-2.5E1,3),.T.,$,*,POSITIVE_LENGTH_MEASURE(0.35));\n/* c */ #2=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\nENDSEC;\nEND-ISO-10303-21;\n";
        let exchange = parse(source).unwrap();
        assert_eq!(schema_names(&exchange), vec!["ASSOCIATIVE_DRAUGHTING"]);
        let text = exchange.instances[&1].simple().unwrap();
        assert_eq!(
            text.params[0],
            Param::Str(b"It's \\X2\\5E73\\X0\\".to_vec())
        );
        assert_eq!(
            text.params[1],
            Param::List(vec![Param::Real(1.0), Param::Real(-25.0), Param::Int(3)])
        );
        assert_eq!(text.params[2], Param::Enum("T".into()));
        assert_eq!(text.params[3], Param::Unset);
        assert_eq!(text.params[4], Param::Derived);
        assert_eq!(text.params[5].number(), Some(0.35));
        let unit = &exchange.instances[&2];
        assert!(unit.complex && unit.has("SI_UNIT") && unit.has("LENGTH_UNIT"));
        assert_eq!(exchange.order, vec![1, 2]);
    }

    #[test]
    fn malformed_records_and_duplicates_are_errors() {
        let head = "ISO-10303-21;HEADER;FILE_SCHEMA(('X'));ENDSEC;DATA;";
        for body in [
            "#1=A('x);ENDSEC;END-ISO-10303-21;",
            "#1=A(1);#1=A(2);ENDSEC;END-ISO-10303-21;",
            "#1=A(1 2);ENDSEC;END-ISO-10303-21;",
            "#1=A(1);",
        ] {
            assert!(parse(format!("{head}{body}").as_bytes()).is_err(), "{body}");
        }
    }

    #[test]
    fn list_nesting_is_bounded() {
        let deep = format!(
            "ISO-10303-21;HEADER;ENDSEC;DATA;#1=A({}1{});ENDSEC;END-ISO-10303-21;",
            "(".repeat(64),
            ")".repeat(64)
        );
        assert!(matches!(
            parse(deep.as_bytes()),
            Err(Error::LimitExceeded(_))
        ));
    }
}
