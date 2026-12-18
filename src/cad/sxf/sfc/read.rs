//! The SFC physical file: a Part 21 exchange structure whose DATA section
//! carries SXF features as comments,
//!
//! ```text
//! /*SXF
//! #10 = line_feature('1','1','1','4','10.0','10.0','410.0','10.0')
//! SXF*/
//! ```
//!
//! The Part 21 frame and header are read with [`super::super::part21`]; this
//! module only finds the feature comments after `DATA;` and splits each into
//! `#id = name(arguments)`. Arguments are kept as written: SFC writes most
//! values as quoted strings, and the builder reads numbers out of them.

use std::collections::HashSet;

use crate::error::{Error, Result};

/// Features read from one file.
pub(crate) const MAX_FEATURES: usize = 500_000;
/// Bytes of one quoted argument.
const MAX_ARGUMENT_BYTES: usize = 1 << 20;
/// Nesting of parenthesised argument lists.
const MAX_LIST_DEPTH: usize = 8;
/// Arguments of all features, list items included (the P21 parameter bound).
const MAX_ARGUMENTS: usize = 8_000_000;

/// One argument of a feature, as written.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Arg {
    /// Raw bytes between the quotes, `''` already one apostrophe and line
    /// breaks removed. SFC strings are Shift_JIS.
    Str(Vec<u8>),
    /// Backslash-quoted SFC text, decoded from Shift_JIS once at input.
    Text(String),
    Number(f64),
    List(Vec<Arg>),
    /// `$`, `*`, an enumeration or anything else that is not a value.
    Other(String),
}

impl Arg {
    /// A number written bare or inside quotes.
    pub(crate) fn number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            Self::Str(bytes) => std::str::from_utf8(bytes)
                .ok()
                .and_then(|text| text.trim().parse::<f64>().ok()),
            _ => None,
        }
        .filter(|value| value.is_finite())
    }

    /// The numbers of a list, written as `(1.0,2.0)`, `('1.0','2.0')` or a
    /// quoted `'(1.0,2.0)'` / `'1.0,2.0'`.
    pub(crate) fn numbers(&self) -> Option<Vec<f64>> {
        match self {
            Self::List(items) => items.iter().map(Arg::number).collect(),
            Self::Str(bytes) => {
                let text = std::str::from_utf8(bytes).ok()?.trim();
                let text = text
                    .strip_prefix('(')
                    .and_then(|rest| rest.strip_suffix(')'))
                    .unwrap_or(text);
                if text.trim().is_empty() {
                    return Some(Vec::new());
                }
                text.split(',')
                    .map(|part| part.trim().parse::<f64>().ok().filter(|v| v.is_finite()))
                    .collect()
            }
            _ => None,
        }
    }

    pub(crate) fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Str(bytes) => Some(bytes),
            Self::Text(text) => Some(text.as_bytes()),
            _ => None,
        }
    }
}

/// `#id = name(arguments)` from one feature comment.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Feature {
    pub(crate) id: u64,
    /// Lower case, as SFC writes it.
    pub(crate) name: String,
    pub(crate) args: Vec<Arg>,
}

fn syntax(message: impl Into<String>, offset: usize) -> Error {
    Error::InvalidInput(format!(
        "SFC feature comment syntax error at byte {offset}: {}",
        message.into()
    ))
}

