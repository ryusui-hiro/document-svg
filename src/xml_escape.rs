//! XML escaping shared by every writer in the crate.
//!
//! Every SVG, draw.io, OOXML and overlay writer used to carry its own copy of
//! an escape function, and only some of them left out the characters XML 1.0
//! does not allow (C0 controls other than tab and newlines, U+FFFE and
//! U+FFFF). A single control character in a label then made the whole
//! document unreadable. The variants below keep each writer's existing output
//! for valid text byte for byte and differ only in which characters they
//! escape:
//!
//! | function        | `& < >` | `"` | `'` | tab, LF, CR          | invalid characters |
//! |-----------------|---------|-----|-----|----------------------|--------------------|
//! | [`text`]        | yes     | no  | no  | kept                 | dropped            |
//! | [`attr`]        | yes     | yes | yes | `&#9;` `&#10;` `&#13;` | dropped          |
//! | [`markup`]      | yes     | yes | yes | kept                 | dropped            |
//! | [`quoted`]      | yes     | yes | no  | kept                 | dropped            |
//! | [`single_line`] | yes     | yes | yes | become spaces        | dropped            |

#[cfg(test)]
use std::borrow::Cow;

/// Text content: `&`, `<` and `>` are escaped; tabs and newlines are kept;
/// characters XML 1.0 cannot carry are left out.
pub(crate) fn text(value: &str) -> Escaped<'_> {
    Escaped {
        value,
        attribute: false,
    }
}

/// A double- or single-quoted attribute value: as [`text`], with both
/// quotes escaped and tabs and newlines written as character references so
/// that they survive the reader's attribute normalisation.
pub(crate) fn attr(value: &str) -> Escaped<'_> {
    Escaped {
        value,
        attribute: true,
    }
}

/// A value written with XML escaping straight into the output, so that a
/// font family such as `Calibri, 'Yu Gothic'`, repeated on every run of a
/// worksheet, is not copied into a fresh string each time it is escaped.
/// Writes exactly what [`escape_xml`] returns.
pub(crate) struct Escaped<'a> {
    value: &'a str,
    attribute: bool,
}

impl std::fmt::Display for Escaped<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let attribute = self.attribute;
        let bytes = self.value.as_bytes();
        let needs_escaping = bytes.iter().enumerate().any(|(index, &byte)| {
            matches!(byte, b'&' | b'<' | b'>' | 0..=8 | 11 | 12 | 14..=31)
                || (attribute && matches!(byte, b'"' | b'\'' | b'\t' | b'\n' | b'\r'))
                || is_noncharacter_at(bytes, index)
        });
        if !needs_escaping {
            return formatter.write_str(self.value);
        }
        let mut start = 0;
        let mut index = 0;
        // Every byte that needs escaping is ASCII, or the lead byte of
        // U+FFFE or U+FFFF, so it never falls inside a multi-byte character
        // and the slices between them stay valid.
        while index < bytes.len() {
            let byte = bytes[index];
            if is_noncharacter_at(bytes, index) {
                formatter.write_str(&self.value[start..index])?;
                index += 3;
                start = index;
                continue;
            }
            let replacement = match byte {
                b'&' => "&amp;",
                b'<' => "&lt;",
                b'>' => "&gt;",
                b'"' if attribute => "&quot;",
                b'\'' if attribute => "&apos;",
                b'\t' if attribute => "&#9;",
                b'\n' if attribute => "&#10;",
                b'\r' if attribute => "&#13;",
                0..=8 | 11 | 12 | 14..=31 => "",
                _ => {
                    index += 1;
                    continue;
                }
            };
            formatter.write_str(&self.value[start..index])?;
            formatter.write_str(replacement)?;
            index += 1;
            start = index;
        }
        formatter.write_str(&self.value[start..])
    }
}

/// Whether `bytes[index..]` starts with U+FFFE or U+FFFF (`EF BF BE` or
/// `EF BF BF` in UTF-8). XML 1.0 does not allow either character anywhere
/// in a document, so a reader refuses the whole page if one is written.
fn is_noncharacter_at(bytes: &[u8], index: usize) -> bool {
    bytes[index] == 0xEF
        && bytes.get(index + 1) == Some(&0xBF)
        && matches!(bytes.get(index + 2), Some(0xBE | 0xBF))
}

/// The escaping rules as a value, kept as the reference the streaming
/// [`Escaped`] is tested against.
#[cfg(test)]
fn escape_xml(value: &str, attribute: bool) -> Cow<'_, str> {
    // In particular, embedded image data and path strings usually need no
    // escaping. Borrow them instead of copying multi-megabyte values once
    // for each href attribute.
    let needs_escaping = value.bytes().any(|byte| {
        matches!(byte, b'&' | b'<' | b'>' | 0..=8 | 11 | 12 | 14..=31)
            || (attribute && matches!(byte, b'"' | b'\'' | b'\t' | b'\n' | b'\r'))
    }) || value.contains(['\u{fffe}', '\u{ffff}']);
    if !needs_escaping {
        return Cow::Borrowed(value);
    }
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' if attribute => escaped.push_str("&quot;"),
            '\'' if attribute => escaped.push_str("&apos;"),
            // A reader turns literal tabs and newlines inside an attribute
            // into spaces, so anything meant to survive the trip has to be
            // written as a character reference.
            '\t' if attribute => escaped.push_str("&#9;"),
            '\n' if attribute => escaped.push_str("&#10;"),
            '\r' if attribute => escaped.push_str("&#13;"),
            '\t' | '\n' | '\r' => escaped.push(character),
            // Not XML characters: a reader refuses the whole document.
            '\u{fffe}' | '\u{ffff}' => {}
            value if value >= ' ' => escaped.push(value),
            _ => {}
        }
    }
    Cow::Owned(escaped)
}

