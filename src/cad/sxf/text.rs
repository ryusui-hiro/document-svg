//! Opt-in access to source literals. No attempt to decide which annotation is
//! visible, how it reads, or whether it occurs more than once on the sheet.
use super::inspect::{Inventory, Parts, limit, read_p21};
use crate::error::Result;
use serde::Serialize;

const MAX_LITERALS: usize = 16_384;
const MAX_LITERAL_BYTES: usize = 32_769; // With delimiters, Part 21 §6.4.3.
const MAX_TOTAL_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct TextInspection {
    #[serde(flatten)]
    pub inventory: Inventory,
    pub inspection: &'static str,
    pub decoded_count: usize,
    pub unresolved_count: usize,
    /// Records in file order. This is not a transcript or reading order.
    pub literals: Vec<SourceLiteral>,
}

#[derive(Debug, Serialize)]
pub struct SourceLiteral {
    pub id: String,
    pub kind: &'static str,
    /// Null means undecodable. A valid empty literal is the empty string.
    pub text: Option<String>,
    pub issue: Option<&'static str>,
}

type Decode<T> = std::result::Result<T, &'static str>;

fn scalar(hex: &str) -> Decode<char> {
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid_hex");
    }
    u32::from_str_radix(hex, 16)
        .ok()
        .and_then(char::from_u32)
        .ok_or("invalid_code_point")
}

// Part 21 §6.4.3: X2 values are UCS positions, not surrogate pairs. Keep the
// entire record unresolved on errors, rather than silently substituting text.
fn decode(token: &str) -> Decode<String> {
    let mut input = token
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .ok_or("not_a_string")?;
    let mut value = String::with_capacity(input.len());
    while !input.is_empty() {
        if let Some(rest) = input.strip_prefix("''") {
            value.push('\'');
            input = rest;
        } else if let Some(rest) = input.strip_prefix("\\\\") {
            value.push('\\');
            input = rest;
        } else if let Some(rest) = input.strip_prefix("\\X\\") {
            let hex = rest.get(..2).ok_or("invalid_hex")?;
            value.push(scalar(hex)?);
            input = &rest[2..];
        } else if input.starts_with("\\X2\\") || input.starts_with("\\X4\\") {
            let width = if input.as_bytes()[2] == b'2' { 4 } else { 8 };
            let (hex, rest) = input[4..]
                .split_once("\\X0\\")
                .ok_or("missing_terminator")?;
            if hex.is_empty() || !hex.is_ascii() || !hex.len().is_multiple_of(width) {
                return Err("invalid_hex_length");
            }
            for offset in (0..hex.len()).step_by(width) {
                value.push(scalar(&hex[offset..offset + width])?);
            }
            input = rest;
        } else if input.starts_with('\\') {
            return Err("unsupported_directive");
        } else {
            let count = input.find(['\'', '\\']).unwrap_or(input.len());
            if count == 0 {
                return Err("invalid_quote");
            }
            value.push_str(&input[..count]);
            input = &input[count..];
        }
    }
    Ok(value)
}

#[derive(Default)]
struct Collector {
    literals: Vec<SourceLiteral>,
    bytes: usize,
}

impl Collector {
    fn visit(&mut self, id: u64, parts: &Parts<'_>) -> Result<()> {
        let (kind, args) = if let Some(&args) = parts.get("TEXT_LITERAL_WITH_EXTENT") {
            ("TEXT_LITERAL_WITH_EXTENT", args)
        } else if let Some(&args) = parts.get("TEXT_LITERAL") {
            ("TEXT_LITERAL", args)
        } else {
            return Ok(());
        };
        if self.literals.len() == MAX_LITERALS {
            return Err(limit("too many text literal records"));
        }
        let token = match (kind, args) {
            ("TEXT_LITERAL_WITH_EXTENT", [_, ",", s, ",", _, ",", _, ",", _, ",", _, ",", _])
            | ("TEXT_LITERAL", [_, ",", s, ",", _, ",", _, ",", _, ",", _])
                if parts.len() == 1 =>
            {
                Some(*s)
            }
            _ => None,
        };
        let result = if let Some(token) = token {
            self.bytes += token.len();
            if token.len() > MAX_LITERAL_BYTES || self.bytes > MAX_TOTAL_BYTES {
                return Err(limit("text literal byte budget exceeded"));
            }
            decode(token)
        } else {
            Err("unsupported_literal_form")
        };
        let (text, issue) = match result {
            Ok(value) => (Some(value), None),
            Err(reason) => (None, Some(reason)),
        };
        self.literals.push(SourceLiteral {
            id: format!("#{id}"),
            kind,
            text,
            issue,
        });
        Ok(())
    }
}

/// Explicitly request literal contents, including possible hidden text. The
/// default inventory does not expose these strings. Never log this report by
/// default. No geometry, OCR, reading order or display semantics are inferred.
pub fn inspect_text(bytes: &[u8]) -> Result<TextInspection> {
    let mut collector = Collector::default();
    let mut inventory = read_p21(bytes, |id, parts| collector.visit(id, parts))?;
    inventory.warnings.push("Source literals only: may include hidden or unused text; not OCR, visible text or reading order.".into());
    let literals = collector.literals;
    let decoded_count = literals.iter().filter(|v| v.text.is_some()).count();
    let unresolved_count = literals.len() - decoded_count;
    if unresolved_count > 0 {
        inventory.warnings.push(format!(
            "{unresolved_count} source text records could not be decoded; see each literal's issue."
        ));
    }
    Ok(TextInspection {
        inventory,
        inspection: "source_text_literals",
        decoded_count,
        unresolved_count,
        literals,
    })
}
