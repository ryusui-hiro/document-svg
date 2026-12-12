//! Where in the source document an element came from, as far as the reader
//! that drew it recorded.
//!
//! Readers keep a source id in [`crate::ir::SourceMeta::source_id`] only
//! where they have one: a PDF page and resource name, a PowerPoint shape
//! name or table cell, a worksheet cell or range, a Word table cell, a
//! draw.io cell id, a DXF layer. This module turns those ids into
//! [`SourceLocator`]s and says, per format, what is and is not recorded, so
//! a client never takes page geometry for a source reference.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A reference into the source document, derived from the id the reader
/// recorded. Its `kind` names the granularity, such as `xlsx-cell` or
/// `drawio-cell`; `fields` holds the parts of the id, such as the sheet and
/// the cell.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceLocator {
    pub kind: String,
    /// The id as the reader recorded it.
    pub source_id: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, String>,
}

/// What source references a converted document carries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceLocatorCapability {
    /// The source format, lower case.
    pub format: String,
    /// True when at least one element carries a source locator.
    pub available: bool,
    /// The kinds of locator this format's reader records, finest last.
    pub granularity: Vec<String>,
    pub elements_with_locator: usize,
    pub elements_total: usize,
    /// What is not recorded, and what to use instead.
    pub notes: String,
}

/// True when `source_id` names one object of the source (a draw.io cell,
/// a slide shape, a sheet cell) rather than a resource many elements
/// share. PDF source ids name fonts, image objects and operator kinds, which
/// say how an element was drawn, not which one it is, so they are never
/// used to carry an annotation to another revision.
#[must_use]
pub fn identifies_element(format: &str, source_id: &str) -> bool {
    !source_id.is_empty() && !matches!(format, "pdf" | "ai" | "eps" | "ps" | "dxf" | "dwg" | "svg")
}

/// The locator kinds and a note for each source format, as its reader
/// records them today.
#[must_use]
pub fn format_capability(format: &str) -> (Vec<&'static str>, &'static str) {
    match format {
        "pdf" => (
            vec!["pdf-page", "pdf-resource"],
            "PDF elements carry their page and the font, XObject, shading or annotation they were drawn from. Object numbers and content-stream offsets are not recorded; locate other content by page geometry or text.",
        ),
        "pptx" | "ppt" | "odp" => (
            vec!["pptx-slide", "pptx-shape", "pptx-table-cell"],
            "Slides carry shape names (or ids) and table cells as R<row>C<column>. Text runs inside a shape are not recorded separately.",
        ),
        "xlsx" | "xls" | "xlsb" | "ods" => (
            vec!["xlsx-sheet", "xlsx-range", "xlsx-cell", "xlsx-object"],
            "Worksheet cells and merged ranges carry Sheet!A1 references and drawings their object names. Formulas and table structure are not part of the drawing.",
        ),
        "docx" | "doc" | "odt" => (
            vec!["docx-table-cell"],
            "Only table cells (R<row>C<column>) are recorded. Paragraphs and runs are not; locate text with text quote or position selectors and page geometry.",
        ),
        "drawio" => (
            vec!["drawio-cell"],
            "Every shape and connector carries its draw.io cell id, stable across edits made in draw.io.",
        ),
        "dxf" => (
            vec!["dxf-layer"],
            "Entities are grouped by layer; entity handles are not recorded. The page records the DXF model-space matrix, so model coordinates can be used as a source space.",
        ),
        "svg" => (
            vec![],
            "The SVG reader does not keep the input's element ids; elements are located by page geometry. The page records the input's user space as its source space.",
        ),
        "visio" | "vsd" => (vec!["visio-shape"], "Shapes carry their Visio shape ids."),
        _ => (
            vec!["source-id"],
            "Where the reader records a source id it is passed on as is; elsewhere elements are located by page geometry only.",
        ),
    }
}