/// Usable both as text and inside a double- or single-quoted attribute:
/// escapes `& < > " '` and keeps tabs and newlines as they are.
pub(crate) fn markup(value: &str) -> String {
    escape_chars(value, true, true, false)
}

/// Usable as text or inside a double-quoted attribute: escapes `& < > "`
/// and leaves apostrophes as they are.
pub(crate) fn quoted(value: &str) -> String {
    escape_chars(value, true, false, false)
}

/// One line of label text: as [`markup`], with tabs and newlines turned
/// into spaces.
pub(crate) fn single_line(value: &str) -> String {
    escape_chars(value, true, true, true)
}

fn escape_chars(value: &str, quote: bool, apostrophe: bool, flatten_lines: bool) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' if quote => escaped.push_str("&quot;"),
            '\'' if apostrophe => escaped.push_str("&apos;"),
            '\t' | '\n' | '\r' if flatten_lines => escaped.push(' '),
            '\t' | '\n' | '\r' => escaped.push(character),
            // Not XML characters: a reader refuses the whole document.
            '\u{fffe}' | '\u{ffff}' => {}
            character if character < ' ' => {}
            character => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping_preserves_xml_rules_and_borrows_plain_values() {
        assert_eq!(
            escape_xml("日本語<&>\"'\0\t", false),
            "日本語&lt;&amp;&gt;\"'\t"
        );
        assert_eq!(
            escape_xml("中文<&>\"'\u{b}\n", true),
            "中文&lt;&amp;&gt;&quot;&apos;&#10;"
        );
        assert_eq!(
            escape_xml("A\u{fffe}B\u{ffff}C\u{fffd}", false),
            "ABC\u{fffd}"
        );
        assert!(matches!(
            escape_xml("data:image/png;base64,AAAA", true),
            Cow::Borrowed(_)
        ));
        assert!(matches!(
            escape_xml("plain 日本語", false),
            Cow::Borrowed(_)
        ));
        // The writer's streaming escape writes exactly what `escape_xml` does.
        for value in [
            "plain",
            "日本語<&>\"'\0\t\n\r\u{b}\u{7f}",
            "Calibri, 'Yu Gothic', sans-serif",
            "&&<<>>",
            "",
            "a\u{1}b\u{1f}c",
            "a\u{fffe}b\u{ffff}c\u{fffd}\u{10ffff}",
            "\u{ffff}",
            "\u{fffe}<\u{ffef}",
        ] {
            for attribute in [false, true] {
                let streamed = Escaped { value, attribute }.to_string();
                assert_eq!(streamed, escape_xml(value, attribute), "{value:?}");
            }
        }
    }

    #[test]
    fn string_variants_escape_what_their_callers_relied_on() {
        let value = "a<b>&\"c'd\te\nf\u{1}g\u{fffe}h";
        assert_eq!(markup(value), "a&lt;b&gt;&amp;&quot;c&apos;d\te\nfgh");
        assert_eq!(quoted(value), "a&lt;b&gt;&amp;&quot;c'd\te\nfgh");
        assert_eq!(single_line(value), "a&lt;b&gt;&amp;&quot;c&apos;d e fgh");
        assert_eq!(text(value).to_string(), "a&lt;b&gt;&amp;\"c'd\te\nfgh");
    }

    #[test]
    fn every_variant_writes_well_formed_xml() {
        let mut nasty = String::new();
        for code in 0_u32..0x80 {
            nasty.push(char::from_u32(code).unwrap());
        }
        nasty.push_str("\u{fffe}\u{ffff}\u{fffd}日本語");
        for escaped in [
            markup(&nasty),
            quoted(&nasty),
            single_line(&nasty),
            attr(&nasty).to_string(),
        ] {
            let document = format!("<r a=\"{escaped}\">{escaped}</r>");
            let mut reader = quick_xml::Reader::from_str(&document);
            loop {
                match reader.read_event() {
                    Ok(quick_xml::events::Event::Eof) => break,
                    Ok(quick_xml::events::Event::Start(start)) => {
                        for attribute in start.attributes() {
                            attribute.expect("attribute parses");
                        }
                    }
                    Ok(_) => {}
                    Err(error) => panic!("{escaped:?}: {error}"),
                }
            }
            assert!(!escaped.contains(['\u{0}', '\u{1}', '\u{1f}', '\u{fffe}', '\u{ffff}']));
        }
    }
}