/// Every feature comment after the first top-level `DATA` keyword, in file
/// order. Mismatched SXF markers, malformed features and repeated ids
/// are errors.
pub(crate) fn features(bytes: &[u8]) -> Result<Vec<Feature>> {
    let mut features = Vec::new();
    let mut ids = HashSet::new();
    let mut pos = 0;
    let mut in_data = false;
    let mut arguments = 0;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\'' => {
                pos += 1;
                while pos < bytes.len() {
                    if bytes[pos] == b'\'' {
                        if bytes.get(pos + 1) == Some(&b'\'') {
                            pos += 2;
                            continue;
                        }
                        break;
                    }
                    pos += 1;
                }
                pos += 1;
            }
            b'/' if bytes.get(pos + 1) == Some(&b'*') => {
                let start = pos;
                let end = find(bytes, pos + 2, b"*/")
                    .ok_or_else(|| syntax("unterminated comment", start))?;
                let body = &bytes[start + 2..end];
                if in_data && body.starts_with(b"SXF") {
                    // MLIT SFC appendix §1-1-1: match the longest
                    // opening marker first and require the same closing tag.
                    let marker = ["SXF3.1", "SXF3", "SXF"]
                        .into_iter()
                        .find(|tag| body.starts_with(tag.as_bytes()))
                        .expect("SXF prefix checked above");
                    let inner = body[marker.len()..]
                        .strip_suffix(marker.as_bytes())
                        .ok_or_else(|| {
                            syntax(format!("a feature comment must end with {marker}*/"), start)
                        })?;
                    let mut reader = Reader {
                        bytes: inner,
                        pos: 0,
                        arguments: &mut arguments,
                        base: start + 2 + marker.len(),
                    };
                    while let Some(feature) = reader.feature()? {
                        if !ids.insert(feature.id) {
                            return Err(syntax(
                                format!("feature #{} is defined twice", feature.id),
                                start,
                            ));
                        }
                        if features.len() >= MAX_FEATURES {
                            return Err(Error::LimitExceeded(format!(
                                "SFC file has more than {MAX_FEATURES} features"
                            )));
                        }
                        features.push(feature);
                    }
                }
                pos = end + 2;
            }
            b'D' if !in_data
                && bytes[pos..].starts_with(b"DATA")
                && (pos == 0 || !is_word(bytes[pos - 1]))
                && !bytes.get(pos + 4).copied().is_some_and(is_word) =>
            {
                in_data = true;
                pos += 4;
            }
            _ => pos += 1,
        }
    }
    Ok(features)
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| from + offset)
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
    /// Arguments read so far in the whole file.
    arguments: &'a mut usize,
    /// Offset of `bytes` in the file, for messages.
    base: usize,
}

impl Reader<'_> {
    fn skip(&mut self) {
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b';')
        {
            self.pos += 1;
        }
    }

    fn here(&self) -> usize {
        self.base + self.pos
    }

    fn feature(&mut self) -> Result<Option<Feature>> {
        self.skip();
        let Some(&first) = self.bytes.get(self.pos) else {
            return Ok(None);
        };
        if first != b'#' {
            return Err(syntax("expected #id = feature(...)", self.here()));
        }
        self.pos += 1;
        let start = self.pos;
        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        let id = std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()
            .and_then(|digits| digits.parse::<u64>().ok())
            .ok_or_else(|| syntax("expected a feature id after #", self.here()))?;
        self.skip();
        if self.bytes.get(self.pos) != Some(&b'=') {
            return Err(syntax(format!("expected = after #{id}"), self.here()));
        }
        self.pos += 1;
        self.skip();
        let start = self.pos;
        while self.bytes.get(self.pos).copied().is_some_and(is_word) {
            self.pos += 1;
        }
        if start == self.pos {
            return Err(syntax(
                format!("expected a feature name for #{id}"),
                self.here(),
            ));
        }
        let name = String::from_utf8_lossy(&self.bytes[start..self.pos]).to_ascii_lowercase();
        self.skip();
        if self.bytes.get(self.pos) != Some(&b'(') {
            return Err(syntax(format!("expected ( after {name}"), self.here()));
        }
        let args = self.list(0)?;
        Ok(Some(Feature { id, name, args }))
    }

    /// A parenthesised list; `pos` is on the opening parenthesis.
    fn list(&mut self, depth: usize) -> Result<Vec<Arg>> {
        if depth >= MAX_LIST_DEPTH {
            return Err(Error::LimitExceeded(format!(
                "SFC arguments nested deeper than {MAX_LIST_DEPTH}"
            )));
        }
        let open = self.here();
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_blank();
            match self.bytes.get(self.pos) {
                None => return Err(syntax("unterminated argument list", open)),
                Some(b')') => {
                    self.pos += 1;
                    return Ok(items);
                }
                Some(b',') if !items.is_empty() => {
                    self.pos += 1;
                    self.skip_blank();
                    items.push(self.argument(depth)?);
                }
                Some(_) if items.is_empty() => items.push(self.argument(depth)?),
                Some(_) => return Err(syntax("expected , or )", self.here())),
            }
        }
    }

    fn skip_blank(&mut self) {
        while self
            .bytes
            .get(self.pos)
            .is_some_and(u8::is_ascii_whitespace)
        {
            self.pos += 1;
        }
    }

    /// SFC appendix §1-1-2: a backslash and apostrophe delimit text.
    /// The trail byte of a Shift_JIS character can itself be 0x5c.
    fn sfc_string(&mut self) -> Result<Arg> {
        let start = self.here();
        self.pos += 2;
        let mut value = Vec::new();
        loop {
            match &self.bytes[self.pos..] {
                [b'\\', b'\'', ..] => {
                    self.pos += 2;
                    let text = encoding_rs::SHIFT_JIS
                        .decode_without_bom_handling_and_without_replacement(&value)
                        .ok_or_else(|| syntax("invalid Shift_JIS string", start))?;
                    return Ok(Arg::Text(text.into_owned()));
                }
                [b'\\', b'\\', ..] => {
                    value.push(b'\\');
                    self.pos += 2;
                }
                [b'\\', ..] => {
                    return Err(syntax(
                        "expected doubled backslash or closing quote",
                        self.here(),
                    ));
                }
                [0x81..=0x9f | 0xe0..=0xfc, 0x40..=0x7e | 0x80..=0xfc, ..] => {
                    value.extend_from_slice(&self.bytes[self.pos..self.pos + 2]);
                    self.pos += 2;
                }
                [0x81..=0x9f | 0xe0..=0xfc, ..] => {
                    return Err(syntax("invalid Shift_JIS pair", self.here()));
                }
                [b'\r' | b'\n', ..] => self.pos += 1,
                [byte, ..] => {
                    value.push(*byte);
                    self.pos += 1;
                }
                [] => return Err(syntax("unterminated SFC string", start)),
            }
            if value.len() > MAX_ARGUMENT_BYTES {
                return Err(Error::LimitExceeded(format!(
                    "SFC string longer than {MAX_ARGUMENT_BYTES} bytes"
                )));
            }
        }
    }

    fn argument(&mut self, depth: usize) -> Result<Arg> {
        *self.arguments += 1;
        if *self.arguments > MAX_ARGUMENTS {
            return Err(Error::LimitExceeded(format!(
                "SFC file has more than {MAX_ARGUMENTS} feature arguments"
            )));
        }
        match self.bytes.get(self.pos) {
            Some(b'\\') if self.bytes.get(self.pos + 1) == Some(&b'\'') => self.sfc_string(),
            Some(b'\'') => {
                let start = self.here();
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
                            return Ok(Arg::Str(value));
                        }
                        Some(b'\r' | b'\n') => self.pos += 1,
                        Some(byte) => {
                            value.push(*byte);
                            self.pos += 1;
                        }
                    }
                    if value.len() > MAX_ARGUMENT_BYTES {
                        return Err(Error::LimitExceeded(format!(
                            "SFC string longer than {MAX_ARGUMENT_BYTES} bytes"
                        )));
                    }
                }
            }
            Some(b'(') => Ok(Arg::List(self.list(depth + 1)?)),
            Some(_) => {
                let start = self.pos;
                while self
                    .bytes
                    .get(self.pos)
                    .is_some_and(|byte| !matches!(byte, b',' | b')') && !byte.is_ascii_whitespace())
                {
                    self.pos += 1;
                }
                let text = String::from_utf8_lossy(&self.bytes[start..self.pos]).into_owned();
                if text.is_empty() {
                    return Err(syntax("empty argument", self.here()));
                }
                Ok(match text.parse::<f64>() {
                    Ok(value) if value.is_finite() => Arg::Number(value),
                    _ => Arg::Other(text),
                })
            }
            None => Err(syntax("expected an argument", self.here())),
        }
    }
}

