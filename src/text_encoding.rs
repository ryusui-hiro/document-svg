//! Decoding of plain-text inputs (CSV, TSV, Markdown, text) that are not UTF-8.
//!
//! Spreadsheet programs and editors on Windows still save text as UTF-16 or in
//! a legacy code page: Excel's "Unicode text" is UTF-16LE, and its default CSV
//! on a Japanese system is Shift_JIS. UTF-8 input is returned unchanged. Other
//! input is decoded only when its encoding can be told apart with confidence,
//! and the encoding that was used is reported as a warning.

use encoding_rs::{EUC_JP, Encoding, SHIFT_JIS, UTF_16BE, UTF_16LE, WINDOWS_1252};

use crate::error::{Error, Result};

/// Decodes `bytes` as text. `label` names the input in messages, such as
/// "CSV file". Returns the text and, when it was not UTF-8, a warning that
/// names the encoding used.
pub(crate) fn decode_text_input(bytes: Vec<u8>, label: &str) -> Result<(String, Option<String>)> {
    let bytes = match String::from_utf8(bytes) {
        Ok(text) => return Ok((text, None)),
        Err(error) => error.into_bytes(),
    };
    let (encoding, payload) = if let Some(payload) = bytes.strip_prefix(&[0xff, 0xfe]) {
        (UTF_16LE, payload)
    } else if let Some(payload) = bytes.strip_prefix(&[0xfe, 0xff]) {
        (UTF_16BE, payload)
    } else if let Some(encoding) = utf16_without_bom(&bytes) {
        (encoding, bytes.as_slice())
    } else if let Some(encoding) = japanese_legacy_encoding(&bytes) {
        (encoding, bytes.as_slice())
    } else {
        (WINDOWS_1252, bytes.as_slice())
    };
    let Some(text) = encoding.decode_without_bom_handling_and_without_replacement(payload) else {
        return Err(Error::InvalidInput(format!(
            "{label} is not valid UTF-8 and is not valid {}",
            encoding.name()
        )));
    };
    let note = if encoding == WINDOWS_1252 {
        format!(
            "{label} is not UTF-8; it was decoded as Windows-1252, so text in another encoding may be garbled"
        )
    } else {
        format!(
            "{label} is not UTF-8; it was decoded as {}",
            encoding.name()
        )
    };
    Ok((text.into_owned(), Some(note)))
}

/// UTF-16 without a byte order mark, recognized by the zero high bytes of
/// ASCII characters: Latin text saved as UTF-16 has a zero in every other byte.
fn utf16_without_bom(bytes: &[u8]) -> Option<&'static Encoding> {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let sample = &bytes[..bytes.len().min(8192)];
    let pairs = sample.len() / 2;
    let (mut even_zero, mut odd_zero) = (0usize, 0usize);
    for pair in sample.chunks_exact(2) {
        even_zero += usize::from(pair[0] == 0);
        odd_zero += usize::from(pair[1] == 0);
    }
    if odd_zero * 10 >= pairs * 3 && even_zero * 50 <= pairs {
        Some(UTF_16LE)
    } else if even_zero * 10 >= pairs * 3 && odd_zero * 50 <= pairs {
        Some(UTF_16BE)
    } else {
        None
    }
}

/// Shift_JIS (Windows code page 932) or EUC-JP, when the bytes decode without
/// errors and look like Japanese text rather than Latin text that happens to
/// decode.
fn japanese_legacy_encoding(bytes: &[u8]) -> Option<&'static Encoding> {
    if let Some(text) = SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes)
        && looks_like_shift_jis(bytes, &text)
    {
        return Some(SHIFT_JIS);
    }
    if let Some(text) = EUC_JP.decode_without_bom_handling_and_without_replacement(bytes)
        && count_kana(&text) > 0
    {
        return Some(EUC_JP);
    }
    None
}

fn looks_like_shift_jis(bytes: &[u8], text: &str) -> bool {
    let half_width_kana = text
        .chars()
        .filter(|character| ('\u{ff61}'..='\u{ff9f}').contains(character))
        .count();
    let full_width = text
        .chars()
        .filter(|character| is_kana(*character) || ('\u{4e00}'..='\u{9fff}').contains(character))
        .count();
    // Text in another legacy encoding that decodes as Shift_JIS turns into
    // half-width katakana, which real Japanese text uses only sparingly.
    if full_width == 0 || half_width_kana > full_width {
        return false;
    }
    if count_kana(text) > 0 {
        return true;
    }
    // Kanji-only text (names, addresses): Shift_JIS kanji mostly have a second
    // byte of 0x80 or more, whereas Latin text read as Shift_JIS always pairs
    // an accented letter with the ASCII byte after it.
    let (mut pairs, mut high_trail) = (0usize, 0usize);
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if matches!(byte, 0x81..=0x9f | 0xe0..=0xfc) && index + 1 < bytes.len() {
            pairs += 1;
            high_trail += usize::from(bytes[index + 1] >= 0x80);
            index += 2;
        } else {
            index += 1;
        }
    }
    pairs > 0 && high_trail * 4 >= pairs
}

fn is_kana(character: char) -> bool {
    ('\u{3041}'..='\u{30ff}').contains(&character)
}

fn count_kana(text: &str) -> usize {
    text.chars().filter(|character| is_kana(*character)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: Vec<u8>) -> (String, Option<String>) {
        decode_text_input(bytes, "test input").unwrap()
    }

    #[test]
    fn utf8_is_returned_unchanged_without_a_warning() {
        assert_eq!(
            decode("名前,値\n".as_bytes().to_vec()),
            ("名前,値\n".into(), None)
        );
    }

    #[test]
    fn utf16_with_and_without_a_byte_order_mark() {
        let text = "Name,Value\n東京,1\n";
        let mut le = vec![0xff, 0xfe];
        le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(decode(le).0, text);
        let mut be = vec![0xfe, 0xff];
        be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        assert_eq!(decode(be).0, text);
        let bare: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let (decoded, note) = decode(bare);
        assert_eq!(decoded, text);
        assert!(note.unwrap().contains("UTF-16LE"));
    }

    #[test]
    fn japanese_legacy_encodings() {
        for text in [
            "氏名,ふりがな\n山田,やまだ\n",
            "都道府県,市区町村\n東京都,千代田区\n",
        ] {
            let (sjis, _, _) = SHIFT_JIS.encode(text);
            let (decoded, note) = decode(sjis.into_owned());
            assert_eq!(decoded, text);
            assert!(note.unwrap().contains("Shift_JIS"));
        }
        let text = "日本語のテキスト\n";
        let (euc, _, _) = EUC_JP.encode(text);
        let (decoded, note) = decode(euc.into_owned());
        assert_eq!(decoded, text);
        assert!(note.unwrap().contains("EUC-JP"));
    }

    #[test]
    fn latin_text_falls_back_to_windows_1252() {
        let (latin, _, _) = WINDOWS_1252.encode("café, naïve, Zürich\n");
        let (decoded, note) = decode(latin.into_owned());
        assert_eq!(decoded, "café, naïve, Zürich\n");
        assert!(note.unwrap().contains("Windows-1252"));
    }
}
