//! Filling a template from one record for one channel: field values read
//! and written by type, bindings replaced, rules applied, and the visual
//! spec that comes out of it, with every value's provenance.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::data::Record;
use super::format::{self, Typed, is_missing};
use super::model::{Condition, Field, FieldKind, FieldSource, Rule, Template};
use crate::visual_spec::{Diagnostic, Severity, Style, Theme, VisualSpec, parse_spec};

/// Where a copy candidate for a `generated` field comes from: an app puts
/// its model behind this. The core never calls a model.
pub trait CopyProvider {
    /// A name for the manifest, such as the model and prompt version.
    fn name(&self) -> &str;
    /// A candidate for `field` of the record `record_id`, if there is one.
    fn copy(&self, record_id: &str, field: &str) -> Option<String>;
}

/// No copy candidates: `generated` fields take their value from the data
/// or their default.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoCopy;

impl CopyProvider for NoCopy {
    fn name(&self) -> &str {
        "none"
    }
    fn copy(&self, _: &str, _: &str) -> Option<String> {
        None
    }
}

/// Copy candidates written down ahead of time, by record id and field:
/// `{"provider": "...", "records": {"A-100": {"tagline": "..."}}}`. Tests
/// and CI use it as the fake provider, so nothing calls a model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopySet {
    #[serde(default = "CopySet::default_name")]
    pub provider: String,
    pub records: BTreeMap<String, BTreeMap<String, String>>,
}

impl CopySet {
    fn default_name() -> String {
        "copy-set".into()
    }

    /// Reads a copy set from JSON text.
    pub fn from_json(text: &str) -> crate::Result<Self> {
        Ok(serde_json::from_str(text)?)
    }
}

impl CopyProvider for CopySet {
    fn name(&self) -> &str {
        &self.provider
    }
    fn copy(&self, record_id: &str, field: &str) -> Option<String> {
        self.records.get(record_id)?.get(field).cloned()
    }
}

/// Where a field's value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ValueSource {
    Data,
    Default,
    Generated,
    Missing,
}

/// One field of a record, read and written.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldValue {
    pub raw: Option<Value>,
    pub typed: Option<Typed>,
    /// The value as text, by the field's format; empty when missing.
    pub text: String,
    pub source: ValueSource,
}

/// A record's fields, ready to fill a template.
#[derive(Clone, Debug, PartialEq)]
pub struct Filled {
    pub record_id: String,
    pub values: BTreeMap<String, FieldValue>,
    /// The copy provider that gave generated values, if any did.
    pub provider: Option<String>,
}

/// Something the template has that a channel does not draw, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dropped {
    pub element: String,
    /// `hidden` (the channel leaves it out), `condition` (its
    /// `visible_when` is false), `empty-list`, `beyond-max` (list items past
    /// the repeat's `max`), `joins-dropped` (a connector or relation whose
    /// end is not drawn).
    pub kind: String,
    pub reason: String,
}

/// Text cut by a rule's `max_chars`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Truncated {
    pub element: String,
    pub chars: usize,
    pub kept: usize,
}

/// Which fields an element's property was filled from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub element: String,
    /// `text`, `alt`, `src` (an asset) or `meta`.
    pub property: String,
    pub fields: Vec<String>,
}

/// A template filled for one record and channel.
#[derive(Clone, Debug)]
pub struct Instance {
    pub channel: String,
    pub spec: VisualSpec,
    pub dropped: Vec<Dropped>,
    pub truncated: Vec<Truncated>,
    /// Fields a drawn element refers to that have no value.
    pub missing_fields: Vec<String>,
    pub bindings: Vec<Binding>,
    /// Asset ids whose `src` came from a field, with the field.
    pub bound_assets: BTreeMap<String, String>,
    pub diagnostics: Vec<Diagnostic>,
}

