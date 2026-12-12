//! Part 21 string decoding (ISO 10303-21 clause 6.4.3).
//!
//! `\X2\…\X0\` (UCS-2, four hex digits a character) and `\X4\…\X0\`
//! (UCS-4, eight) carry Japanese labels in conforming files. `\X\HH` is one
//! ISO 8859-1 octet, `\S\c` is `c` + 128 in the alphabet `\PA\`…`\PI\`
//! selected (ISO 8859-1 to 8859-9, 8859-1 by default) and `\\` is one
//! backslash. Anything else is reported rather than guessed: an unknown
//! escape is kept as written, and raw octets above 127, which Part 21 does not
//! allow, are read as UTF-8 or Shift_JIS only when they decode cleanly as
//! that encoding, with a warning naming the record.

/// What decoding a string found that a reader should know about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Decoded {
    pub(crate) text: String,
    /// Problems, worded for the report, without the record id.
    pub(crate) warnings: Vec<String>,
}

fn alphabet(letter: u8) -> Option<&'static encoding_rs::Encoding> {
    Some(match letter {
        b'B' => encoding_rs::ISO_8859_2,
        b'C' => encoding_rs::ISO_8859_3,
        b'D' => encoding_rs::ISO_8859_4,
        b'E' => encoding_rs::ISO_8859_5,
        b'F' => encoding_rs::ISO_8859_6,
        b'G' => encoding_rs::ISO_8859_7,
        b'H' => encoding_rs::ISO_8859_8,
        // ISO 8859-9 differs from windows-1254 only below 0xA0, which `\S\`
        // cannot reach from a printable character.
        b'I' => encoding_rs::WINDOWS_1254,
        _ => return None,
    })
}

fn hex_value(bytes: &[u8]) -> Option<u32> {
    std::str::from_utf8(bytes)
        .ok()
        .filter(|text| text.bytes().all(|b| b.is_ascii_hexdigit()))
        .and_then(|text| u32::from_str_radix(text, 16).ok())
}

struct Raw {
    bytes: Vec<u8>,
}

impl Raw {
    fn flush(&mut self, output: &mut Decoded) {
        if self.bytes.is_empty() {
            return;
        }
        let bytes = std::mem::take(&mut self.bytes);
        if let Ok(text) = std::str::from_utf8(&bytes) {
            output.text.push_str(text);
            push_unique(
                &mut output.warnings,
                "raw UTF-8 octets outside Part 21 escapes were read as UTF-8".into(),
            );
            return;
        }
        let (text, had_errors) = encoding_rs::SHIFT_JIS.decode_without_bom_handling(&bytes);
        if had_errors {
            output.text.push_str(&String::from_utf8_lossy(&bytes));
            push_unique(
                &mut output.warnings,
                "raw octets above 127 in an unknown encoding were replaced with U+FFFD".into(),
            );
        } else {
            output.text.push_str(&text);
            push_unique(
                &mut output.warnings,
                "raw octets above 127 outside Part 21 escapes were read as Shift_JIS".into(),
            );
        }
    }
}

fn push_unique(warnings: &mut Vec<String>, warning: String) {
    if !warnings.contains(&warning) {
        warnings.push(warning);
    }
}