/// The locator for one element of a page of `format`, from the source id
/// and semantic role its reader recorded. `None` when there is neither.
#[must_use]
pub fn locate(
    format: &str,
    page_number: usize,
    source_id: &str,
    semantic_role: &str,
) -> Option<SourceLocator> {
    let mut fields = BTreeMap::new();
    let make = |kind: &str, fields: BTreeMap<String, String>| {
        Some(SourceLocator {
            kind: kind.into(),
            source_id: source_id.into(),
            fields,
        })
    };
    if source_id.is_empty() {
        // DXF records its layer only as the group's role.
        if let Some(layer) = semantic_role.strip_prefix("cad:layer:") {
            fields.insert("layer".into(), layer.into());
            return Some(SourceLocator {
                kind: "dxf-layer".into(),
                source_id: String::new(),
                fields,
            });
        }
        return None;
    }
    match format {
        "pdf" => {
            // page:N:font:Name, page:N:xobject:Name, page:N:shading:Name,
            // page:N:annotation:kind, page:N:group, page:N:operator-path
            let mut parts = source_id.splitn(4, ':');
            if parts.next() == Some("page")
                && let Some(page) = parts.next()
            {
                fields.insert("page".into(), page.into());
                match (parts.next(), parts.next()) {
                    (Some(resource), Some(name)) => {
                        fields.insert("resource".into(), resource.into());
                        fields.insert("name".into(), name.into());
                        return make("pdf-resource", fields);
                    }
                    (Some(what), None) => {
                        fields.insert("resource".into(), what.into());
                        return make("pdf-page", fields);
                    }
                    _ => return make("pdf-page", fields),
                }
            }
            make("source-id", fields)
        }
        "pptx" | "ppt" | "odp" => {
            fields.insert("slide".into(), page_number.to_string());
            if let Some((table, cell)) = source_id.rsplit_once('!')
                && let Some((row, column)) = row_column(cell)
            {
                fields.insert("table".into(), table.into());
                fields.insert("row".into(), row);
                fields.insert("column".into(), column);
                return make("pptx-table-cell", fields);
            }
            if source_id.starts_with("ppt/slides/") || source_id.starts_with("ppt/") {
                fields.insert("part".into(), source_id.into());
                return make("pptx-slide", fields);
            }
            fields.insert("shape".into(), source_id.into());
            make("pptx-shape", fields)
        }
        "xlsx" | "xls" | "xlsb" | "ods" => {
            if let Some((sheet, reference)) = source_id.rsplit_once('!') {
                fields.insert("sheet".into(), sheet.into());
                let kind = if reference.contains(':') {
                    fields.insert("range".into(), reference.into());
                    "xlsx-range"
                } else {
                    fields.insert("cell".into(), reference.into());
                    "xlsx-cell"
                };
                return make(kind, fields);
            }
            if is_cell_reference(source_id) {
                fields.insert("cell".into(), source_id.into());
                return make("xlsx-cell", fields);
            }
            fields.insert("object".into(), source_id.into());
            make("xlsx-object", fields)
        }
        "docx" | "doc" | "odt" => {
            if let Some((row, column)) = row_column(source_id) {
                fields.insert("row".into(), row);
                fields.insert("column".into(), column);
                return make("docx-table-cell", fields);
            }
            make("source-id", fields)
        }
        "drawio" => {
            fields.insert("diagram".into(), page_number.to_string());
            fields.insert("cell".into(), source_id.into());
            make("drawio-cell", fields)
        }
        "visio" | "vsd" => {
            fields.insert("shape".into(), source_id.into());
            make("visio-shape", fields)
        }
        _ => make("source-id", fields),
    }
}

/// `R3C2` as `("3", "2")`.
fn row_column(text: &str) -> Option<(String, String)> {
    let rest = text.strip_prefix('R')?;
    let (row, column) = rest.split_once('C')?;
    (!row.is_empty()
        && !column.is_empty()
        && row.bytes().all(|byte| byte.is_ascii_digit())
        && column.bytes().all(|byte| byte.is_ascii_digit()))
    .then(|| (row.into(), column.into()))
}

/// `B12`, `AA3`: letters, then digits.
fn is_cell_reference(text: &str) -> bool {
    let letters = text.bytes().take_while(u8::is_ascii_uppercase).count();
    letters > 0
        && letters < text.len()
        && text.bytes().skip(letters).all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readers_ids_become_locators_of_their_granularity() {
        let pdf = locate("pdf", 2, "page:2:font:F1", "text").unwrap();
        assert_eq!(pdf.kind, "pdf-resource");
        assert_eq!(pdf.fields["name"], "F1");
        let cell = locate("xlsx", 1, "Sales!B3", "").unwrap();
        assert_eq!(cell.kind, "xlsx-cell");
        assert_eq!(cell.fields["sheet"], "Sales");
        assert_eq!(
            locate("xlsx", 1, "Sales!A1:C4", "").unwrap().kind,
            "xlsx-range"
        );
        let table = locate("pptx", 3, "Table 1!R2C3", "").unwrap();
        assert_eq!(table.kind, "pptx-table-cell");
        assert_eq!(table.fields["row"], "2");
        assert_eq!(
            locate("docx", 1, "R1C2", "").unwrap().kind,
            "docx-table-cell"
        );
        assert_eq!(
            locate("drawio", 1, "node-7", "").unwrap().kind,
            "drawio-cell"
        );
        let layer = locate("dxf", 1, "", "cad:layer:WALLS").unwrap();
        assert_eq!(layer.fields["layer"], "WALLS");
        assert!(locate("svg", 1, "", "").is_none());
    }
}
