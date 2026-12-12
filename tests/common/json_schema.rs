//! A small JSON Schema checker for the keywords the schemas in schemas/1.0
//! use (no extra dependency). A copy of the one in tests/sdk.rs, with
//! `anyOf`, `allOf`, `maxLength`, `propertyNames` and
//! `additionalProperties: false` added.

#![allow(dead_code)]

use std::path::PathBuf;

use serde_json::Value;

pub struct Schemas {
    pub root: PathBuf,
}

impl Schemas {
    fn load(&self, file: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.root.join(file)).unwrap()).unwrap()
    }

    /// `file` may name a part of the schema: `recipe-run.schema.json#/$defs/x`.
    pub fn check(&self, file: &str, instance: &Value) -> Vec<String> {
        let (file, fragment) = file.split_once('#').unwrap_or((file, ""));
        let document = self.load(file);
        if !fragment.is_empty() {
            let (base, target) = self.resolve(&document, &format!("#{fragment}"));
            let mut errors = Vec::new();
            self.walk(&base, &target, instance, "$", &mut errors);
            return errors;
        }
        let mut errors = Vec::new();
        self.walk(&document, &document, instance, "$", &mut errors);
        errors
    }

    fn resolve(&self, document: &Value, reference: &str) -> (Value, Value) {
        let (file, fragment) = reference.split_once('#').unwrap_or((reference, ""));
        let base = if file.is_empty() {
            document.clone()
        } else {
            self.load(file)
        };
        let mut target = base.clone();
        for part in fragment.split('/').filter(|part| !part.is_empty()) {
            target = target[part].clone();
        }
        (base, target)
    }

    fn walk(
        &self,
        document: &Value,
        schema: &Value,
        value: &Value,
        path: &str,
        errors: &mut Vec<String>,
    ) {
        if schema == &Value::Bool(false) {
            errors.push(format!("{path}: not allowed"));
            return;
        }
        let Some(schema) = schema.as_object() else {
            return;
        };
        if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
            let (base, target) = self.resolve(document, reference);
            self.walk(&base, &target, value, path, errors);
        }
        if let Some(kind) = schema.get("type") {
            let kinds: Vec<&str> = match kind {
                Value::String(kind) => vec![kind.as_str()],
                Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            let matches = kinds.iter().any(|kind| match *kind {
                "object" => value.is_object(),
                "array" => value.is_array(),
                "string" => value.is_string(),
                "number" => value.is_number(),
                "integer" => value.is_u64() || value.is_i64(),
                "boolean" => value.is_boolean(),
                "null" => value.is_null(),
                _ => false,
            });
            if !matches {
                errors.push(format!("{path}: not {kinds:?}"));
                return;
            }
        }
        if let Some(constant) = schema.get("const")
            && constant != value
        {
            errors.push(format!("{path}: not {constant}"));
        }
        if let Some(options) = schema.get("enum").and_then(Value::as_array)
            && !options.contains(value)
        {
            errors.push(format!("{path}: {value} is not one of {options:?}"));
        }
        if let Some(not) = schema.get("not") {
            let mut inner = Vec::new();
            self.walk(document, not, value, path, &mut inner);
            if inner.is_empty() {
                errors.push(format!("{path}: matches what it must not"));
            }
        }
        if let Some(options) = schema.get("oneOf").and_then(Value::as_array) {
            let matching = options
                .iter()
                .filter(|option| {
                    let mut inner = Vec::new();
                    self.walk(document, option, value, path, &mut inner);
                    inner.is_empty()
                })
                .count();
            if matching != 1 {
                errors.push(format!("{path}: matches {matching} of oneOf"));
            }
        }
        if let Some(options) = schema.get("anyOf").and_then(Value::as_array) {
            let matching = options.iter().any(|option| {
                let mut inner = Vec::new();
                self.walk(document, option, value, path, &mut inner);
                inner.is_empty()
            });
            if !matching {
                errors.push(format!("{path}: matches none of anyOf"));
            }
        }
        if let Some(all) = schema.get("allOf").and_then(Value::as_array) {
            for option in all {
                self.walk(document, option, value, path, errors);
            }
        }
        if let Some(number) = value.as_f64() {
            if let Some(minimum) = schema.get("minimum").and_then(Value::as_f64)
                && number < minimum
            {
                errors.push(format!("{path}: below {minimum}"));
            }
            if let Some(maximum) = schema.get("maximum").and_then(Value::as_f64)
                && number > maximum
            {
                errors.push(format!("{path}: above {maximum}"));
            }
            if let Some(minimum) = schema.get("exclusiveMinimum").and_then(Value::as_f64)
                && number <= minimum
            {
                errors.push(format!("{path}: not above {minimum}"));
            }
        }
        if let Some(text) = value.as_str() {
            if let Some(length) = schema.get("minLength").and_then(Value::as_u64)
                && (text.chars().count() as u64) < length
            {
                errors.push(format!("{path}: shorter than {length}"));
            }
            if let Some(length) = schema.get("maxLength").and_then(Value::as_u64)
                && (text.chars().count() as u64) > length
            {
                errors.push(format!("{path}: longer than {length}"));
            }
            if let Some(pattern) = schema.get("pattern").and_then(Value::as_str)
                && !pattern_matches(pattern, text)
            {
                errors.push(format!("{path}: {text:?} does not match {pattern}"));
            }
        }
        if let Some(items) = value.as_array() {
            if let Some(minimum) = schema.get("minItems").and_then(Value::as_u64)
                && (items.len() as u64) < minimum
            {
                errors.push(format!("{path}: fewer than {minimum} items"));
            }
            if let Some(maximum) = schema.get("maxItems").and_then(Value::as_u64)
                && (items.len() as u64) > maximum
            {
                errors.push(format!("{path}: more than {maximum} items"));
            }
            if let Some(item_schema) = schema.get("items") {
                for (position, item) in items.iter().enumerate() {
                    self.walk(
                        document,
                        item_schema,
                        item,
                        &format!("{path}[{position}]"),
                        errors,
                    );
                }
            }
        }
        if let Some(map) = value.as_object() {
            for required in schema
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let key = required.as_str().unwrap();
                if !map.contains_key(key) {
                    errors.push(format!("{path}: {key} is required"));
                }
            }
            let properties = schema.get("properties").and_then(Value::as_object);
            if let Some(names) = schema.get("propertyNames") {
                for key in map.keys() {
                    self.walk(
                        document,
                        names,
                        &Value::String(key.clone()),
                        &format!("{path}.{key}"),
                        errors,
                    );
                }
            }
            for (key, item) in map {
                if let Some(property) = properties.and_then(|properties| properties.get(key)) {
                    self.walk(document, property, item, &format!("{path}.{key}"), errors);
                } else if let Some(additional) = schema.get("additionalProperties") {
                    self.walk(document, additional, item, &format!("{path}.{key}"), errors);
                }
            }
        }
    }
}