/// `major.minor` at the start of `text`, as written (`3.10` stays `3.10`).
fn version_number(text: &str) -> Option<(u32, u32, &str)> {
    let end = text
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(text.len());
    let digits = &text[..end];
    let (major, minor) = digits.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?, digits))
}

/// The digits after `Ver`, `Ver.`, `Ver_` or `Version` in lower-case text.
fn after_ver(lower: &str) -> Option<&str> {
    let (_, rest) = lower.split_once("ver")?;
    Some(
        rest.strip_prefix("sion")
            .unwrap_or(rest)
            .trim_start_matches(['.', ' ', '_']),
    )
}

/// OCF SFC library specification §8-3: FILE_NAME's preprocessor field
/// separates the API and file versions with two dollar signs. A malformed
/// file version must not make the reader fall back to the API version.
pub(crate) fn stated_version(preprocessor: &str) -> Option<(u32, u32, String)> {
    let lower = preprocessor.to_ascii_lowercase();
    let (major, minor, digits) = if let Some((_, file)) = lower.split_once("$$") {
        let file = file.trim();
        version_number(file).filter(|(_, _, digits)| digits.len() == file.len())?
    } else {
        // Legacy hand-written input such as SXF_Ver3.0 or Version 2.00.
        if lower.contains("api_ver") {
            return None;
        }
        version_number(after_ver(&lower)?)?
    };
    Some((major, minor, digits.to_owned()))
}

