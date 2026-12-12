//! SXF SFC input: the feature-comment physical file of SXF.
//!
//! [`read`] finds the `/*SXF ... SXF*/` feature comments of the DATA section
//! and [`build`] maps the features onto the AP202 entities the P21 reader
//! draws, so both physical files go through one drawing path
//! ([`super::drawing::draw`]) with the same layers, styles, text report and
//! warnings. What the SFC layer adds (the stated version, features by name,
//! features not drawn or not read, problems) is in `source_report.sfc`.
//!
//! The grammar and the feature argument orders are written from the public
//! SXF Ver.3 SFC description as remembered, without the specification text
//! or real SFC files at hand; `docs/SXF.md` lists what was not checked.

mod build;
mod read;

use std::io::Read;
use std::path::Path;

use super::part21::{self, Param};
use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};

const REFUSAL: &str = "SXF (SFC) drawing was not converted";

// The shared renderer reports what it can draw from AP202. Only a subset
// of those entities can be produced by the SFC feature mapping.
const VERIFIED_SCOPE: &str = "SFC feature comments checked against hand-written fixtures: \
    sheet size, layers, lines, polylines, circles, arcs, text and selected subfigure placements; \
    dimensions and leaders are not drawn (see sfc.not_drawn for omissions); \
    not CAD visual fidelity, SXF conformance or OCF certification";

/// SXF major versions whose SFC files this reader accepts.
const VERSIONS: &[u32] = &[2, 3];

fn refuse(reason: impl std::fmt::Display) -> Error {
    Error::Unsupported(format!(
        "{REFUSAL}: {reason}; export a PDF, DXF or SXF P21 file from an application that supports the drawing"
    ))
}

/// Whether a Part 21 prefix carries SXF feature comments: `/*SXF` after
/// the DATA keyword.
pub(crate) fn looks_like_sfc_prefix(prefix: &[u8]) -> bool {
    let Some(data) = prefix.windows(5).position(|w| w == b"DATA;") else {
        return false;
    };
    prefix[data..].windows(5).any(|w| w == b"/*SXF")
}

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let limit = options.max_input_bytes.min(super::MAX_SXF_BYTES);
    let mut bytes = Vec::new();
    Read::take(std::fs::File::open(path)?, limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(Error::LimitExceeded(format!(
            "SFC input exceeds {limit} bytes"
        )));
    }
    convert_bytes(&bytes, sink)
}

fn header_strings(params: &[Param], out: &mut Vec<String>) {
    for param in params {
        match param {
            Param::Str(bytes) => out.push(super::strings::decode(bytes).text),
            Param::List(items) => header_strings(items, out),
            Param::Typed(_, inner) => header_strings(std::slice::from_ref(inner), out),
            _ => {}
        }
    }
}

pub(crate) fn convert_bytes(bytes: &[u8], sink: &mut dyn PageConsumer) -> Result<Vec<String>> {
    let exchange = match part21::parse(bytes) {
        Ok(exchange) => exchange,
        Err(Error::InvalidInput(message)) => return Err(refuse(message)),
        Err(other) => return Err(other),
    };
    let schemas = part21::schema_names(&exchange);
    if !schemas.iter().any(|name| name == "ASSOCIATIVE_DRAUGHTING") {
        return Err(refuse(format!(
            "FILE_SCHEMA names {schemas:?}, not ASSOCIATIVE_DRAUGHTING"
        )));
    }
    let mut strings = Vec::new();
    for record in &exchange.header {
        header_strings(&record.params, &mut strings);
    }
    let Some((major, minor, stated)) = read::stated_version(&strings) else {
        return Err(refuse(
            "the header does not state an SXF version (such as Ver3.0 in FILE_NAME), so the feature table cannot be chosen",
        ));
    };
    if !VERSIONS.contains(&major) {
        return Err(refuse(format!(
            "the header states SXF version {stated}; only Ver.2 and Ver.3 SFC files are read"
        )));
    }
    let features = match read::features(bytes) {
        Ok(features) => features,
        Err(Error::InvalidInput(message)) => return Err(refuse(message)),
        Err(other) => return Err(other),
    };
    if features.is_empty() {
        return Err(refuse(
            "the DATA section has no /*SXF ... SXF*/ feature comments",
        ));
    }
    let instances = exchange.instances.len();
    let built =
        build::build(exchange.header, &features, format!("{major}.{minor}")).map_err(refuse)?;
    let mut report = built.report;
    if instances > 0 {
        report.problem_count += 1;
        report.problems.insert(
            0,
            format!(
                "the DATA section also has {instances} Part 21 instance(s) outside feature comments; they are not read"
            ),
        );
    }
    let drawn = super::drawing::draw(&built.exchange).map_err(refuse)?;
    let mut warnings = drawn.warnings;
    let partial = report.problem_count > 0;
    let report_value = serde_json::to_value(&report)
        .map_err(|error| Error::InvalidInput(format!("SFC report: {error}")))?;
    for message in &report.problems {
        warnings.push(format!("SFC: {message}"));
    }
    if report.problem_count > report.problems.len() {
        warnings.push(format!(
            "SFC: {} more feature problems are counted in conversion.json",
            report.problem_count - report.problems.len()
        ));
    }
    for (name, count) in &report.not_read {
        warnings.push(format!("SFC: {count} {name}(s) (attributes) are not read"));
    }
    for note in &report.notes {
        warnings.push(format!("SFC: {note}"));
    }
    for mut page in drawn.pages {
        page.source_format = "sfc".into();
        if let Some(rest) = page.title.strip_prefix("SXF sheet ") {
            page.title = format!("SXF (SFC) sheet {rest}");
        }
        if partial && !page.title.ends_with("(partial preview)") {
            page.title.push_str(" (partial preview)");
        }
        page.description = page.description.replacen(
            "SXF (P21) / AP202 sheet #",
            "SXF (SFC) drawing_sheet_feature #",
            1,
        );
        if partial {
            page.description = page.description.replace(
                "every item on the sheet was drawn",
                "partial preview: some features were not drawn (see conversion.json)",
            );
        }
        let mut newly_partial = None;
        if let Some(serde_json::Value::Object(map)) = page.source_report.as_mut() {
            let already = map.get("partial") == Some(&serde_json::Value::Bool(true));
            if partial && !already {
                map.insert("partial".into(), serde_json::Value::Bool(true));
                newly_partial = Some(
                    map.get("sheet")
                        .and_then(|sheet| sheet.get("id"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                );
            }
            map.insert("verified_scope".into(), VERIFIED_SCOPE.into());
            map.insert("sfc".into(), report_value.clone());
        }
        if let Some(sheet) = newly_partial {
            page.warn(format!(
                "SXF (SFC) sheet {sheet} is a partial preview: features that are not drawn are listed in this page's source_report.sfc.problems"
            ));
        }
        sink.consume(page)?;
    }
    Ok(warnings)
}
