//! Explicit display labels only (ISO 32000-1 §§7.9.7, 12.4.2).
//! Never interpret a label as a physical page number or a filename.

use lopdf::{Dictionary, Document, Object};

const MAX_BYTES: usize = 256;

pub(crate) fn valid(label: &str) -> bool {
    label.len() <= MAX_BYTES
        && !label
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'))
}

// Discard an invalid tree as a whole: dropping one bad range would extend
// the preceding range onto pages it does not describe.
pub(super) fn read(doc: &Document, count: usize, warnings: &mut Vec<String>) -> Vec<String> {
    let Ok(root) = doc.catalog().and_then(|catalog| catalog.get(b"PageLabels")) else {
        return Vec::new();
    };
    expand(doc, root, count).unwrap_or_else(|| {
        warnings.push("PDF PageLabels are invalid, unsupported or too large; display labels were omitted. Physical page numbers are unchanged.".into());
        Vec::new()
    })
}

fn expand(doc: &Document, root: &Object, count: usize) -> Option<Vec<String>> {
    let mut pending = vec![root];
    let mut seen = std::collections::HashSet::new();
    let mut ranges = Vec::new();
    let mut left = count.saturating_mul(2).saturating_add(32);
    while let Some(node) = pending.pop() {
        left = left.checked_sub(1)?;
        let (id, object) = doc.dereference(node).ok()?;
        if id.is_some_and(|key| !seen.insert(key)) {
            return None;
        }
        let dict = object.as_dict().ok()?;
        if dict.has(b"Kids") {
            let kids = dict.get_deref(b"Kids", doc).ok()?.as_array().ok()?;
            if dict.has(b"Nums") || kids.is_empty() || kids.len() > left - pending.len() {
                return None;
            }
            pending.extend(kids.iter().rev());
            continue;
        }
        let nums = dict.get_deref(b"Nums", doc).ok()?.as_array().ok()?;
        if nums.is_empty() || !nums.len().is_multiple_of(2) || nums.len() / 2 > count - ranges.len()
        {
            return None;
        }
        for pair in nums.chunks_exact(2) {
            let start = usize::try_from(doc.dereference(&pair[0]).ok()?.1.as_i64().ok()?).ok()?;
            if start >= count || ranges.last().map_or(start != 0, |&(prev, _)| prev >= start) {
                return None;
            }
            ranges.push((start, doc.dereference(&pair[1]).ok()?.1.as_dict().ok()?));
        }
    }
    let mut labels = Vec::new();
    let mut bytes_left = 2 * 1024 * 1024usize;
    for (i, &(start, dict)) in ranges.iter().enumerate() {
        let end = ranges.get(i + 1).map_or(count, |r| r.0);
        let prefix = prefix(doc, dict)?;
        let style = if dict.has(b"S") {
            dict.get_deref(b"S", doc).ok()?.as_name().ok()?
        } else {
            b""
        };
        let first = if dict.has(b"St") {
            u64::try_from(dict.get_deref(b"St", doc).ok()?.as_i64().ok()?).ok()?
        } else {
            1
        };
        if first == 0 || (style.is_empty() && dict.has(b"S")) {
            return None;
        }
        for offset in 0..end - start {
            let mut label = prefix.clone();
            label.push_str(&suffix(style, first.checked_add(offset as u64)?)?);
            if !valid(&label) {
                return None;
            }
            bytes_left = bytes_left.checked_sub(label.len())?;
            labels.push(label);
        }
    }
    Some(labels)
}

fn prefix(doc: &Document, dict: &Dictionary) -> Option<String> {
    if !dict.has(b"P") {
        return Some(String::new());
    }
    let p = dict.get_deref(b"P", doc).ok()?;
    let raw = p.as_str().ok()?;
    if raw.len() > 2 * MAX_BYTES + 2
        || (raw.starts_with(b"\xfe\xff") && !raw.len().is_multiple_of(2))
    {
        return None;
    }
    if let Some(utf8) = raw.strip_prefix(b"\xef\xbb\xbf") {
        return Some(std::str::from_utf8(utf8).ok()?.to_owned());
    }
    lopdf::decode_text_string(p).ok()
}

fn suffix(style: &[u8], mut n: u64) -> Option<String> {
    match style {
        b"" => Some(String::new()),
        b"D" => Some(n.to_string()),
        // PDF uses A..Z, AA..ZZ, AAA..ZZZ, not spreadsheet column numbering.
        b"A" | b"a" if n <= 26 * MAX_BYTES as u64 => {
            let letter = (style[0] + ((n - 1) % 26) as u8) as char;
            Some(letter.to_string().repeat(n.div_ceil(26) as usize))
        }
        b"R" | b"r" if n <= 1000 * MAX_BYTES as u64 => {
            let mut result = String::new();
            for (value, digit) in [
                (1000, "M"),
                (900, "CM"),
                (500, "D"),
                (400, "CD"),
                (100, "C"),
                (90, "XC"),
                (50, "L"),
                (40, "XL"),
                (10, "X"),
                (9, "IX"),
                (5, "V"),
                (4, "IV"),
                (1, "I"),
            ] {
                while n >= value {
                    result.push_str(digit);
                    n -= value;
                }
            }
            if style == b"r" {
                result.make_ascii_lowercase();
            }
            Some(result)
        }
        _ => None,
    }
}
