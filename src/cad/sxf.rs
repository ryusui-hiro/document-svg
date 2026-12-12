//! Read-only inventory of a single AP202 DATA section. This is neither an SXF
//! conformance check nor a renderer. No file access, CAD kernel or native SDK.

mod preview;
mod text;
pub use preview::inspect_polylines;
pub use text::{SourceLiteral, TextInspection, inspect_text};

use crate::error::{Error, Result};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Hard byte ceiling for an in-memory preflight, including on wasm32.
pub const MAX_P21_BYTES: usize = 64 * 1024 * 1024;
const MAX_INSTANCES: usize = 500_000;
const MAX_TOKENS: usize = 65_536;
const MAX_TYPES: usize = 2048;
const MAX_SHEETS: usize = 4096;

/// Entity instance names are strings (including '#') to preserve full IDs in JS.
#[derive(Debug, Serialize)]
pub struct Sheet {
    pub id: String,
    /// Raw PLANAR_BOX extents. Missing or ambiguous PRESENTATION_SIZE => null.
    pub extent: Option<[f64; 2]>,
    /// Only an explicitly linked 2D SI length context is resolved.
    pub unit: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Inventory {
    pub schema: &'static str,
    pub rendering: &'static str,
    pub warnings: Vec<String>,
    pub instances: usize,
    /// Counts top-level entity components, not nested typed parameters or
    /// visible objects. A complex instance contributes several components.
    pub components: BTreeMap<String, usize>,
    pub sheets: Vec<Sheet>,
}

fn invalid(reason: &str) -> Error {
    Error::InvalidInput(format!("P21: {reason}"))
}

fn limit(reason: &str) -> Error {
    Error::LimitExceeded(format!("P21: {reason}"))
}

// Keep strings opaque. In particular, ';', #references, /* */ and parentheses
// inside a title do not affect the graph. Lex one record at a time.
fn record<'a>(source: &mut &'a str, tokens: &mut Vec<&'a str>) -> Result<bool> {
    tokens.clear();
    while !source.is_empty() {
        *source = source.trim_start_matches(|c: char| c.is_ascii_whitespace());
        let Some(&first) = source.as_bytes().first() else {
            break;
        };
        if let Some(comment) = source.strip_prefix("/*") {
            let end = comment
                .find("*/")
                .ok_or_else(|| invalid("unclosed comment"))?;
            *source = &source[end + 4..];
            continue;
        }
        if first == b';' {
            *source = &source[1..];
            return Ok(true);
        }
        if tokens.len() == MAX_TOKENS {
            return Err(limit("too many tokens in one statement"));
        }
        let bytes = source.as_bytes();
        let mut n = 1;
        match first {
            b'\'' | b'"' => loop {
                let end = bytes[n..]
                    .iter()
                    .position(|&c| c == first)
                    .ok_or_else(|| invalid("unclosed string"))?;
                n += end + 1;
                if first != b'\'' || bytes.get(n) != Some(&first) {
                    break;
                }
                n += 1;
            },
            b'(' | b')' | b',' | b'=' => {}
            c if c.is_ascii_graphic() => {
                while bytes
                    .get(n)
                    .is_some_and(|&c| c.is_ascii_graphic() && !b"();,=/'\"".contains(&c))
                {
                    n += 1;
                }
            }
            _ => return Err(invalid("unexpected byte outside string")),
        }
        tokens.push(&source[..n]);
        *source = &source[n..];
    }
    if !tokens.is_empty() {
        return Err(invalid("missing semicolon"));
    }
    Ok(false)
}

type Parts<'a> = BTreeMap<String, Tokens<'a>>;
type Tokens<'a> = &'a [&'a str];

/// Consume one balanced parameter list without recursive descent.
fn group<'a>(tokens: &mut Tokens<'a>) -> Result<Tokens<'a>> {
    if tokens.first() != Some(&"(") {
        return Err(invalid("expected '('"));
    }
    let mut depth = 0;
    for (i, token) in tokens.iter().enumerate() {
        match *token {
            "(" => {
                depth += 1;
                if depth > 64 {
                    return Err(limit("nesting exceeds 64"));
                }
            }
            ")" => {
                depth -= 1;
                if depth == 0 {
                    let inner = &tokens[1..i];
                    *tokens = &tokens[i + 1..];
                    return Ok(inner);
                }
            }
            _ => {}
        }
    }
    Err(invalid("unclosed parameter list"))
}