pub(crate) fn finding(
    severity: Severity,
    code: &'static str,
    path: impl Into<String>,
    element: Option<&str>,
    message: impl Into<String>,
) -> Diagnostic {
    Diagnostic {
        severity,
        code,
        path: path.into(),
        element: element.map(str::to_owned),
        message: message.into(),
        hint: None,
    }
}

/// The text a record gives its id field, trimmed.
#[must_use]
pub fn record_id(template: &Template, record: &Record) -> Option<String> {
    let value = record.values.get(&template.record_id)?;
    let text = match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

/// Removes control characters other than line breaks and tabs, and makes
/// every line break `\n`.
fn clean_text(text: &str) -> (String, usize) {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut removed = 0;
    let cleaned = text
        .chars()
        .filter(|character| {
            let keep = !character.is_control() || matches!(character, '\n' | '\t');
            removed += usize::from(!keep);
            keep
        })
        .collect();
    (cleaned, removed)
}

/// Reads every field of `record`. Errors (a required field missing, a
/// value of the wrong type) mean the record is not drawn.
pub fn fill(
    template: &Template,
    record: &Record,
    copy: &dyn CopyProvider,
) -> (Filled, Vec<Diagnostic>) {
    let mut diagnostics = Vec::new();
    let id = record_id(template, record).unwrap_or_default();
    let locale = template.locale();
    let mut values = BTreeMap::new();
    let mut provider = None;
    // Money given by a currency field needs that field read first.
    let mut order: Vec<(&String, &Field)> = template.fields.iter().collect();
    order.sort_by_key(|(_, field)| field.kind() == FieldKind::Money);
    for (name, field) in order {
        let here = &record.location;
        let mut source = ValueSource::Data;
        let mut raw = record
            .values
            .get(name)
            .cloned()
            .filter(|value| !is_missing(Some(value)));
        if raw.is_none()
            && field.source == FieldSource::Generated
            && let Some(text) = copy.copy(&id, name)
            && !text.trim().is_empty()
        {
            raw = Some(Value::String(text));
            source = ValueSource::Generated;
            provider = Some(copy.name().to_owned());
        }
        if raw.is_none()
            && let Some(default) = &field.default
        {
            raw = Some(default.clone());
            source = ValueSource::Default;
        }
        let Some(mut value) = raw else {
            if field.required {
                diagnostics.push(finding(
                    Severity::Error,
                    "missing-field",
                    here.clone(),
                    None,
                    format!("record {id:?} has no value for the required field {name:?}"),
                ));
            }
            values.insert(
                name.clone(),
                FieldValue {
                    raw: None,
                    typed: None,
                    text: String::new(),
                    source: ValueSource::Missing,
                },
            );
            continue;
        };
        if let Value::String(text) = &value {
            let (mut cleaned, removed) = clean_text(text);
            if removed > 0 {
                diagnostics.push(finding(
                    Severity::Warning,
                    "control-character",
                    here.clone(),
                    None,
                    format!(
                        "{removed} control character(s) removed from {name:?} of record {id:?}"
                    ),
                ));
            }
            if field.kind() == FieldKind::Text && field.single_line && cleaned.contains('\n') {
                cleaned = cleaned.replace('\n', " ");
                diagnostics.push(finding(
                    Severity::Warning,
                    "line-break-replaced",
                    here.clone(),
                    None,
                    format!("line breaks in {name:?} of record {id:?} became spaces: the field is single_line"),
                ));
            }
            value = Value::String(cleaned);
        }
        let currency = field
            .currency_field
            .as_ref()
            .and_then(|other| values.get(other))
            .map(|other: &FieldValue| other.text.clone());
        let typed = match format::read_value(field, &value, currency.as_deref()) {
            Ok(typed) => typed,
            Err(reason) => {
                diagnostics.push(finding(
                    Severity::Error,
                    "invalid-value",
                    here.clone(),
                    None,
                    format!(
                        "{name:?} of record {id:?} cannot be read as {}: {reason}",
                        field.kind().name()
                    ),
                ));
                continue;
            }
        };
        let text = format::write_value(field, &typed, locale);
        if let Some(limit) = field.max_chars
            && text.chars().count() > limit
        {
            diagnostics.push(finding(
                Severity::Warning,
                "field-too-long",
                here.clone(),
                None,
                format!(
                    "{name:?} of record {id:?} has {} characters, more than the {limit} the template allows; it is drawn in full",
                    text.chars().count()
                ),
            ));
        }
        values.insert(
            name.clone(),
            FieldValue {
                raw: Some(value),
                typed: Some(typed),
                text,
                source,
            },
        );
    }
    (
        Filled {
            record_id: id,
            values,
            provider,
        },
        diagnostics,
    )
}

/// The parts of `text` between `{{` and `}}`, trimmed, or the position of
/// an unclosed `{{`.
pub(crate) fn placeholders(text: &str) -> Result<Vec<String>, usize> {
    let mut names = Vec::new();
    let mut rest = text;
    let mut offset = 0;
    while let Some(start) = rest.find("{{") {
        let Some(length) = rest[start + 2..].find("}}") else {
            return Err(offset + start);
        };
        names.push(rest[start + 2..start + 2 + length].trim().to_owned());
        offset += start + 4 + length;
        rest = &rest[start + 4 + length..];
    }
    Ok(names)
}

fn item_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        other => other.to_string(),
    }
}

