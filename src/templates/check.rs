//! Checking a template before any record is drawn.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use super::bind::{CopyProvider, NoCopy, fill, finding, instantiate, placeholders, sample_record};
use super::data::DataSet;
use super::format::{number_style, valid_date_pattern};
use super::model::{BrandStatus, Condition, FieldKind, FieldSource, TEMPLATE_VERSION, Template};
use crate::visual_spec::{Diagnostic, Severity, has_errors, valid_id, validate_structure};

/// The formats a channel may ask for.
pub const FORMAT_NAMES: [&str; 4] = ["svg", "png", "pdf", "pptx"];

/// Whether `name` can be a file name: letters of any script, digits, `_`,
/// `-` and `.`, not starting with `.`, at most 128 bytes.
#[must_use]
pub fn valid_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .chars()
            .all(|character| character.is_alphanumeric() || "_-.".contains(character))
}

fn pointer(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

struct Checker<'a> {
    template: &'a Template,
    diagnostics: Vec<Diagnostic>,
    /// Element ids, with the ids of the repeated elements they are in.
    elements: HashMap<String, Vec<String>>,
}

impl Checker<'_> {
    fn error(&mut self, code: &'static str, path: impl Into<String>, message: impl Into<String>) {
        self.diagnostics
            .push(finding(Severity::Error, code, path, None, message));
    }

    fn warning(&mut self, code: &'static str, path: impl Into<String>, message: impl Into<String>) {
        self.diagnostics
            .push(finding(Severity::Warning, code, path, None, message));
    }

    fn fields(&mut self) {
        let template = self.template;
        if !valid_id(&template.id) {
            self.error(
                "invalid-id",
                "/id",
                format!("{:?} is not a valid template id", template.id),
            );
        }
        match template.fields.get(&template.record_id) {
            None => self.error(
                "undefined-field",
                "/record_id",
                format!(
                    "record_id names {:?}, which is not a field",
                    template.record_id
                ),
            ),
            Some(field)
                if !matches!(field.kind(), FieldKind::Text | FieldKind::Number)
                    || field.source == FieldSource::Generated =>
            {
                self.error(
                    "invalid-field",
                    "/record_id",
                    "the record id must be a text or number field read from the data",
                );
            }
            Some(_) => {}
        }
        let (_, known) = number_style(template.locale());
        if !known {
            self.warning(
                "unknown-locale",
                "/locale",
                format!(
                    "numbers for {:?} are written the English way: the locale is not in the table",
                    template.locale()
                ),
            );
        }
        for (name, field) in &template.fields {
            let here = format!("/fields/{}", pointer(name));
            if !valid_id(name) {
                self.error(
                    "invalid-id",
                    here.clone(),
                    format!("{name:?} is not a valid field name"),
                );
            }
            let kind = field.kind();
            if field.source == FieldSource::Generated && kind != FieldKind::Text {
                self.error(
                    "invalid-field",
                    here.clone(),
                    format!(
                        "{name:?} is a {} field; only text may be generated, so prices, codes and dates come from the data",
                        kind.name()
                    ),
                );
            }
            if kind == FieldKind::Money {
                match (&field.currency, &field.currency_field) {
                    (Some(_), Some(_)) | (None, None) => self.error(
                        "invalid-field",
                        here.clone(),
                        format!("money field {name:?} needs one of currency and currency_field"),
                    ),
                    (Some(code), None)
                        if code.len() != 3 || !code.chars().all(|c| c.is_ascii_uppercase()) =>
                    {
                        self.error(
                            "invalid-field",
                            here.clone(),
                            format!("{code:?} is not an ISO 4217 currency code"),
                        );
                    }
                    (None, Some(other)) => {
                        if template
                            .fields
                            .get(other)
                            .is_none_or(|f| f.kind() != FieldKind::Text)
                        {
                            self.error(
                                "undefined-field",
                                here.clone(),
                                format!("currency_field {other:?} is not a text field"),
                            );
                        }
                    }
                    _ => {}
                }
            }
            if let Some(pattern) = &field.format
                && !valid_date_pattern(pattern)
            {
                self.error(
                    "invalid-field",
                    here.clone(),
                    format!("{pattern:?} has an unclosed ["),
                );
            }
            if field.decimals.is_some_and(|decimals| decimals > 12) {
                self.error("invalid-field", here.clone(), "decimals may be at most 12");
            }
            if let Some(pattern) = &field.pattern
                && !pattern.contains("{amount}")
            {
                self.error(
                    "invalid-field",
                    here,
                    format!("{pattern:?} has no {{amount}}"),
                );
            }
        }
    }

    fn spec(&mut self) {
        let Some(spec) = self.template.spec.as_object() else {
            self.error("schema", "/spec", "spec must be a visual spec object");
            return;
        };
        let Some(elements) = spec.get("elements").and_then(Value::as_array) else {
            self.error("schema", "/spec/elements", "spec needs an elements array");
            return;
        };
        let elements = elements.clone();
        self.elements(&elements, "/spec/elements", &[]);
        if let Some(Value::Object(assets)) = spec.get("assets") {
            for (id, asset) in assets {
                if let Some(src) = asset["src"].as_str() {
                    self.bindings(src, &format!("/spec/assets/{}/src", pointer(id)), &[]);
                }
            }
        }
        if let Some(Value::Object(meta)) = spec.get("meta") {
            for property in ["title", "description"] {
                if let Some(text) = meta.get(property).and_then(Value::as_str) {
                    self.bindings(text, &format!("/spec/meta/{property}"), &[]);
                }
            }
        }
        if spec.get("canvas").is_none() {
            for (id, channel) in &self.template.channels {
                if channel.canvas.is_none() {
                    self.error(
                        "missing-canvas",
                        format!("/channels/{}", pointer(id)),
                        "the channel has no canvas, and neither has the spec",
                    );
                }
            }
        }
    }

    fn elements(&mut self, elements: &[Value], path: &str, repeats: &[String]) {
        for (index, element) in elements.iter().enumerate() {
            let here = format!("{path}/{index}");
            let Some(id) = element["id"].as_str() else {
                self.error("schema", here, "every element needs an id");
                continue;
            };
            if self.elements.contains_key(id) {
                self.error(
                    "duplicate-id",
                    here.clone(),
                    format!("{id:?} is used twice"),
                );
            }
            let mut inside = repeats.to_vec();
            if self
                .template
                .rules
                .get(id)
                .is_some_and(|rule| rule.repeat.is_some())
            {
                inside.push(id.to_owned());
            }
            self.elements.insert(id.to_owned(), inside.clone());
            for property in ["text", "alt"] {
                if let Some(text) = element[property].as_str() {
                    self.bindings(text, &format!("{here}/{property}"), &inside);
                }
            }
            if let Some(children) = element["children"].as_array() {
                self.elements(children, &format!("{here}/children"), &inside);
            }
        }
    }

    fn bindings(&mut self, text: &str, path: &str, repeats: &[String]) {
        match placeholders(text) {
            Err(at) => self.error(
                "invalid-binding",
                path,
                format!("the {{{{ at byte {at} is not closed with }}}}"),
            ),
            Ok(names) => {
                for name in names {
                    let item = name == "item" || name == "index" || name.starts_with("item.");
                    if item && repeats.is_empty() {
                        self.error(
                            "invalid-binding",
                            path,
                            format!("{{{{{name}}}}} is only known inside a repeated element"),
                        );
                    } else if !item && !self.template.fields.contains_key(&name) {
                        self.error(
                            "undefined-field",
                            path,
                            format!("{{{{{name}}}}} names no field of the template"),
                        );
                    }
                }
            }
        }
    }

    fn condition(&mut self, condition: &Condition, path: &str) {
        let tests = [
            condition.present.is_some(),
            condition.equals.is_some(),
            condition.not_equals.is_some(),
            condition.one_of.is_some(),
            condition.greater_than.is_some(),
            condition.less_than.is_some(),
        ]
        .iter()
        .filter(|set| **set)
        .count();
        let groups = [
            condition.all.is_some(),
            condition.any.is_some(),
            condition.not.is_some(),
        ]
        .iter()
        .filter(|set| **set)
        .count();
        let valid = matches!(
            (&condition.field, tests, groups),
            (Some(_), 1, 0) | (None, 0, 1)
        );
        if !valid {
            self.error(
                "invalid-condition",
                path,
                "give field with one of present, equals, not_equals, in, greater_than and less_than, or one of all, any and not",
            );
        }
        if let Some(name) = &condition.field
            && !self.template.fields.contains_key(name)
        {
            self.error("undefined-field", path, format!("{name:?} is not a field"));
        }
        for (key, list) in [("all", &condition.all), ("any", &condition.any)] {
            for (index, inner) in list.iter().flatten().enumerate() {
                self.condition(inner, &format!("{path}/{key}/{index}"));
            }
        }
        if let Some(inner) = &condition.not {
            self.condition(inner, &format!("{path}/not"));
        }
    }

    fn rules(&mut self, rules: &BTreeMap<String, super::model::Rule>, path: &str) {
        for (id, rule) in rules {
            let here = format!("{path}/{}", pointer(id));
            if !self.elements.contains_key(id) {
                self.error(
                    "undefined-id",
                    here.clone(),
                    format!("no element has the id {id:?}"),
                );
            }
            if let Some(condition) = &rule.visible_when {
                self.condition(condition, &format!("{here}/visible_when"));
            }
            if let Some(repeat) = &rule.repeat {
                match self.template.fields.get(&repeat.field) {
                    Some(field) if field.kind() == FieldKind::List => {}
                    _ => self.error(
                        "invalid-rule",
                        format!("{here}/repeat"),
                        format!("{:?} is not a list field", repeat.field),
                    ),
                }
                if repeat.max == Some(0) {
                    self.error(
                        "invalid-rule",
                        format!("{here}/repeat/max"),
                        "max must be at least 1",
                    );
                }
                if path == "/rules" && !self.in_laid_out_group(id) {
                    self.warning(
                        "repeat-without-layout",
                        format!("{here}/repeat"),
                        format!("{id:?} is not in a group with a layout, so its copies are drawn on top of each other"),
                    );
                }
            }
            if rule.max_chars == Some(0) {
                self.error(
                    "invalid-rule",
                    format!("{here}/max_chars"),
                    "max_chars must be at least 1",
                );
            }
        }
    }

    fn in_laid_out_group(&self, id: &str) -> bool {
        fn parent<'a>(
            elements: &'a [Value],
            id: &str,
            up: Option<&'a str>,
        ) -> Option<Option<&'a str>> {
            for element in elements {
                if element["id"] == id {
                    return Some(up);
                }
                if let Some(children) = element["children"].as_array()
                    && let Some(found) = parent(children, id, element["id"].as_str())
                {
                    return Some(found);
                }
            }
            None
        }
        let elements = self.template.spec["elements"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let Some(Some(group)) = parent(&elements, id, None) else {
            return false;
        };
        let has_layout = |placement: Option<&Value>| {
            placement.is_some_and(|placement| placement.get("layout").is_some())
        };
        has_layout(self.template.spec["placement"].get(group))
            || self.template.channels.values().any(|channel| {
                channel
                    .placement
                    .get(group)
                    .is_some_and(|p| p.layout.is_some())
            })
    }

    fn channels(&mut self) {
        if self.template.channels.is_empty() {
            self.error(
                "schema",
                "/channels",
                "the template needs at least one channel",
            );
        }
        let channels = self.template.channels.clone();
        for (id, channel) in &channels {
            let here = format!("/channels/{}", pointer(id));
            if !valid_file_name(id) {
                self.error(
                    "invalid-id",
                    here.clone(),
                    format!("{id:?} cannot be a file name: use letters, digits, _, - and ."),
                );
            }
            for hidden in &channel.hide {
                if !self.elements.contains_key(hidden) {
                    self.error(
                        "undefined-id",
                        format!("{here}/hide"),
                        format!("no element has the id {hidden:?}"),
                    );
                }
            }
            for (key, ids) in [
                ("placement", channel.placement.keys().collect::<Vec<_>>()),
                ("styles", channel.styles.keys().collect()),
            ] {
                for element in ids {
                    if !self.elements.contains_key(element) {
                        self.error(
                            "undefined-id",
                            format!("{here}/{key}/{}", pointer(element)),
                            format!("no element has the id {element:?}"),
                        );
                    }
                }
            }
            self.rules(&channel.rules, &format!("{here}/rules"));
            for format in &channel.formats {
                if !FORMAT_NAMES.contains(&format.trim().to_ascii_lowercase().as_str()) {
                    self.error(
                        "invalid-format",
                        format!("{here}/formats"),
                        format!("{format:?} is not svg, png, pdf or pptx"),
                    );
                }
            }
        }
    }
}