fn reference(s: &str) -> Option<u64> {
    let digits = s.strip_prefix('#')?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn positive(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.)
}

#[derive(Default)]
struct Graph {
    ids: HashSet<u64>,
    counts: BTreeMap<String, usize>,
    sheets: BTreeMap<u64, Option<u64>>,
    sizes: HashMap<u64, Option<u64>>,
    boxes: HashMap<u64, [f64; 2]>,
    contexts: HashMap<u64, Vec<u64>>,
    units: HashMap<u64, &'static str>,
    angles: HashSet<u64>,
}

impl Graph {
    fn add(
        &mut self,
        statement: Tokens<'_>,
        visitor: &mut impl FnMut(u64, &Parts<'_>) -> Result<()>,
    ) -> Result<()> {
        let [key, "=", body @ ..] = statement else {
            return Err(invalid("expected #id=entity"));
        };
        let id = reference(key).ok_or_else(|| invalid("bad entity ID"))?;
        if self.ids.len() == MAX_INSTANCES {
            return Err(limit("too many instances"));
        }
        if !self.ids.insert(id) {
            return Err(invalid("duplicate entity ID"));
        }
        let mut body = body;
        let complex = body.first() == Some(&"(");
        if complex {
            let inner = group(&mut body)?;
            if !body.is_empty() {
                return Err(invalid("trailing tokens after complex instance"));
            }
            body = inner;
        }
        let mut parts = BTreeMap::new();
        while let Some((name, rest)) = body.split_first() {
            if name.len() > 96
                || !name.as_bytes()[0].is_ascii_alphabetic()
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(invalid("bad entity type"));
            }
            body = rest;
            let args = group(&mut body)?;
            let name = name.to_ascii_uppercase();
            *self.counts.entry(name.clone()).or_default() += 1;
            if self.counts.len() > MAX_TYPES {
                return Err(limit("too many entity types"));
            }
            if parts.insert(name, args).is_some() {
                return Err(invalid("duplicate component"));
            }
            if !complex && !body.is_empty() {
                return Err(invalid("trailing tokens after instance"));
            }
        }
        if parts.is_empty() {
            return Err(invalid("empty instance"));
        }
        visitor(id, &parts)?;
        if let Some(&args) = parts.get("DRAWING_SHEET_REVISION") {
            if self.sheets.len() == MAX_SHEETS {
                return Err(limit("too many sheets"));
            }
            let context = match args {
                [_, ",", "(", .., ")", ",", ctx, ",", _] => reference(ctx),
                _ => None,
            };
            self.sheets.insert(id, context);
        }
        if let Some(&[sheet, ",", size]) = parts.get("PRESENTATION_SIZE")
            && let Some(sheet) = reference(sheet)
        {
            self.sizes
                .entry(sheet)
                .and_modify(|entry| *entry = None)
                .or_insert(reference(size));
        }
        if let Some(&[_, ",", x, ",", y, ",", _]) = parts.get("PLANAR_BOX")
            && let (Some(x), Some(y)) = (positive(x), positive(y))
        {
            self.boxes.insert(id, [x, y]);
        }
        if parts.get("GEOMETRIC_REPRESENTATION_CONTEXT").copied() == Some(&["2"][..])
            && let Some(&["(", refs @ .., ")"]) = parts.get("GLOBAL_UNIT_ASSIGNED_CONTEXT")
            && refs.len() < 32
            && refs.len() % 2 == 1
            && refs.iter().skip(1).step_by(2).all(|s| *s == ",")
            && let Some(units) = refs
                .iter()
                .step_by(2)
                .map(|s| reference(s))
                .collect::<Option<Vec<_>>>()
        {
            self.contexts.insert(id, units);
        }
        if let Some(&args) = parts.get("SI_UNIT") {
            if parts.contains_key("LENGTH_UNIT") {
                let unit = match args {
                    [".MILLI.", ",", ".METRE."] => "mm",
                    ["$", ",", ".METRE."] => "m",
                    _ => return Ok(()),
                };
                self.units.insert(id, unit);
            } else if parts.contains_key("PLANE_ANGLE_UNIT") && args == ["$", ",", ".RADIAN."] {
                self.angles.insert(id);
            }
        }
        Ok(())
    }

