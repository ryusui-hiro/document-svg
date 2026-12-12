//! The template document: a visual spec with data bindings, the fields a
//! record holds, the rules that decide what is shown, and the channel sizes
//! it is drawn at.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::visual_spec::{Canvas, Placement, Style, Theme, Units};

/// The template format version this crate reads.
pub const TEMPLATE_VERSION: &str = "1.0";

/// A production template: one design, filled from rows of data and drawn at
/// several channel sizes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Template {
    /// The JSON Schema the document follows; ignored when read.
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Template format version, `"1.0"`.
    pub template_version: String,
    /// The template's name: letters, digits, `_` and `-`.
    pub id: String,
    /// The template's own version, written into every manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// BCP 47 locale numbers, prices and dates are written for, such as
    /// `ja-JP` or `en-US`. Default `en`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// The field that identifies a record. Outputs are written to a folder
    /// of that name.
    pub record_id: String,
    /// The fields a record holds, by name.
    pub fields: BTreeMap<String, Field>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brand: Option<Brand>,
    /// Font families the design needs; a missing one is reported.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<String>,
    /// A visual spec 1.0 document whose `text`, `alt`, asset `src` and
    /// `meta` strings may hold `{{field}}` bindings. `canvas` may be left
    /// out when every channel sets one.
    pub spec: Value,
    /// Conditional visibility, repeats and text limits, by element id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rules: BTreeMap<String, Rule>,
    /// The sizes the template is drawn at, by channel id.
    pub channels: BTreeMap<String, Channel>,
    /// A record to check the template with when no data is given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<BTreeMap<String, Value>>,
}

/// What kind of value a field holds, and so how it is read and written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    Text,
    Number,
    /// An amount of money in one currency.
    Money,
    /// A calendar date, given as `YYYY-MM-DD`.
    Date,
    Boolean,
    /// A picture: a path relative to the data file's folder, or a `data:` URI.
    Image,
    /// A list of values: a JSON array, or text split at `separator`.
    List,
}

impl FieldKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Number => "number",
            Self::Money => "money",
            Self::Date => "date",
            Self::Boolean => "boolean",
            Self::Image => "image",
            Self::List => "list",
        }
    }
}

/// Where a field's value comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldSource {
    /// The data file. Prices, codes and dates must come from here.
    #[default]
    Data,
    /// A copy candidate (for example from a model), used when the data has
    /// no value. Only `text` fields may be generated.
    Generated,
}

/// How a currency is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CurrencyDisplay {
    /// `¥`, `$`, `€`, ... or the code when there is no common symbol.
    #[default]
    Symbol,
    /// `JPY`, `USD`, ...
    Code,
}

/// One field of a record and how it is written.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    /// Unset means text.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<FieldKind>,
    /// A record without it is not drawn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// Used when the record has no value; reported as defaulted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "FieldSource::is_data")]
    pub source: FieldSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The locale this field is written for, over the template's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// For text: a longer value is reported (not cut).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<usize>,
    /// For text: line breaks in the value become spaces, and that is reported.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub single_line: bool,
    /// For numbers and money: digits after the decimal mark, rounded half
    /// away from zero. Numbers keep the digits given when unset; money uses
    /// the currency's minor unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u32>,
    /// For numbers and money: separate thousands. Default true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grouping: Option<bool>,
    /// For numbers: written before the number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    /// For numbers: written after the number, such as ` kg`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
    /// For money: the ISO 4217 code of every amount.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// For money: the field that holds each record's ISO 4217 code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<CurrencyDisplay>,
    /// For money: how the amount is written, with `{amount}`, `{symbol}`
    /// and `{code}`, such as `{amount}円`. Default from the locale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    /// For dates: `YYYY`, `MM`, `M`, `DD`, `D`, `MMM` (Jan), `MMMM`
    /// (January); text in `[...]` is kept as it is. Default `YYYY-MM-DD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// For booleans: the text for true and for false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<[String; 2]>,
    /// For lists given as text: what separates the items. Default `|`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separator: Option<String>,
    /// For lists written into text: what joins the items. Default `, `.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<String>,
}