/// Every problem `template` has that can be seen without data: unknown
/// fields and elements, bindings to fields that do not exist, rules on the
/// wrong kind of field, and, when those allow it, the visual spec each
/// channel makes from the template's `example` record (or a record of
/// sample values).
#[must_use]
pub fn check_template(template: &Template) -> Vec<Diagnostic> {
    let mut checker = Checker {
        template,
        diagnostics: Vec::new(),
        elements: HashMap::new(),
    };
    if template.template_version != TEMPLATE_VERSION {
        checker.error(
            "unsupported-version",
            "/template_version",
            format!(
                "template_version {:?} is not {TEMPLATE_VERSION:?}",
                template.template_version
            ),
        );
    }
    checker.fields();
    checker.spec();
    checker.rules(&template.rules, "/rules");
    checker.channels();
    if template
        .brand
        .as_ref()
        .is_some_and(|brand| brand.status == BrandStatus::Candidate)
    {
        checker.warning(
            "brand-unconfirmed",
            "/brand/status",
            "the brand settings are candidates no one has confirmed",
        );
    }
    let mut diagnostics = checker.diagnostics;
    if has_errors(&diagnostics) {
        return diagnostics;
    }
    let record = sample_record(template);
    let (filled, problems) = fill(template, &record, &NoCopy);
    diagnostics.extend(problems.into_iter().map(|mut problem| {
        problem.message = format!("example record: {}", problem.message);
        problem
    }));
    let mut seen = HashSet::new();
    for channel in template.channels.keys() {
        match instantiate(template, channel, &filled) {
            Ok(instance) => {
                for mut diagnostic in validate_structure(&instance.spec) {
                    diagnostic.message = format!("channel {channel:?}: {}", diagnostic.message);
                    diagnostic.path =
                        format!("/channels/{} ({})", pointer(channel), diagnostic.path);
                    if seen.insert(diagnostic.to_string()) {
                        diagnostics.push(diagnostic);
                    }
                }
            }
            Err(problems) => diagnostics.extend(problems),
        }
    }
    diagnostics
}

/// [`check_template`], then every record of `data` read and filled for
/// every channel without drawing: missing and unreadable values, missing
/// fields a channel draws, cut text and list items past a repeat's `max`.
#[must_use]
pub fn check_records(
    template: &Template,
    data: &DataSet,
    copy: &dyn CopyProvider,
) -> Vec<Diagnostic> {
    let mut diagnostics = check_template(template);
    if has_errors(&diagnostics) {
        return diagnostics;
    }
    for record in &data.records {
        let (filled, problems) = fill(template, record, copy);
        let failed = has_errors(&problems);
        diagnostics.extend(problems);
        if failed {
            continue;
        }
        for channel in template.channels.keys() {
            match instantiate(template, channel, &filled) {
                Ok(instance) => diagnostics.extend(instance.diagnostics),
                Err(problems) => diagnostics.extend(problems),
            }
        }
    }
    diagnostics
}
