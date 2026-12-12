//! Reading the rows a template is filled from: CSV with a header row, or
//! JSON records.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::visual_spec::{Diagnostic, Severity};

/// The largest data file read.
pub const MAX_DATA_BYTES: usize = 64 * 1024 * 1024;
/// The most records one data file may hold.
pub const MAX_RECORDS: usize = 100_000;

/// How the data was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DataKind {
    Csv,
    Json,
}

impl DataKind {
    /// The kind a file name says, `None` when it says neither.
    #[must_use]
    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        match path
            .extension()?
            .to_string_lossy()
            .to_ascii_lowercase()
            .as_str()
        {
            "csv" => Some(Self::Csv),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}

/// One row of data, as read: CSV cells are strings, JSON keeps its types.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Record {
    /// 1 for the first record.
    pub number: usize,
    /// Where it is in the file: `line 4` for CSV, a JSON Pointer for JSON.
    pub location: String,
    pub values: BTreeMap<String, Value>,
}

/// Every record of a data file, with the column or key names seen.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DataSet {
    pub records: Vec<Record>,
    /// Column names (CSV) or keys (JSON), in the order first seen.
    pub columns: Vec<String>,
}

fn problem(path: impl Into<String>, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        severity: Severity::Error,
        code: "invalid-data",
        path: path.into(),
        element: None,
        message: message.into(),
        hint: None,
    }
}

/// Reads `text` as `kind`.
pub fn read_data(text: &str, kind: DataKind) -> Result<DataSet, Vec<Diagnostic>> {
    if text.len() > MAX_DATA_BYTES {
        return Err(vec![problem(
            "",
            format!("the data is more than {MAX_DATA_BYTES} bytes"),
        )]);
    }
    match kind {
        DataKind::Csv => read_csv(text),
        DataKind::Json => read_json(text),
    }
}

/// JSON records: an array of objects, or an object with a `records` array.
pub fn read_json(text: &str) -> Result<DataSet, Vec<Diagnostic>> {
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| {
        vec![problem(
            format!("line {} column {}", e.line(), e.column()),
            e.to_string(),
        )]
    })?;
    read_json_value(value)
}

/// [`read_json`] for a value already parsed.
pub fn read_json_value(value: Value) -> Result<DataSet, Vec<Diagnostic>> {
    let (items, prefix) = match value {
        Value::Array(items) => (items, String::new()),
        Value::Object(mut object) => match object.remove("records") {
            Some(Value::Array(items)) => (items, "/records".to_owned()),
            _ => {
                return Err(vec![problem(
                    "",
                    "JSON data must be an array of records, or an object with a records array",
                )]);
            }
        },
        _ => {
            return Err(vec![problem(
                "",
                "JSON data must be an array of records, or an object with a records array",
            )]);
        }
    };
    if items.len() > MAX_RECORDS {
        return Err(vec![problem(
            "",
            format!("more than {MAX_RECORDS} records"),
        )]);
    }
    let mut data = DataSet::default();
    let mut errors = Vec::new();
    for (index, item) in items.into_iter().enumerate() {
        let location = format!("{prefix}/{index}");
        match item {
            Value::Object(object) => {
                let mut values = BTreeMap::new();
                for (key, value) in object {
                    if !data.columns.contains(&key) {
                        data.columns.push(key.clone());
                    }
                    values.insert(key, value);
                }
                data.records.push(Record {
                    number: index + 1,
                    location,
                    values,
                });
            }
            _ => errors.push(problem(location, "a record must be a JSON object")),
        }
    }
    if errors.is_empty() {
        Ok(data)
    } else {
        Err(errors)
    }
}