/// The API (library) version of the same field: the part before `$$`, as in
/// `SCADEC_API_Ver3.10$$3.0`. It is reported beside the file version and is
/// never used as one; a field without `$$` states no API version here.
pub(crate) fn stated_api_version(preprocessor: &str) -> Option<String> {
    let lower = preprocessor.to_ascii_lowercase();
    let (api, _) = lower.split_once("$$")?;
    let (_, _, digits) = version_number(after_ver(api)?)?;
    Some(digits.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_comments_after_data_are_split_into_features() {
        let file = b"ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('/*SXF not a feature SXF*/'),'2;1');\nENDSEC;\nDATA;\n/* plain comment */\n/*SXF\n#10 = line_feature('1','1','1','4',\n'10.0','20.5','30','40')\nSXF*/\n/*SXF\n#20 = polyline_feature('1','1','1','1','3',(0.,10.,20.),('0','0','5'))\n#30 = text_string_feature('1','1','1','It''s','1.0')\nSXF*/\nENDSEC;\nEND-ISO-10303-21;\n";
        let features = features(file).unwrap();
        assert_eq!(features.len(), 3);
        assert_eq!(features[0].id, 10);
        assert_eq!(features[0].name, "line_feature");
        assert_eq!(features[0].args[5].number(), Some(20.5));
        assert_eq!(features[1].args[5].numbers(), Some(vec![0.0, 10.0, 20.0]));
        assert_eq!(features[1].args[6].numbers(), Some(vec![0.0, 0.0, 5.0]));
        assert_eq!(features[2].args[3].bytes(), Some(&b"It's"[..]));
    }

    #[test]
    fn malformed_feature_comments_are_errors() {
        for body in [
            "/*SXF\n#10 = line_feature('1'\nSXF*/",
            "/*SXF\n#10 line_feature('1')\nSXF*/",
            "/*SXF\n#10 = line_feature('1') */",
            "/*SXF\n#10 = a('1')\n#10 = b('1')\nSXF*/",
            "/*SXF\nline_feature('1')\nSXF*/",
        ] {
            let file = format!(
                "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n{body}\nENDSEC;\nEND-ISO-10303-21;\n"
            );
            assert!(features(file.as_bytes()).is_err(), "{body}");
        }
    }

    #[test]
    fn the_file_version_is_distinct_from_the_api_version() {
        for (text, expected) in [
            ("SCADEC_API_Ver3.10$$3.0", (3, 0)),
            ("SCADEC_API_Ver3.10$$3.1", (3, 1)),
            ("SXF_API_Ver3.10$$2.0", (2, 0)),
            ("Ver.2.0", (2, 0)),
            ("Version 2.00 hand-written", (2, 0)),
        ] {
            assert_eq!(stated_version(text).map(|v| (v.0, v.1)), Some(expected));
        }
        for text in [
            "verified",
            "no version",
            "SXF_API_Ver3.10",
            "SXF_API_Ver3.10$$",
            "SXF_API_Ver3.10$$3.0.1",
        ] {
            assert_eq!(stated_version(text), None);
        }
    }

    #[test]
    fn the_api_version_is_reported_as_written_and_only_beside_a_file_version() {
        for (text, expected) in [
            ("SCADEC_API_Ver3.10$$3.0", Some("3.10")),
            ("SXF_API_Ver3.10$$2.0", Some("3.10")),
            ("scadec_api_ver3.01$$3.1", Some("3.01")),
            // The API version is stated even when the file version is not usable.
            ("SCADEC_API_Ver3.10$$", Some("3.10")),
            ("SCADEC_API_Ver3.10", None),
            ("SXF_Ver3.0", None),
            ("writer$$3.0", None),
            ("SCADEC_API_Ver3$$3.0", None),
        ] {
            assert_eq!(stated_api_version(text).as_deref(), expected, "{text}");
        }
    }

    #[test]
    fn sfc_text_uses_shift_jis_boundaries_and_preserves_embedded_syntax() {
        // 0x95 0x5c is 表; 0xc2 0xa1 is also valid UTF-8 but means ﾂ｡ here.
        let input = b"DATA;/*SXF3 #1 = a(\\'\\',\\'a,b\\\\c's\\',(\\'\x95\x5c\\',\\'\xc2\xa1\\'),'12') SXF3*/";
        let f = features(input).unwrap();
        assert_eq!(
            f[0].args,
            vec![
                Arg::Text(String::new()),
                Arg::Text("a,b\\c's".into()),
                Arg::List(vec![Arg::Text("表".into()), Arg::Text("ﾂ｡".into())]),
                Arg::Str(b"12".to_vec()),
            ]
        );
        for bad in [
            r"DATA;/*SXF3.1 #1 = a() SXF3*/",
            r"DATA;/*SXF3 #1 = a() SXF*/",
            r"DATA;/*SXF #1 = a(\'open') SXF*/",
            r"DATA;/*SXF #1 = a(\'one\slash\') SXF*/",
        ] {
            assert!(features(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