/// Decodes one string as stored by [`super::part21`]. Shared by every reader
/// in this module: a caller that must not show approximate text treats a
/// non-empty [`Decoded::warnings`] as an unresolved literal.
pub(crate) fn decode(bytes: &[u8]) -> Decoded {
    let mut output = Decoded::default();
    let mut raw = Raw { bytes: Vec::new() };
    let mut g1: Option<u8> = None; // None = ISO 8859-1
    // A Shift_JIS trail byte may be ASCII, even a backslash, so octets
    // that are not UTF-8 are taken in lead/trail pairs.
    let utf8 = std::str::from_utf8(bytes).is_ok();
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte >= 0x80 {
            raw.bytes.push(byte);
            let lead = matches!(byte, 0x81..=0x9F | 0xE0..=0xFC);
            if !utf8
                && lead
                && let Some(&trail) = bytes.get(i + 1)
            {
                raw.bytes.push(trail);
                i += 1;
            }
            i += 1;
            continue;
        }
        raw.flush(&mut output);
        if byte != b'\\' {
            if byte < 0x20 || byte == 0x7F {
                push_unique(
                    &mut output.warnings,
                    "control characters, which Part 21 strings cannot hold, were dropped".into(),
                );
            } else {
                output.text.push(byte as char);
            }
            i += 1;
            continue;
        }
        let rest = &bytes[i..];
        if rest.starts_with(b"\\\\") {
            output.text.push('\\');
            i += 2;
        } else if rest.starts_with(b"\\X2\\") || rest.starts_with(b"\\X4\\") {
            let width = if rest[2] == b'2' { 4 } else { 8 };
            let body_start = i + 4;
            let Some(end) = find(bytes, body_start, b"\\X0\\") else {
                push_unique(
                    &mut output.warnings,
                    format!(
                        "an unterminated \\X{}\\ escape is kept as written",
                        width / 2
                    ),
                );
                output.text.push_str(&String::from_utf8_lossy(&bytes[i..]));
                break;
            };
            let body = &bytes[body_start..end];
            if !body.len().is_multiple_of(width) {
                push_unique(
                    &mut output.warnings,
                    format!("a \\X{}\\ escape has an incomplete code", width / 2),
                );
            }
            let mut units = Vec::new();
            for chunk in body.chunks(width) {
                match hex_value(chunk) {
                    Some(code) if chunk.len() == width => units.push(code),
                    _ => units.push(0xFFFD),
                }
            }
            if width == 4 {
                let units16: Vec<u16> = units.iter().map(|&u| u as u16).collect();
                for decoded in char::decode_utf16(units16) {
                    match decoded {
                        Ok(ch) => output.text.push(ch),
                        Err(_) => {
                            output.text.push('\u{FFFD}');
                            push_unique(
                                &mut output.warnings,
                                "an unpaired UTF-16 surrogate in \\X2\\ became U+FFFD".into(),
                            );
                        }
                    }
                }
            } else {
                for code in units {
                    match char::from_u32(code) {
                        Some(ch) => output.text.push(ch),
                        None => {
                            output.text.push('\u{FFFD}');
                            push_unique(
                                &mut output.warnings,
                                "an invalid code point in \\X4\\ became U+FFFD".into(),
                            );
                        }
                    }
                }
            }
            i = end + 4;
        } else if rest.starts_with(b"\\X\\") && rest.len() >= 5 && hex_value(&rest[3..5]).is_some()
        {
            let code = hex_value(&rest[3..5]).unwrap_or(0xFFFD);
            output.text.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
            i += 5;
        } else if rest.starts_with(b"\\S\\") && rest.len() >= 4 && rest[3] < 0x80 {
            let code = rest[3] + 0x80;
            match g1 {
                None | Some(b'A') => output.text.push(char::from(code)),
                Some(letter) => match alphabet(letter) {
                    Some(encoding) => {
                        let octet = [code];
                        let (text, _) = encoding.decode_without_bom_handling(&octet);
                        output.text.push_str(&text);
                    }
                    None => output.text.push('\u{FFFD}'),
                },
            }
            i += 4;
        } else if rest.len() >= 4
            && rest[1] == b'P'
            && rest[3] == b'\\'
            && (b'A'..=b'I').contains(&rest[2])
        {
            g1 = Some(rest[2]);
            i += 4;
        } else {
            // Keep `\Q\` whole rather than reporting its closing backslash
            // as a second escape.
            let length = rest
                .iter()
                .skip(1)
                .take(3)
                .position(|byte| *byte == b'\\')
                .map_or(1, |end| end + 2);
            let shown = String::from_utf8_lossy(&rest[..length]).into_owned();
            push_unique(
                &mut output.warnings,
                format!("unknown escape {shown} is kept as written"),
            );
            output.text.push_str(&shown);
            i += length;
        }
    }
    raw.flush(&mut output);
    output
}

fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| from + offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_part21_escapes() {
        let decoded = decode(b"\\X2\\5E73976256F3\\X0\\ A\\\\B \\X\\E9 \\S\\i \\PE\\\\S\\P");
        assert_eq!(decoded.text, "平面図 A\\B é é \u{0430}");
        assert!(decoded.warnings.is_empty(), "{:?}", decoded.warnings);
        assert_eq!(decode(b"\\X4\\0001F600\\X0\\").text, "\u{1F600}");
        assert_eq!(decode(b"\\X2\\D83DDE00\\X0\\").text, "\u{1F600}");
    }

    #[test]
    fn non_conforming_octets_are_reported() {
        let utf8 = decode("平面図".as_bytes());
        assert_eq!(utf8.text, "平面図");
        assert!(utf8.warnings[0].contains("UTF-8"));
        let sjis = decode(&[0x95, 0xBD, 0x96, 0xCA, 0x90, 0x7D]);
        assert_eq!(sjis.text, "平面図");
        // ソ is 0x83 0x5C: its trail byte is not an escape.
        assert_eq!(decode(&[0x83, 0x5C, b'A']).text, "ソA");
        assert!(sjis.warnings[0].contains("Shift_JIS"));
        let unknown = decode(&[0xFF, 0xFF]);
        assert!(unknown.text.contains('\u{FFFD}'));
        assert!(unknown.warnings[0].contains("unknown encoding"));
        let escape = decode(b"a\\Q\\b");
        assert_eq!(escape.text, "a\\Q\\b");
        assert!(escape.warnings[0].contains("unknown escape"));
        let open = decode(b"\\X2\\5E73");
        assert!(open.warnings[0].contains("unterminated"));
    }
}