/// What a binding can see: the record, and inside a repeat the item.
#[derive(Clone)]
struct Scope<'a> {
    item: Option<(&'a Value, usize)>,
    /// Appended to every id inside a repeat copy.
    suffix: String,
    /// Template ids inside the repeated element, renamed with `suffix`.
    local: HashSet<String>,
}

struct Filler<'a> {
    filled: &'a Filled,
    channel: String,
    hidden: HashSet<String>,
    rules: BTreeMap<String, Rule>,
    styles: BTreeMap<String, Style>,
    dropped: Vec<Dropped>,
    truncated: Vec<Truncated>,
    missing: BTreeSet<String>,
    bindings: Vec<Binding>,
    /// (template id, id drawn) for repeat copies, to copy placement.
    renamed: Vec<(String, String, bool)>,
}

impl Filler<'_> {
    fn interpolate(&mut self, text: &str, scope: &Scope<'_>, used: &mut Vec<String>) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("{{") {
            let Some(length) = rest[start + 2..].find("}}") else {
                break;
            };
            out.push_str(&rest[..start]);
            let name = rest[start + 2..start + 2 + length].trim();
            let value = match (name, scope.item) {
                ("index", Some((_, index))) => index.to_string(),
                ("item", Some((item, _))) => item_text(item),
                (key, Some((item, _))) if key.starts_with("item.") => {
                    let value = item.get(&key[5..]).map(item_text).unwrap_or_default();
                    if value.is_empty() {
                        self.missing.insert(key.to_owned());
                    }
                    value
                }
                _ => match self.filled.values.get(name) {
                    Some(value) => {
                        if value.source == ValueSource::Missing {
                            self.missing.insert(name.to_owned());
                        }
                        value.text.clone()
                    }
                    None => {
                        self.missing.insert(name.to_owned());
                        String::new()
                    }
                },
            };
            if !used.iter().any(|known| known == name) {
                used.push(name.to_owned());
            }
            out.push_str(&value);
            rest = &rest[start + 4 + length..];
        }
        out.push_str(rest);
        out
    }

    fn holds(&self, condition: &Condition) -> bool {
        if let Some(all) = &condition.all {
            return all.iter().all(|inner| self.holds(inner));
        }
        if let Some(any) = &condition.any {
            return any.iter().any(|inner| self.holds(inner));
        }
        if let Some(not) = &condition.not {
            return !self.holds(not);
        }
        let Some(name) = &condition.field else {
            return false;
        };
        let value = self.filled.values.get(name);
        let present = value.is_some_and(|value| value.source != ValueSource::Missing);
        if let Some(expected) = condition.present {
            return present == expected;
        }
        if let Some(expected) = &condition.equals {
            return equals(value, expected);
        }
        if let Some(expected) = &condition.not_equals {
            return !equals(value, expected);
        }
        if let Some(choices) = &condition.one_of {
            return choices.iter().any(|choice| equals(value, choice));
        }
        let number = value.and_then(|value| match &value.typed {
            Some(Typed::Number(number) | Typed::Money { amount: number, .. }) => {
                Some(number.to_f64())
            }
            _ => None,
        });
        if let Some(limit) = condition.greater_than {
            return number.is_some_and(|number| number > limit);
        }
        if let Some(limit) = condition.less_than {
            return number.is_some_and(|number| number < limit);
        }
        false
    }

    fn drop(&mut self, element: &str, kind: &str, reason: String) {
        self.dropped.push(Dropped {
            element: element.to_owned(),
            kind: kind.to_owned(),
            reason,
        });
    }

    fn elements(&mut self, elements: &[Value], scope: &Scope<'_>) -> Vec<Value> {
        let mut out = Vec::new();
        for element in elements {
            let id = element["id"].as_str().unwrap_or_default().to_owned();
            let shown = format!("{id}{}", scope.suffix);
            if self.hidden.contains(&id) {
                let reason = format!("left out of channel {:?}", self.channel);
                self.drop(&shown, "hidden", reason);
                continue;
            }
            let rule = self.rules.get(&id).cloned().unwrap_or_default();
            if let Some(condition) = &rule.visible_when
                && !self.holds(condition)
            {
                self.drop(
                    &shown,
                    "condition",
                    "its visible_when is false for this record".into(),
                );
                continue;
            }
            let Some(repeat) = &rule.repeat else {
                out.push(self.element(element, scope, &rule, false));
                continue;
            };
            let items = match self
                .filled
                .values
                .get(&repeat.field)
                .and_then(|value| value.typed.as_ref())
            {
                Some(Typed::List(items)) => items.clone(),
                _ => Vec::new(),
            };
            if items.is_empty() {
                self.missing.insert(repeat.field.clone());
                let reason = format!("the list {:?} is empty", repeat.field);
                self.drop(&shown, "empty-list", reason);
                continue;
            }
            let mut local = HashSet::new();
            collect_ids(std::slice::from_ref(element), &mut local);
            let limit = repeat.max.unwrap_or(usize::MAX);
            for (index, item) in items.iter().enumerate().take(limit) {
                let inner = Scope {
                    item: Some((item, index + 1)),
                    suffix: format!("{}-{}", scope.suffix, index + 1),
                    local: local.clone(),
                };
                out.push(self.element(element, &inner, &rule, true));
            }
            if items.len() > limit {
                let which = if items.len() == limit + 1 {
                    format!("item {} of {:?} is", items.len(), repeat.field)
                } else {
                    format!(
                        "items {} to {} of {:?} are",
                        limit + 1,
                        items.len(),
                        repeat.field
                    )
                };
                let reason = format!(
                    "{which} past the repeat's max of {limit} in record {:?}",
                    self.filled.record_id
                );
                self.drop(&shown, "beyond-max", reason);
            }
        }
        out
    }

    /// One element filled; `repeated` when it is a copy made by its own
    /// repeat rule, whose position its group's layout decides.
    fn element(
        &mut self,
        element: &Value,
        scope: &Scope<'_>,
        rule: &Rule,
        repeated: bool,
    ) -> Value {
        let mut element = element.clone();
        let id = element["id"].as_str().unwrap_or_default().to_owned();
        let shown = format!("{id}{}", scope.suffix);
        let Some(object) = element.as_object_mut() else {
            return element;
        };
        if !scope.suffix.is_empty() {
            object.insert("id".into(), Value::String(shown.clone()));
            self.renamed.push((id.clone(), shown.clone(), repeated));
        }
        for property in ["text", "alt"] {
            if let Some(Value::String(text)) = object.get(property).cloned() {
                let mut used = Vec::new();
                let mut value = self.interpolate(&text, scope, &mut used);
                if property == "text"
                    && let Some(limit) = rule.max_chars
                {
                    let count = value.chars().count();
                    if count > limit {
                        let kept = limit.saturating_sub(1);
                        value = value.chars().take(kept).collect::<String>() + "…";
                        self.truncated.push(Truncated {
                            element: shown.clone(),
                            chars: count,
                            kept,
                        });
                    }
                }
                if !used.is_empty() {
                    self.bindings.push(Binding {
                        element: shown.clone(),
                        property: property.into(),
                        fields: used,
                    });
                }
                object.insert(property.into(), Value::String(value));
            }
        }
        if !scope.suffix.is_empty() {
            for end in ["from", "to"] {
                let renamed = match object.get(end) {
                    Some(Value::String(target)) if scope.local.contains(target) => {
                        Some(Value::String(format!("{target}{}", scope.suffix)))
                    }
                    Some(Value::Object(anchored)) => anchored
                        .get("element")
                        .and_then(Value::as_str)
                        .filter(|target| scope.local.contains(*target))
                        .map(|target| {
                            let mut anchored = anchored.clone();
                            anchored.insert(
                                "element".into(),
                                Value::String(format!("{target}{}", scope.suffix)),
                            );
                            Value::Object(anchored)
                        }),
                    _ => None,
                };
                if let Some(renamed) = renamed {
                    object.insert(end.into(), renamed);
                }
            }
        }
        if let Some(style) = self.styles.get(&id) {
            let mut merged: Style = object
                .get("style")
                .cloned()
                .and_then(|style| serde_json::from_value(style).ok())
                .unwrap_or_default();
            merged.merge(style);
            if let Ok(value) = serde_json::to_value(&merged) {
                object.insert("style".into(), value);
            }
        }
        if let Some(Value::Array(children)) = object.get("children").cloned() {
            let children = self.elements(&children, scope);
            object.insert("children".into(), Value::Array(children));
        }
        element
    }
}