/// A character set and how many times it repeats (at least, at most).
type Atom = (Vec<(char, char)>, usize, usize);

/// The patterns the schemas use: anchors, literals, `\.`, `[...]` classes
/// with ranges, and `{n}`, `{n,}` and `+` quantifiers.
pub fn pattern_matches(pattern: &str, text: &str) -> bool {
    let pattern = pattern
        .strip_prefix('^')
        .unwrap()
        .strip_suffix('$')
        .unwrap();
    let mut atoms: Vec<Atom> = Vec::new();
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let set = match chars[i] {
            '[' => {
                let mut set = Vec::new();
                i += 1;
                while chars[i] != ']' {
                    if chars.get(i + 1) == Some(&'-') && chars[i + 2] != ']' {
                        set.push((chars[i], chars[i + 2]));
                        i += 3;
                    } else {
                        set.push((chars[i], chars[i]));
                        i += 1;
                    }
                }
                set
            }
            '\\' => {
                i += 1;
                vec![(chars[i], chars[i])]
            }
            c => vec![(c, c)],
        };
        i += 1;
        let (mut low, mut high) = (1, 1);
        if chars.get(i) == Some(&'+') {
            high = usize::MAX;
            i += 1;
        } else if chars.get(i) == Some(&'{') {
            let close = i + chars[i..].iter().position(|c| *c == '}').unwrap();
            let inside: String = chars[i + 1..close].iter().collect();
            match inside.split_once(',') {
                Some((a, "")) => (low, high) = (a.parse().unwrap(), usize::MAX),
                Some((a, b)) => (low, high) = (a.parse().unwrap(), b.parse().unwrap()),
                None => (low, high) = (inside.parse().unwrap(), inside.parse().unwrap()),
            }
            i = close + 1;
        }
        atoms.push((set, low, high));
    }
    fn matches(atoms: &[Atom], text: &[char]) -> bool {
        let Some(((set, low, high), rest)) = atoms.split_first() else {
            return text.is_empty();
        };
        let run = text
            .iter()
            .take_while(|c| set.iter().any(|(a, b)| (*a..=*b).contains(*c)))
            .count()
            .min(*high);
        (*low..=run)
            .rev()
            .any(|taken| matches(rest, &text[taken..]))
    }
    matches(&atoms, &text.chars().collect::<Vec<_>>())
}