impl FieldSource {
    fn is_data(&self) -> bool {
        *self == Self::Data
    }
}

impl Field {
    /// The field's kind, `text` when unset.
    #[must_use]
    pub fn kind(&self) -> FieldKind {
        self.kind.unwrap_or(FieldKind::Text)
    }
}

/// Whether the brand settings were confirmed by a person or are candidates
/// (for example read out of an existing document).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BrandStatus {
    #[default]
    Confirmed,
    Candidate,
}

/// Colours, type and line widths every channel starts from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brand {
    #[serde(default)]
    pub status: BrandStatus,
    /// Where the settings came from, kept as given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default)]
    pub theme: Theme,
}

/// What decides whether an element is drawn, how often, and how much of its
/// text.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Draw the element only when this holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_when: Option<Condition>,
    /// Draw the element once per item of a list field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<Repeat>,
    /// Cut the element's text to this many characters, ending with `…`,
    /// and report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<usize>,
}

impl Rule {
    /// Lays `other` over this rule: every field `other` sets wins.
    pub fn merge(&mut self, other: &Rule) {
        if other.visible_when.is_some() {
            self.visible_when.clone_from(&other.visible_when);
        }
        if other.repeat.is_some() {
            self.repeat.clone_from(&other.repeat);
        }
        if other.max_chars.is_some() {
            self.max_chars = other.max_chars;
        }
    }
}

/// One copy of the element per item of `field`. Copies are named
/// `ID-1`, `ID-2`, ... (their children too) and placed by the group they
/// are in; `{{item}}`, `{{item.KEY}}` and `{{index}}` refer to the item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repeat {
    pub field: String,
    /// At most this many copies; the rest are reported as dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<usize>,
}

/// A test on a record. Give `field` with one of `present`, `equals`,
/// `not_equals`, `in`, `greater_than` or `less_than`, or one of `all`,
/// `any` and `not`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// The field has a value (not missing, empty or an empty list).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub present: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equals: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_equals: Option<Value>,
    #[serde(rename = "in", default, skip_serializing_if = "Option::is_none")]
    pub one_of: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greater_than: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub less_than: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<Vec<Condition>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub any: Option<Vec<Condition>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not: Option<Box<Condition>>,
}

/// One size the template is drawn at, such as an A4 flyer, a square social
/// card or a 16:9 slide.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The page of this channel, over the spec's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas: Option<Canvas>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<Units>,
    /// Laid over the brand's and the spec's theme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<Theme>,
    /// Placement by element id; each entry replaces the spec's for that id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub placement: BTreeMap<String, Placement>,
    /// Style by element id, laid over the element's own.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub styles: BTreeMap<String, Style>,
    /// Rules by element id, laid over the template's.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rules: BTreeMap<String, Rule>,
    /// Elements not drawn in this channel; each is reported as dropped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hide: Vec<String>,
    /// Formats written for this channel: `svg`, `png`, `pdf`, `pptx`.
    /// Default `svg`, `png` and `pdf`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formats: Vec<String>,
}

impl Template {
    /// Reads a template from JSON text; structural problems come back as
    /// the parser's message with its line and column.
    pub fn from_json(text: &str) -> crate::Result<Self> {
        Ok(serde_json::from_str(text)?)
    }

    /// The template as pretty-printed JSON.
    pub fn to_json(&self) -> crate::Result<String> {
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    /// The template's locale, `en` when unset.
    #[must_use]
    pub fn locale(&self) -> &str {
        self.locale.as_deref().unwrap_or("en")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_without_a_type_is_written_without_one() {
        let field: Field = serde_json::from_str(r#"{"required": true}"#).unwrap();
        assert_eq!(field.kind, None);
        assert_eq!(
            serde_json::to_string(&field).unwrap(),
            r#"{"required":true}"#
        );
        let money: Field = serde_json::from_str(r#"{"type": "money"}"#).unwrap();
        assert_eq!(
            serde_json::to_string(&money).unwrap(),
            r#"{"type":"money"}"#
        );
    }
}