fn equals(value: Option<&FieldValue>, expected: &Value) -> bool {
    let Some(value) = value.filter(|value| value.source != ValueSource::Missing) else {
        return expected.is_null();
    };
    match (&value.typed, expected) {
        (Some(Typed::Number(number) | Typed::Money { amount: number, .. }), _) => {
            let expected = match expected {
                Value::Number(n) => n.as_f64(),
                Value::String(text) => text.trim().parse().ok(),
                _ => None,
            };
            expected.is_some_and(|expected| (number.to_f64() - expected).abs() < 1e-9)
        }
        (Some(Typed::Boolean(flag)), Value::Bool(expected)) => flag == expected,
        (Some(Typed::List(items)), Value::Array(expected)) => items == expected,
        (Some(Typed::Date(date)), Value::String(text)) => {
            date.format("%Y-%m-%d").to_string() == text.trim()
        }
        (_, Value::String(text)) => {
            value.text == *text || value.raw.as_ref().and_then(Value::as_str) == Some(text.as_str())
        }
        (_, Value::Bool(flag)) => value.text == flag.to_string(),
        _ => false,
    }
}

fn collect_ids(elements: &[Value], out: &mut HashSet<String>) {
    for element in elements {
        if let Some(id) = element["id"].as_str() {
            out.insert(id.to_owned());
        }
        if let Some(children) = element["children"].as_array() {
            collect_ids(children, out);
        }
    }
}