/// CSV as RFC 4180 writes it: a header row, fields separated by commas,
/// quoted with `"` when they hold a comma, a quote or a line break. A
/// leading byte order mark is skipped; blank lines are ignored; an empty
/// cell is a missing value.
pub fn read_csv(text: &str) -> Result<DataSet, Vec<Diagnostic>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rows = split_csv(text)?;
    let mut rows = rows.into_iter();
    let Some((_, header)) = rows.next() else {
        return Err(vec![problem("line 1", "the CSV has no header row")]);
    };
    let header: Vec<String> = header
        .into_iter()
        .map(|cell| cell.trim().to_owned())
        .collect();
    let mut errors = Vec::new();
    for (index, name) in header.iter().enumerate() {
        if name.is_empty() {
            errors.push(problem(
                "line 1",
                format!("column {} of the header has no name", index + 1),
            ));
        } else if header[..index].contains(name) {
            errors.push(problem(
                "line 1",
                format!("the header names {name:?} twice"),
            ));
        }
    }
    let mut data = DataSet {
        records: Vec::new(),
        columns: header.clone(),
    };
    for (line, cells) in rows {
        let location = format!("line {line}");
        if cells.len() > header.len() {
            errors.push(problem(
                location,
                format!(
                    "the row has {} fields and the header {}",
                    cells.len(),
                    header.len()
                ),
            ));
            continue;
        }
        if data.records.len() >= MAX_RECORDS {
            errors.push(problem(
                location,
                format!("more than {MAX_RECORDS} records"),
            ));
            break;
        }
        let mut values = BTreeMap::new();
        for (name, cell) in header.iter().zip(cells) {
            if !cell.is_empty() {
                values.insert(name.clone(), Value::String(cell));
            }
        }
        data.records.push(Record {
            number: data.records.len() + 1,
            location,
            values,
        });
    }
    if errors.is_empty() {
        Ok(data)
    } else {
        Err(errors)
    }
}

/// The non-blank rows of `text`, each with the line it starts on.
fn split_csv(text: &str) -> Result<Vec<(usize, Vec<String>)>, Vec<Diagnostic>> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut was_quoted = false;
    let mut line = 1usize;
    let mut row_line = 1usize;
    let mut characters = text.chars().peekable();
    let finish_row =
        |row: &mut Vec<String>, field: &mut String, rows: &mut Vec<_>, row_line: usize| {
            row.push(std::mem::take(field));
            let cells = std::mem::take(row);
            if !(cells.len() == 1 && cells[0].is_empty()) {
                rows.push((row_line, cells));
            }
        };
    while let Some(character) = characters.next() {
        if quoted {
            match character {
                '"' if characters.peek() == Some(&'"') => {
                    characters.next();
                    field.push('"');
                }
                '"' => quoted = false,
                '\r' if characters.peek() == Some(&'\n') => {}
                '\r' | '\n' => {
                    line += 1;
                    field.push('\n');
                }
                _ => field.push(character),
            }
            continue;
        }
        match character {
            '"' if field.is_empty() && !was_quoted => {
                quoted = true;
                was_quoted = true;
            }
            '"' => {
                return Err(vec![problem(
                    format!("line {line}"),
                    "a quote inside a field that does not start with one; quote the whole field and double the quote",
                )]);
            }
            ',' => {
                row.push(std::mem::take(&mut field));
                was_quoted = false;
            }
            '\r' if characters.peek() == Some(&'\n') => {}
            '\r' | '\n' => {
                finish_row(&mut row, &mut field, &mut rows, row_line);
                was_quoted = false;
                line += 1;
                row_line = line;
            }
            _ if was_quoted => {
                return Err(vec![problem(
                    format!("line {line}"),
                    "text after the closing quote of a field",
                )]);
            }
            _ => field.push(character),
        }
    }
    if quoted {
        return Err(vec![problem(
            format!("line {row_line}"),
            "a quoted field is not closed",
        )]);
    }
    if !field.is_empty() || !row.is_empty() {
        finish_row(&mut row, &mut field, &mut rows, row_line);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_quoted_fields_line_breaks_and_a_byte_order_mark() {
        let data = read_csv(
            "\u{feff}sku,name,price\r\nA-1,\"Tea, green\",120\r\n\r\nA-2,\"two\r\nlines \"\"quoted\"\"\",\n",
        )
        .unwrap();
        assert_eq!(data.columns, ["sku", "name", "price"]);
        assert_eq!(data.records.len(), 2);
        assert_eq!(data.records[0].values["name"], "Tea, green");
        assert_eq!(data.records[1].values["name"], "two\nlines \"quoted\"");
        assert!(!data.records[1].values.contains_key("price"));
        assert_eq!(data.records[1].location, "line 4");
    }

    #[test]
    fn refuses_rows_longer_than_the_header_and_open_quotes() {
        assert!(read_csv("a,b\n1,2,3\n").is_err());
        assert!(read_csv("a,b\n\"1,2\n").is_err());
        assert!(read_csv("a,a\n1,2\n").is_err());
    }

    #[test]
    fn reads_json_arrays_and_record_objects() {
        let data = read_json(r#"{"records": [{"sku": "A", "price": 1.5}]}"#).unwrap();
        assert_eq!(data.records[0].values["price"], 1.5);
        assert_eq!(data.records[0].location, "/records/0");
        assert!(read_json("[1]").is_err());
    }
}