    fn unit(&self, context: u64) -> Option<&'static str> {
        let mut length = None;
        for id in self.contexts.get(&context)? {
            if !self.angles.contains(id) {
                if length.is_some() {
                    return None;
                }
                length = Some(*self.units.get(id)?);
            }
        }
        length
    }

    fn inventory(self) -> Inventory {
        let sheets: Vec<_> = self
            .sheets
            .iter()
            .map(|(&id, &context)| Sheet {
                id: format!("#{id}"),
                extent: self
                    .sizes
                    .get(&id)
                    .copied()
                    .flatten()
                    .and_then(|key| self.boxes.get(&key).copied()),
                unit: context.and_then(|key| self.unit(key)),
            })
            .collect();
        let mut warnings = vec![
            "Inventory only: no SVG, no visibility or scale inference, no SXF validation.".into(),
        ];
        if sheets.is_empty() {
            warnings.push("No DRAWING_SHEET_REVISION found.".into());
        }
        for sheet in &sheets {
            if sheet.extent.is_none() || sheet.unit.is_none() {
                warnings.push(format!(
                    "Sheet {}: unresolved size or unit; do not infer physical dimensions.",
                    sheet.id
                ));
            }
        }
        Inventory {
            warnings,
            schema: "ASSOCIATIVE_DRAUGHTING",
            rendering: "unsupported",
            instances: self.ids.len(),
            components: self.counts,
            sheets,
        }
    }
}

/// Inspect a UTF-8 Part 21 file declaring ASSOCIATIVE_DRAUGHTING. Only simple
/// and complex assignments in one plain DATA section are accepted. Not a
/// schema validator: other attributes and references are not interpreted.
///
/// ```no_run
/// let bytes = std::fs::read("drawing.p21")?;
/// let report = document_svg::cad::sxf::inspect_p21(&bytes)?;
/// println!("{:?}", report.sheets);
/// # Ok::<(), document_svg::Error>(())
/// ```
pub fn inspect_p21(bytes: &[u8]) -> Result<Inventory> {
    read_p21(bytes, |_, _| Ok(()))
}

fn read_p21(
    bytes: &[u8],
    mut visitor: impl FnMut(u64, &Parts<'_>) -> Result<()>,
) -> Result<Inventory> {
    if bytes.len() > MAX_P21_BYTES {
        return Err(limit("input exceeds 64 MiB"));
    }
    let mut source = std::str::from_utf8(bytes)
        .map_err(|_| invalid("expected UTF-8 / ASCII"))?
        .trim_start_matches('\u{feff}');
    let mut tokens = Vec::new();
    let mut graph = Graph::default();
    for expected in ["ISO-10303-21", "HEADER"] {
        if !record(&mut source, &mut tokens)? || tokens != [expected] {
            return Err(invalid("expected Part 21 header"));
        }
    }
    let mut declared = false;
    loop {
        if !record(&mut source, &mut tokens)? {
            return Err(invalid("incomplete header"));
        }
        if tokens == ["ENDSEC"] {
            break;
        }
        if tokens
            .first()
            .is_some_and(|s| s.eq_ignore_ascii_case("FILE_SCHEMA"))
        {
            let [_, "(", "(", value, ")", ")"] = tokens.as_slice() else {
                return Err(invalid("expected one schema"));
            };
            let schema = value
                .strip_prefix('\'')
                .and_then(|v| v.strip_suffix('\''))
                .ok_or_else(|| invalid("expected quoted schema"))?;
            if declared
                || !schema
                    .trim()
                    .split(|c: char| c.is_ascii_whitespace() || c == '{')
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case("ASSOCIATIVE_DRAUGHTING"))
            {
                return Err(Error::Unsupported(
                    "expected single AP202 ASSOCIATIVE_DRAUGHTING schema".into(),
                ));
            }
            declared = true;
        } else {
            let Some((_, mut args)) = tokens.split_first() else {
                return Err(invalid("empty header record"));
            };
            group(&mut args)?;
            if !args.is_empty() {
                return Err(invalid("trailing header tokens"));
            }
        }
    }
    if !declared || !record(&mut source, &mut tokens)? || tokens != ["DATA"] {
        return Err(invalid("expected AP202 schema and plain DATA section"));
    }
    loop {
        if !record(&mut source, &mut tokens)? {
            return Err(invalid("incomplete DATA section"));
        }
        if tokens == ["ENDSEC"] {
            break;
        }
        graph.add(&tokens, &mut visitor)?;
    }
    if !record(&mut source, &mut tokens)?
        || tokens != ["END-ISO-10303-21"]
        || record(&mut source, &mut tokens)?
    {
        return Err(invalid("expected a single DATA section and end marker"));
    }
    Ok(graph.inventory())
}