fn endpoint(value: &Value) -> Option<&str> {
    match value {
        Value::String(id) => Some(id),
        Value::Object(anchored) => anchored.get("element").and_then(Value::as_str),
        _ => None,
    }
}

/// Removes connectors that join an element that is not drawn, until none
/// is left.
fn drop_loose_connectors(
    elements: &mut Vec<Value>,
    drawn: &HashSet<String>,
    relations: &HashSet<String>,
    dropped: &mut Vec<Dropped>,
) -> bool {
    let mut changed = false;
    elements.retain(|element| {
        if element["type"] != "connector" {
            return true;
        }
        let ends = [&element["from"], &element["to"]];
        let loose = ends
            .iter()
            .filter_map(|end| endpoint(end))
            .any(|end| !drawn.contains(end))
            || element["relation"]
                .as_str()
                .is_some_and(|relation| !relations.contains(relation));
        if loose {
            changed = true;
            dropped.push(Dropped {
                element: element["id"].as_str().unwrap_or_default().to_owned(),
                kind: "joins-dropped".into(),
                reason: "an element it joins is not drawn".into(),
            });
        }
        !loose
    });
    for element in elements.iter_mut() {
        if let Some(Value::Array(children)) = element.get_mut("children") {
            changed |= drop_loose_connectors(children, drawn, relations, dropped);
        }
    }
    changed
}

