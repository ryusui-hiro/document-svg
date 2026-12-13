//! Production templates: one design filled from rows of data and drawn at
//! several channel sizes, on top of the [visual spec](crate::visual_spec).
//!
//! A [`Template`] is a visual spec whose strings hold `{{field}}` bindings,
//! plus what the bindings need and decide:
//!
//! - `fields`: the record's fields and their types (`text`, `number`,
//!   `money`, `date`, `boolean`, `image`, `list`), with how each is written
//!   (decimals, currency, date pattern, locale). Prices, codes and dates
//!   always come from the data; only `text` fields may take a generated copy
//!   candidate from a [`CopyProvider`], and every value's source is kept.
//! - `rules`: declarative visibility (`visible_when`), repeats over a list
//!   field (`repeat`, with a `max`) and text limits (`max_chars`). No
//!   template code runs.
//! - `channels`: the sizes it is drawn at (an A4 flyer, a banner, a square
//!   card, a 16:9 slide), each with its canvas, placement, styles, hidden
//!   elements and formats.
//!
//! [`fill`] reads a record by the field types and [`instantiate`] makes the
//! visual spec for one channel, listing what was left out, cut or missing.
//! On native targets, [`render`] and [`render_files`] draw every record and
//! channel into SVG, PNG, PDF and PPTX through [`crate::visual_spec::export`]
//! and write a [`Manifest`]: input hashes, the template revision, pictures,
//! fonts, locale, what each format keeps editable, and per output the
//! missing fields, dropped elements, cut, shrunk and overflowing text,
//! missing glyphs and unresolved pictures. The same template, data and
//! settings give the same files; with `incremental`, only the records whose
//! filled spec or pictures changed are drawn again. [`extract_asset`] cuts
//! one element out of an SVG drawing as a picture a template can show, with
//! the transforms, clip paths, gradients and other definitions it needs.
//!
//! ```
//! use document_svg::templates::{fill, instantiate, parse_template, read_csv, NoCopy};
//! let template = parse_template(r#"{
//!   "template_version": "1.0", "id": "card", "record_id": "sku", "locale": "ja-JP",
//!   "fields": {"sku": {"required": true}, "name": {}, "price": {"type": "money", "currency": "JPY"}},
//!   "spec": {"version": "1.0", "elements": [
//!     {"id": "name", "type": "text", "text": "{{name}}"},
//!     {"id": "price", "type": "text", "text": "{{price}}"}
//!   ], "placement": {"name": {"x": 10, "y": 10}, "price": {"x": 10, "y": 60}}},
//!   "channels": {"square": {"canvas": {"width": 300, "height": 300}}}
//! }"#).unwrap();
//! let data = read_csv("sku,name,price\nA-1,緑茶,1980\n").unwrap();
//! let (filled, problems) = fill(&template, &data.records[0], &NoCopy);
//! assert!(problems.is_empty());
//! let instance = instantiate(&template, "square", &filled).unwrap();
//! assert_eq!(instance.spec.find("price").unwrap().text.as_deref(), Some("¥1,980"));
//! ```

mod bind;
mod check;
mod data;
#[cfg(not(target_arch = "wasm32"))]
mod extract;
mod format;
mod model;
#[cfg(not(target_arch = "wasm32"))]
mod render;

pub(crate) use bind::placeholders;
pub use bind::{
    Binding, CopyProvider, CopySet, Dropped, FieldValue, Filled, Instance, NoCopy, Truncated,
    ValueSource, fill, instantiate, record_id, sample_record,
};
pub use check::{FORMAT_NAMES, check_records, check_template, valid_file_name};
pub use data::{
    DataKind, DataSet, MAX_DATA_BYTES, MAX_RECORDS, Record, read_csv, read_data, read_json,
    read_json_value,
};
#[cfg(not(target_arch = "wasm32"))]
pub use extract::{Dependency, ExtractedAsset, MAX_SOURCE_BYTES, extract_asset};
pub use format::{
    Decimal, NumberStyle, Typed, currency_symbol, minor_unit, number_style, write_date,
    write_number,
};
pub use model::{
    Brand, BrandStatus, Channel, Condition, CurrencyDisplay, Field, FieldKind, FieldSource, Repeat,
    Rule, TEMPLATE_VERSION, Template,
};
#[cfg(not(target_arch = "wasm32"))]
pub use render::{
    AssetEntry, Capability, ChannelInfo, DataInfo, FileEntry, Finding, FormatEntry, MANIFEST_FILE,
    MANIFEST_FORMAT, MANIFEST_VERSION, Manifest, OutputEntry, RenderOptions, SourceInfo, Sources,
    Status, Summary, TemplateInfo, render, render_files, sha256_hex,
};

use crate::visual_spec::{Diagnostic, Severity};

/// The JSON Schema of template version 1.0.
pub const SCHEMA: &str = include_str!("../../schemas/template-1.0.schema.json");

/// Reads a template from JSON text. A document that does not follow the
/// schema comes back as one `schema` finding with its line and column;
/// [`check_template`] explains the rest.
pub fn parse_template(text: &str) -> Result<Template, Vec<Diagnostic>> {
    serde_json::from_str::<Template>(text.trim_start_matches('\u{feff}')).map_err(|problem| {
        vec![Diagnostic {
            severity: Severity::Error,
            code: "schema",
            path: format!("line {} column {}", problem.line(), problem.column()),
            element: None,
            message: problem.to_string(),
            hint: Some("the document must follow schemas/template-1.0.schema.json".into()),
        }]
    })
}