/// A record with a value for every field, for checking a template without
/// data.
#[must_use]
pub fn sample_record(template: &Template) -> Record {
    if let Some(example) = &template.example {
        return Record {
            number: 1,
            location: "/example".into(),
            values: example.clone(),
        };
    }
    let currency_fields: HashSet<&String> = template
        .fields
        .values()
        .filter_map(|field| field.currency_field.as_ref())
        .collect();
    let values = template
        .fields
        .iter()
        .filter_map(|(name, field)| {
            let value = match field.kind() {
                _ if currency_fields.contains(name) => json!("USD"),
                FieldKind::Text if *name == template.record_id => json!("sample-1"),
                FieldKind::Text => json!("Sample"),
                FieldKind::Number | FieldKind::Money => json!("1"),
                FieldKind::Date => json!("2000-01-01"),
                FieldKind::Boolean => json!(true),
                FieldKind::Image => return None,
                FieldKind::List => json!(["Sample"]),
            };
            Some((name.clone(), value))
        })
        .collect();
    Record {
        number: 1,
        location: "/example".into(),
        values,
    }
}

/// Fills `template` for `channel` with a record's fields: bindings
/// replaced, hidden and conditional elements and list items past a repeat's
/// `max` left out (and listed), text cut by `max_chars` (and listed), the
/// brand, spec and channel themes laid over each other, and the record's
/// values and their provenance put into the spec's `data` for the sidecar.
pub fn instantiate(
    template: &Template,
    channel_id: &str,
    filled: &Filled,
) -> Result<Instance, Vec<Diagnostic>> {
    let here = format!(
        "/channels/{}",
        channel_id.replace('~', "~0").replace('/', "~1")
    );
    let Some(channel) = template.channels.get(channel_id) else {
        return Err(vec![finding(
            Severity::Error,
            "undefined-channel",
            here,
            None,
            format!("the template has no channel {channel_id:?}"),
        )]);
    };
    let Some(base) = template.spec.as_object() else {
        return Err(vec![finding(
            Severity::Error,
            "schema",
            "/spec",
            None,
            "spec must be a visual spec object",
        )]);
    };
    let mut spec: Map<String, Value> = base.clone();
    if let Some(canvas) = &channel.canvas {
        spec.insert("canvas".into(), json!(canvas));
    }
    if let Some(units) = channel.units {
        spec.insert("units".into(), json!(units));
    }
    let mut theme = template
        .brand
        .as_ref()
        .map(|brand| brand.theme.clone())
        .unwrap_or_default();
    if let Some(own) = spec.get("theme").cloned() {
        let own: Theme = serde_json::from_value(own).map_err(|problem| {
            vec![finding(
                Severity::Error,
                "schema",
                "/spec/theme",
                None,
                problem.to_string(),
            )]
        })?;
        theme.merge(&own);
    }
    if let Some(over) = &channel.theme {
        theme.merge(over);
    }
    if theme != Theme::default() {
        spec.insert("theme".into(), json!(theme));
    }
    let mut rules = template.rules.clone();
    for (id, rule) in &channel.rules {
        rules.entry(id.clone()).or_default().merge(rule);
    }
    let mut filler = Filler {
        filled,
        channel: channel_id.to_owned(),
        hidden: channel.hide.iter().cloned().collect(),
        rules,
        styles: channel.styles.clone(),
        dropped: Vec::new(),
        truncated: Vec::new(),
        missing: BTreeSet::new(),
        bindings: Vec::new(),
        renamed: Vec::new(),
    };
    let top = Scope {
        item: None,
        suffix: String::new(),
        local: HashSet::new(),
    };
    let elements = spec
        .get("elements")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut elements = filler.elements(&elements, &top);
    let mut drawn = HashSet::new();
    collect_ids(&elements, &mut drawn);

    // Relations whose ends are drawn, then connectors whose ends are, until
    // nothing more is removed.
    let mut relations: Vec<Value> = spec
        .get("relations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    relations.retain(|relation| {
        let keep = ["from", "to"].iter().all(|end| {
            relation[*end]
                .as_str()
                .is_none_or(|end| drawn.contains(end))
        });
        if !keep {
            filler.dropped.push(Dropped {
                element: relation["id"].as_str().unwrap_or_default().to_owned(),
                kind: "joins-dropped".into(),
                reason: "a relation whose end is not drawn".into(),
            });
        }
        keep
    });
    let relation_ids: HashSet<String> = relations
        .iter()
        .filter_map(|relation| relation["id"].as_str().map(str::to_owned))
        .collect();
    while drop_loose_connectors(&mut elements, &drawn, &relation_ids, &mut filler.dropped) {
        drawn.clear();
        collect_ids(&elements, &mut drawn);
    }
    drawn.clear();
    collect_ids(&elements, &mut drawn);
    if spec.contains_key("relations") {
        spec.insert("relations".into(), Value::Array(relations));
    }

    // Placement: the spec's, each channel entry replacing the spec's for
    // its id; repeat copies take their template's (a repeated element's own
    // x and y are left to its group's layout); entries for elements not
    // drawn are removed.
    let mut placement: Map<String, Value> = spec
        .get("placement")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (id, entry) in &channel.placement {
        placement.insert(id.clone(), json!(entry));
    }
    let renamed = std::mem::take(&mut filler.renamed);
    for (template_id, shown, repeated) in &renamed {
        if let Some(Value::Object(entry)) = placement.get(template_id).cloned() {
            let mut entry = entry;
            if *repeated {
                entry.remove("x");
                entry.remove("y");
            }
            placement.insert(shown.clone(), Value::Object(entry));
        }
    }
    placement.retain(|id, _| drawn.contains(id));
    if !placement.is_empty() || spec.contains_key("placement") {
        spec.insert("placement".into(), Value::Object(placement));
    }
    spec.insert("elements".into(), Value::Array(elements.clone()));

    // Assets: sources filled, and only those a drawn image shows kept.
    let mut shown_assets = HashSet::new();
    collect_assets(&elements, &mut shown_assets);
    let mut bound_assets = BTreeMap::new();
    if let Some(Value::Object(assets)) = spec.get("assets").cloned() {
        let mut kept = Map::new();
        for (id, mut asset) in assets {
            if !shown_assets.contains(&id) {
                continue;
            }
            if let Some(src) = asset["src"].as_str().map(str::to_owned) {
                let mut used = Vec::new();
                let value = filler.interpolate(&src, &top, &mut used);
                if !used.is_empty() {
                    bound_assets.insert(id.clone(), used.join(","));
                    filler.bindings.push(Binding {
                        element: id.clone(),
                        property: "src".into(),
                        fields: used.clone(),
                    });
                    asset["src"] = Value::String(value);
                    if asset.get("source").is_none() {
                        asset["source"] = Value::String(format!(
                            "field {} of record {}",
                            used.join(", "),
                            filled.record_id
                        ));
                    }
                }
            }
            kept.insert(id, asset);
        }
        spec.insert("assets".into(), Value::Object(kept));
    }
    let mut meta = spec
        .get("meta")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for property in ["title", "description"] {
        if let Some(Value::String(text)) = meta.get(property).cloned() {
            let mut used = Vec::new();
            let value = filler.interpolate(&text, &top, &mut used);
            if !used.is_empty() {
                filler.bindings.push(Binding {
                    element: format!("meta.{property}"),
                    property: "meta".into(),
                    fields: used,
                });
            }
            meta.insert(property.into(), Value::String(value));
        }
    }
    if !meta.contains_key("lang") {
        let language = template.locale().split(['-', '_']).next().unwrap_or("en");
        meta.insert("lang".into(), Value::String(language.to_owned()));
    }
    spec.insert("meta".into(), Value::Object(meta));

    let mut fields = Map::new();
    let mut record = Map::new();
    for (name, value) in &filled.values {
        fields.insert(
            name.clone(),
            json!({"text": value.text, "source": value.source}),
        );
        if let Some(raw) = &value.raw
            && value.source == ValueSource::Data
        {
            record.insert(name.clone(), raw.clone());
        }
    }
    let mut provenance = json!({
        "template": {"id": template.id, "revision": template.revision, "channel": channel_id},
        "record_id": filled.record_id,
        "record": record,
        "fields": fields,
        "bindings": filler.bindings,
        "assets": bound_assets,
    });
    if let Some(provider) = &filled.provider {
        provenance["copy_provider"] = Value::String(provider.clone());
    }
    if let Some(own) = spec.remove("data") {
        provenance["template_data"] = own;
    }
    spec.insert("data".into(), provenance);
    spec.remove("$schema");

    let text = Value::Object(spec).to_string();
    let spec = parse_spec(&text).map_err(|diagnostics| {
        diagnostics
            .into_iter()
            .map(|mut diagnostic| {
                diagnostic.message = format!("channel {channel_id:?}: {}", diagnostic.message);
                diagnostic.path = format!("{here} ({})", diagnostic.path);
                diagnostic
            })
            .collect::<Vec<_>>()
    })?;
    let mut diagnostics = Vec::new();
    let missing: Vec<String> = filler.missing.into_iter().collect();
    for name in &missing {
        diagnostics.push(finding(
            Severity::Warning,
            "missing-field",
            here.clone(),
            None,
            format!(
                "record {:?} has no value for {name:?}, which channel {channel_id:?} draws; it is drawn empty",
                filled.record_id
            ),
        ));
    }
    for cut in &filler.truncated {
        diagnostics.push(finding(
            Severity::Warning,
            "text-truncated",
            here.clone(),
            Some(&cut.element),
            format!(
                "the text of {:?} in record {:?} was cut from {} to {} characters and ends with …",
                cut.element, filled.record_id, cut.chars, cut.kept
            ),
        ));
    }
    for dropped in filler.dropped.iter().filter(|d| d.kind == "beyond-max") {
        diagnostics.push(finding(
            Severity::Warning,
            "items-dropped",
            here.clone(),
            Some(&dropped.element),
            dropped.reason.clone(),
        ));
    }
    Ok(Instance {
        channel: channel_id.to_owned(),
        spec,
        dropped: filler.dropped,
        truncated: filler.truncated,
        missing_fields: missing,
        bindings: filler.bindings,
        bound_assets,
        diagnostics,
    })
}

fn collect_assets(elements: &[Value], out: &mut HashSet<String>) {
    for element in elements {
        if let Some(asset) = element["asset"].as_str() {
            out.insert(asset.to_owned());
        }
        if let Some(children) = element["children"].as_array() {
            collect_assets(children, out);
        }
    }
}
