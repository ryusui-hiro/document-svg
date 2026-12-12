//! The first phase: is the recipe well formed, are its references, types
//! and units consistent, does it stay within the engine's limits, does it
//! ask for anything this version cannot run, and are the variables given
//! of the declared types?
//!
//! A step is only ever one of [`Step::TYPES`]; a step of another type, or
//! with a key its type does not have (a free-text instruction, say), is an
//! error and the recipe is not run at all, not run without it.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::definition::{
    CompareOp, Condition, ConfirmationStatus, Effect, OutputSpec, PACKAGE_KIND, RECIPE_KIND,
    RecipeDefinition, RuleStatus, Step, TargetBy, TargetSpec, ValueRelation, ValueType,
};
use super::run::{Issue, TypedValue};
use super::units;

/// The schema version this engine writes and reads.
pub const RECIPE_SCHEMA_VERSION: &str = "1.0";

/// Bounds no recipe may raise.
pub mod limits {
    pub const MAX_DOCUMENTS: usize = 8;
    pub const MAX_STEPS: usize = 64;
    pub const MAX_VARIABLES: usize = 64;
    pub const MAX_EXCEPTIONS: usize = 64;
    pub const MAX_EXTERNAL_STEPS: usize = 16;
    /// Default and largest number of candidates kept for one target.
    pub const DEFAULT_CANDIDATES: usize = 20;
    pub const MAX_CANDIDATES: usize = 50;
    /// Default and largest number of proposals of one run.
    pub const DEFAULT_PROPOSALS: usize = 100;
    pub const MAX_PROPOSALS: usize = 500;
    /// Longest label, heading, text or template, in characters.
    pub const MAX_TEXT: usize = 2_000;
    /// Deepest nesting of exception conditions.
    pub const MAX_CONDITION_DEPTH: usize = 8;
}

/// What [`validate_value`] or [`validate`] found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeValidation {
    pub valid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    pub errors: usize,
    pub warnings: usize,
    /// Step types this version does not run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsupported_steps: Vec<String>,
    pub issues: Vec<Issue>,
}

impl RecipeValidation {
    fn from_issues(issues: Vec<Issue>, recipe: Option<&RecipeDefinition>) -> Self {
        let errors = issues.iter().filter(|issue| issue.is_error()).count();
        let unsupported_steps = issues
            .iter()
            .filter(|issue| issue.code == "unsupported_step")
            .map(|issue| {
                issue
                    .message
                    .split('"')
                    .nth(1)
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        Self {
            valid: errors == 0,
            recipe_id: recipe.map(|recipe| recipe.recipe_id.clone()),
            revision: recipe.map(|recipe| recipe.revision),
            digest: recipe.map(RecipeDefinition::digest),
            errors,
            warnings: issues.len() - errors,
            unsupported_steps,
            issues,
        }
    }
}

fn parse_item<T: DeserializeOwned>(value: &Value, path: &str, issues: &mut Vec<Issue>) -> bool {
    match serde_json::from_value::<T>(value.clone()) {
        Ok(_) => true,
        Err(error) => {
            issues.push(Issue::error("invalid_recipe", path, error.to_string()));
            false
        }
    }
}

/// Checks recipe JSON and, when `variables` (an object of name to value)
/// is given, the values for it. Returns the recipe when it parses.
#[must_use]
pub fn validate_value(
    value: &Value,
    variables: Option<&Value>,
) -> (Option<RecipeDefinition>, RecipeValidation) {
    let mut issues = Vec::new();
    let Some(object) = value.as_object() else {
        issues.push(Issue::error(
            "invalid_recipe",
            "$",
            "a recipe is a JSON object",
        ));
        return (None, RecipeValidation::from_issues(issues, None));
    };
    if object.get("kind").and_then(Value::as_str) == Some(PACKAGE_KIND) {
        issues.push(Issue::error(
            "invalid_recipe",
            "$.kind",
            "this is a recipe package; validate its recipe",
        ));
        return (None, RecipeValidation::from_issues(issues, None));
    }
    match object.get("schemaVersion").and_then(Value::as_str) {
        Some(version) if major(version) == Some(1) => {
            if version != RECIPE_SCHEMA_VERSION {
                issues.push(Issue::warning(
                    "newer_schema_version",
                    "$.schemaVersion",
                    format!(
                        "written for schema {version}; this engine reads {RECIPE_SCHEMA_VERSION}, and refuses any key it does not know rather than ignoring it"
                    ),
                ));
            }
        }
        Some(version) => {
            issues.push(Issue::error(
                "unsupported_schema_version",
                "$.schemaVersion",
                format!("schema {version} is not read by this engine, which reads 1.x"),
            ));
            return (None, RecipeValidation::from_issues(issues, None));
        }
        None => issues.push(Issue::error(
            "invalid_recipe",
            "$.schemaVersion",
            "schemaVersion is required",
        )),
    }
    let mut parts_ok = true;
    if let Some(steps) = object.get("steps").and_then(Value::as_array) {
        for (position, step) in steps.iter().enumerate() {
            let path = format!("$.steps[{position}]");
            match step.get("type").and_then(Value::as_str) {
                Some(kind) if Step::TYPES.contains(&kind) => {
                    parts_ok &= parse_item::<Step>(step, &path, &mut issues);
                }
                Some(kind) => {
                    parts_ok = false;
                    issues.push(Issue::error(
                        "unsupported_step",
                        format!("{path}.type"),
                        format!(
                            "the step type \"{kind}\" is not run by this engine, which runs {}; the recipe is refused rather than run without it",
                            Step::TYPES.join(", ")
                        ),
                    ));
                }
                None => {
                    parts_ok = false;
                    issues.push(Issue::error(
                        "invalid_recipe",
                        format!("{path}.type"),
                        "every step has a type; a step is never free text",
                    ));
                }
            }
        }
    }
    for (key, check) in [
        (
            "documents",
            parse_item::<super::definition::DocumentRole>
                as fn(&Value, &str, &mut Vec<Issue>) -> bool,
        ),
        ("variables", parse_item::<super::definition::VariableDef>),
        ("exceptions", parse_item::<super::definition::ExceptionRule>),
        ("outputs", parse_item::<super::definition::OutputDef>),
    ] {
        if let Some(items) = object.get(key).and_then(Value::as_array) {
            for (position, item) in items.iter().enumerate() {
                parts_ok &= check(item, &format!("$.{key}[{position}]"), &mut issues);
            }
        }
    }
    let recipe = match serde_json::from_value::<RecipeDefinition>(value.clone()) {
        Ok(recipe) => Some(recipe),
        Err(error) => {
            if parts_ok {
                issues.push(Issue::error("invalid_recipe", "$", error.to_string()));
            }
            None
        }
    };
    let Some(recipe) = recipe else {
        return (None, RecipeValidation::from_issues(issues, None));
    };
    let given: Option<BTreeMap<String, Value>> = match variables {
        None | Some(Value::Null) => None,
        Some(Value::Object(map)) => Some(map.clone().into_iter().collect()),
        Some(_) => {
            issues.push(Issue::error(
                "invalid_variable",
                "variables",
                "variables are an object of name to value",
            ));
            None
        }
    };
    let report = validate(&recipe, given.as_ref());
    issues.extend(report.issues);
    (
        Some(recipe.clone()),
        RecipeValidation::from_issues(issues, Some(&recipe)),
    )
}

fn major(version: &str) -> Option<u64> {
    version.split('.').next()?.parse().ok()
}

/// What a step yields, as far as can be told before running it.
#[derive(Clone, Debug, PartialEq)]
enum Yield {
    /// An element of the document role.
    Element(String),
    /// A value of this type, in this unit when known.
    Value(ValueType, Option<String>),
    Outcome,
    Nothing,
}

struct Checker<'a> {
    recipe: &'a RecipeDefinition,
    issues: Vec<Issue>,
    roles: HashSet<&'a str>,
    variables: HashMap<&'a str, (ValueType, Option<String>)>,
    used_variables: HashSet<String>,
    yields: HashMap<&'a str, Yield>,
}

/// Checks a parsed recipe and, when given, the variable values for it.
#[must_use]
pub fn validate(
    recipe: &RecipeDefinition,
    variables: Option<&BTreeMap<String, Value>>,
) -> RecipeValidation {
    let mut checker = Checker {
        recipe,
        issues: Vec::new(),
        roles: HashSet::new(),
        variables: HashMap::new(),
        used_variables: HashSet::new(),
        yields: HashMap::new(),
    };
    checker.header();
    checker.documents();
    checker.declared_variables();
    checker.steps();
    checker.required_items();
    checker.outputs();
    checker.exceptions();
    checker.limits();
    for variable in &recipe.variables {
        if !checker.used_variables.contains(&variable.name) {
            checker.issues.push(Issue::warning(
                "unused_variable",
                format!("$.variables[{}]", variable.name),
                format!("no step reads the variable {:?}", variable.name),
            ));
        }
    }
    if let Some(given) = variables {
        let (_, issues) = bind_variables(recipe, given);
        checker.issues.extend(issues);
    }
    RecipeValidation::from_issues(checker.issues, Some(recipe))
}

impl<'a> Checker<'a> {
    fn error(&mut self, code: &str, path: impl Into<String>, message: impl Into<String>) {
        self.issues.push(Issue::error(code, path, message));
    }

    fn warning(&mut self, code: &str, path: impl Into<String>, message: impl Into<String>) {
        self.issues.push(Issue::warning(code, path, message));
    }

    fn text(&mut self, path: &str, text: &str) {
        if text.trim().is_empty() {
            self.error("invalid_recipe", path, "must not be empty");
        } else if text.chars().count() > limits::MAX_TEXT {
            self.error(
                "limit_exceeded",
                path,
                format!("longer than {} characters", limits::MAX_TEXT),
            );
        }
    }

    fn header(&mut self) {
        let recipe = self.recipe;
        if major(&recipe.schema_version) != Some(1) {
            self.error(
                "unsupported_schema_version",
                "$.schemaVersion",
                format!(
                    "schema {} is not read by this engine, which reads 1.x",
                    recipe.schema_version
                ),
            );
        }
        if recipe.kind != RECIPE_KIND {
            self.error(
                "invalid_recipe",
                "$.kind",
                format!("kind is {RECIPE_KIND:?}"),
            );
        }
        self.text("$.recipeId", &recipe.recipe_id);
        if recipe.revision == 0 {
            self.error("invalid_recipe", "$.revision", "revisions start at 1");
        }
        if recipe.confirmation.status == ConfirmationStatus::Deprecated {
            self.error(
                "deprecated_recipe",
                "$.confirmation.status",
                "the recipe is retired and is not run",
            );
        }
    }

    fn documents(&mut self) {
        let recipe = self.recipe;
        if recipe.documents.is_empty() {
            self.error(
                "invalid_recipe",
                "$.documents",
                "a recipe reads at least one document",
            );
        }
        if recipe.documents.len() > limits::MAX_DOCUMENTS {
            self.error(
                "limit_exceeded",
                "$.documents",
                format!("at most {} documents", limits::MAX_DOCUMENTS),
            );
        }
        if recipe.documents.iter().filter(|role| role.annotate).count() > 1 {
            self.error(
                "invalid_recipe",
                "$.documents",
                "only one document is annotated",
            );
        }
        for (position, role) in recipe.documents.iter().enumerate() {
            let path = format!("$.documents[{position}]");
            self.text(&format!("{path}.role"), &role.role);
            self.text(&format!("{path}.family"), &role.family);
            if !self.roles.insert(role.role.as_str()) {
                self.error(
                    "duplicate_id",
                    format!("{path}.role"),
                    format!("the role {:?} is declared twice", role.role),
                );
            }
            for marker in role.markers.all.iter().chain(&role.markers.none) {
                self.text(&format!("{path}.markers"), marker);
            }
        }
    }

    fn declared_variables(&mut self) {
        let recipe = self.recipe;
        if recipe.variables.len() > limits::MAX_VARIABLES {
            self.error(
                "limit_exceeded",
                "$.variables",
                format!("at most {} variables", limits::MAX_VARIABLES),
            );
        }
        for (position, variable) in recipe.variables.iter().enumerate() {
            let path = format!("$.variables[{position}]");
            self.text(&format!("{path}.name"), &variable.name);
            let unit = match (variable.value_type, &variable.unit) {
                (ValueType::Quantity, None) => {
                    self.error(
                        "invalid_variable",
                        format!("{path}.unit"),
                        "a quantity variable names the unit its value is given in",
                    );
                    None
                }
                (ValueType::Quantity, Some(unit)) => match units::find(unit) {
                    Some(found) => Some(found.symbol.to_string()),
                    None => {
                        self.error(
                            "unknown_unit",
                            format!("{path}.unit"),
                            format!("unknown unit {unit:?}"),
                        );
                        None
                    }
                },
                (_, Some(_)) => {
                    self.warning(
                        "ignored",
                        format!("{path}.unit"),
                        "only a quantity has a unit",
                    );
                    None
                }
                (_, None) => None,
            };
            if self
                .variables
                .insert(variable.name.as_str(), (variable.value_type, unit))
                .is_some()
            {
                self.error(
                    "duplicate_id",
                    format!("{path}.name"),
                    format!("the variable {:?} is declared twice", variable.name),
                );
            }
            if let Some(default) = &variable.default
                && let Err(message) = typed_variable(variable, default)
            {
                self.error("invalid_variable", format!("{path}.default"), message);
            }
        }
    }

    /// The type of an operand, as far as known, and whether it exists.
    fn operand(
        &mut self,
        path: &str,
        operand: &super::definition::Operand,
        before: &HashSet<&str>,
    ) -> Yield {
        use super::definition::Operand;
        match operand {
            Operand::Step(reference) => {
                if !before.contains(reference.step.as_str()) {
                    let code = if self.recipe.step(&reference.step).is_some() {
                        "forward_reference"
                    } else {
                        "unknown_reference"
                    };
                    self.error(
                        code,
                        path,
                        format!(
                            "{:?} is not a step before this one; steps only read earlier steps",
                            reference.step
                        ),
                    );
                    return Yield::Nothing;
                }
                self.yields
                    .get(reference.step.as_str())
                    .cloned()
                    .unwrap_or(Yield::Nothing)
            }
            Operand::Variable(reference) => {
                self.used_variables.insert(reference.variable.clone());
                match self.variables.get(reference.variable.as_str()) {
                    Some((value_type, unit)) => Yield::Value(*value_type, unit.clone()),
                    None => {
                        self.error(
                            "unknown_reference",
                            path,
                            format!("no variable is called {:?}", reference.variable),
                        );
                        Yield::Nothing
                    }
                }
            }
            Operand::Literal(literal) => match (&literal.value, &literal.unit) {
                (Value::Number(_), Some(unit)) => match units::find(unit) {
                    Some(found) => Yield::Value(ValueType::Quantity, Some(found.symbol.into())),
                    None => {
                        self.error("unknown_unit", path, format!("unknown unit {unit:?}"));
                        Yield::Nothing
                    }
                },
                (Value::Number(_), None) => Yield::Value(ValueType::Number, None),
                (Value::String(_), None) => Yield::Value(ValueType::String, None),
                (Value::Bool(_), None) => Yield::Value(ValueType::Boolean, None),
                _ => {
                    self.error(
                        "invalid_recipe",
                        path,
                        "a literal is a string, a number (with an optional unit) or a boolean",
                    );
                    Yield::Nothing
                }
            },
        }
    }

    fn target(&mut self, path: &str, target: &TargetSpec, before: &HashSet<&str>) -> String {
        let role = target
            .document
            .clone()
            .or_else(|| self.recipe.annotated_role().map(str::to_string))
            .unwrap_or_default();
        if !self.roles.contains(role.as_str()) {
            self.error(
                "unknown_reference",
                format!("{path}.document"),
                format!("no document has the role {role:?}"),
            );
        }
        let needs: &[(&str, bool)] = match target.by {
            TargetBy::Label => &[("label", target.label.is_some())],
            TargetBy::Column => &[
                ("column", target.column.is_some()),
                ("row", target.row.is_some()),
            ],
            TargetBy::Text => &[("text", target.text.is_some())],
            TargetBy::Source => &[("sourceId", target.source_id.is_some())],
            TargetBy::Element => &[("elementId", target.element_id.is_some())],
        };
        for (key, present) in needs {
            if !present {
                self.error(
                    "invalid_recipe",
                    format!("{path}.{key}"),
                    format!("a target found by {:?} needs {key}", target.by),
                );
            }
        }
        let extras = [
            ("label", target.label.is_some(), TargetBy::Label),
            ("value", target.value.is_some(), TargetBy::Label),
            ("column", target.column.is_some(), TargetBy::Column),
            ("row", target.row.is_some(), TargetBy::Column),
            ("text", target.text.is_some(), TargetBy::Text),
            ("sourceId", target.source_id.is_some(), TargetBy::Source),
            ("elementId", target.element_id.is_some(), TargetBy::Element),
        ];
        for (key, present, by) in extras {
            if present && by != target.by {
                self.error(
                    "invalid_recipe",
                    format!("{path}.{key}"),
                    format!(
                        "{key} belongs to a target found by {by:?}, not {:?}",
                        target.by
                    ),
                );
            }
        }
        for (key, text) in [
            ("label", &target.label),
            ("column", &target.column),
            ("text", &target.text),
            ("sourceId", &target.source_id),
            ("elementId", &target.element_id),
            ("under", &target.under),
        ] {
            if let Some(text) = text {
                self.text(&format!("{path}.{key}"), text);
            }
        }
        if let Some(row) = &target.row {
            self.text(&format!("{path}.row.column"), &row.column);
            let key = self.operand(&format!("{path}.row.equals"), &row.equals, before);
            if matches!(key, Yield::Element(_) | Yield::Outcome) {
                self.error(
                    "type_mismatch",
                    format!("{path}.row.equals"),
                    "a row key is a value: extract it first",
                );
            }
        }
        if target.page == Some(0) {
            self.error(
                "invalid_recipe",
                format!("{path}.page"),
                "pages count from 1",
            );
        }
        if let Some(region) = target.within {
            let inside = |v: f64| (0.0..=1.0).contains(&v);
            if !(inside(region.x)
                && inside(region.y)
                && region.width > 0.0
                && region.height > 0.0
                && inside(region.x + region.width)
                && inside(region.y + region.height))
            {
                self.error(
                    "invalid_recipe",
                    format!("{path}.within"),
                    "within is a region of the page in 0..1 of its width and height",
                );
            }
        }
        if target.by == TargetBy::Element {
            self.warning(
                "document_specific_target",
                path,
                "element ids belong to one rendition of one document; a recipe meant for other documents finds its targets by label, column, text or source id",
            );
        }
        if target.value == Some(ValueRelation::Same) && target.by != TargetBy::Label {
            self.error(
                "invalid_recipe",
                format!("{path}.value"),
                "value is for labels",
            );
        }
        role
    }

    fn steps(&mut self) {
        let recipe = self.recipe;
        if recipe.steps.is_empty() {
            self.error(
                "invalid_recipe",
                "$.steps",
                "a recipe has at least one step",
            );
        }
        if recipe.steps.len() > limits::MAX_STEPS {
            self.error(
                "limit_exceeded",
                "$.steps",
                format!("at most {} steps", limits::MAX_STEPS),
            );
        }
        let external = recipe
            .steps
            .iter()
            .filter(|step| matches!(step, Step::External(_)))
            .count();
        if external > limits::MAX_EXTERNAL_STEPS {
            self.error(
                "limit_exceeded",
                "$.steps",
                format!("at most {} external steps", limits::MAX_EXTERNAL_STEPS),
            );
        }
        let annotated = recipe.annotated_role().unwrap_or_default().to_string();
        let mut before: HashSet<&str> = HashSet::new();
        let mut ids: HashSet<&str> = HashSet::new();
        for (position, step) in recipe.steps.iter().enumerate() {
            let path = format!("$.steps[{position}]");
            let id = step.id();
            self.text(&format!("{path}.id"), id);
            if !ids.insert(id) || self.variables.contains_key(id) {
                self.error(
                    "duplicate_id",
                    format!("{path}.id"),
                    format!("{id:?} names another step or a variable"),
                );
            }
            let produced = match step {
                Step::Query(query) => {
                    let role = self.target(&format!("{path}.target"), &query.target, &before);
                    Yield::Element(role)
                }
                Step::Extract(extract) => {
                    match (&extract.target, &extract.from) {
                        (Some(target), None) => {
                            self.target(&format!("{path}.target"), target, &before);
                        }
                        (None, Some(from)) => match self.yields.get(from.as_str()) {
                            Some(Yield::Element(_)) if before.contains(from.as_str()) => {}
                            _ => self.error(
                                "type_mismatch",
                                format!("{path}.from"),
                                format!("{from:?} is not a query step before this one"),
                            ),
                        },
                        _ => self.error(
                            "invalid_recipe",
                            &path,
                            "an extract step has a target or reads a query step (from), not both",
                        ),
                    }
                    if extract.value_type == ValueType::Quantity {
                        if let Some(dimension) = &extract.dimension
                            && !units::dimensions().contains(&dimension.as_str())
                        {
                            self.error(
                                "unknown_unit",
                                format!("{path}.dimension"),
                                format!(
                                    "unknown dimension {dimension:?}; known: {}",
                                    units::dimensions().join(", ")
                                ),
                            );
                        }
                        if let Some(default) = &extract.default_unit {
                            match units::find(default) {
                                None => self.error(
                                    "unknown_unit",
                                    format!("{path}.defaultUnit"),
                                    format!("unknown unit {default:?}"),
                                ),
                                Some(found) => {
                                    if extract
                                        .dimension
                                        .as_ref()
                                        .is_some_and(|dimension| dimension != found.dimension)
                                    {
                                        self.error(
                                            "unit_mismatch",
                                            format!("{path}.defaultUnit"),
                                            format!(
                                                "{} is not a {}",
                                                found.symbol,
                                                extract.dimension.as_deref().unwrap_or_default()
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                    } else if extract.dimension.is_some() || extract.default_unit.is_some() {
                        self.warning(
                            "ignored",
                            &path,
                            "dimension and defaultUnit are for quantities",
                        );
                    }
                    Yield::Value(extract.value_type, None)
                }
                Step::ConvertUnit(convert) => {
                    let input = self.operand(&format!("{path}.input"), &convert.input, &before);
                    let target = units::find(&convert.to);
                    if target.is_none() {
                        self.error(
                            "unknown_unit",
                            format!("{path}.to"),
                            format!("unknown unit {:?}", convert.to),
                        );
                    }
                    match &input {
                        Yield::Value(ValueType::Quantity, Some(unit)) => {
                            if let (Some(from), Some(to)) = (units::find(unit), target)
                                && from.dimension != to.dimension
                            {
                                self.error(
                                    "unit_mismatch",
                                    format!("{path}.to"),
                                    format!(
                                        "{} is a {} and {} a {}; they do not convert",
                                        from.symbol, from.dimension, to.symbol, to.dimension
                                    ),
                                );
                            }
                        }
                        Yield::Value(ValueType::Quantity, None) | Yield::Nothing => {}
                        _ => self.error(
                            "type_mismatch",
                            format!("{path}.input"),
                            "only a quantity converts",
                        ),
                    }
                    Yield::Value(
                        ValueType::Quantity,
                        target.map(|unit| unit.symbol.to_string()),
                    )
                }
                Step::Compare(compare) | Step::Assert(compare) => {
                    let left = self.operand(&format!("{path}.left"), &compare.left, &before);
                    let right = self.operand(&format!("{path}.right"), &compare.right, &before);
                    self.comparison(&path, compare.op, &left, &right, compare.tolerance);
                    Yield::Outcome
                }
                Step::ProposeAnnotation(propose) => {
                    match (
                        before.contains(propose.on.as_str()),
                        self.yields.get(propose.on.as_str()),
                    ) {
                        (true, Some(Yield::Element(role))) if *role == annotated => {}
                        (true, Some(Yield::Value(..)))
                            if self.on_extract_target(&propose.on, &annotated) => {}
                        (true, _) => self.error(
                            "type_mismatch",
                            format!("{path}.on"),
                            format!(
                                "{:?} has no target on the annotated document ({annotated})",
                                propose.on
                            ),
                        ),
                        (false, _) => self.error(
                            "unknown_reference",
                            format!("{path}.on"),
                            format!("{:?} is not a step before this one", propose.on),
                        ),
                    }
                    if let Some(when) = &propose.when {
                        match (
                            before.contains(when.step.as_str()),
                            self.yields.get(when.step.as_str()),
                        ) {
                            (true, Some(Yield::Outcome)) => {}
                            _ => self.error(
                                "type_mismatch",
                                format!("{path}.when.step"),
                                format!(
                                    "{:?} is not a compare or assert step before this one",
                                    when.step
                                ),
                            ),
                        }
                    }
                    self.text(&format!("{path}.body.kind"), &propose.body.kind);
                    for (key, text) in [
                        ("label", &propose.body.label),
                        ("comment", &propose.body.comment),
                    ] {
                        if let Some(text) = text {
                            self.text(&format!("{path}.body.{key}"), text);
                            for name in placeholders(text) {
                                if self.variables.contains_key(name.as_str()) {
                                    self.used_variables.insert(name);
                                } else if !before.contains(name.as_str()) {
                                    self.error(
                                        "unknown_reference",
                                        format!("{path}.body.{key}"),
                                        format!("{{{name}}} is not an earlier step or a variable"),
                                    );
                                }
                            }
                        }
                    }
                    Yield::Nothing
                }
                Step::External(external) => {
                    self.text(&format!("{path}.capability"), &external.capability);
                    for (name, operand) in &external.inputs {
                        let input =
                            self.operand(&format!("{path}.inputs.{name}"), operand, &before);
                        if matches!(input, Yield::Outcome | Yield::Element(_)) {
                            self.error(
                                "type_mismatch",
                                format!("{path}.inputs.{name}"),
                                "an external step reads values; extract them first",
                            );
                        }
                    }
                    self.output_spec(&format!("{path}.output"), &external.output);
                    Yield::Value(
                        external.output.value_type,
                        external
                            .output
                            .unit
                            .as_deref()
                            .and_then(units::find)
                            .map(|unit| unit.symbol.to_string()),
                    )
                }
            };
            self.yields.insert(id, produced);
            before.insert(id);
        }
    }

    fn on_extract_target(&self, id: &str, annotated: &str) -> bool {
        match self.recipe.step(id) {
            Some(Step::Extract(extract)) => {
                let role = match (&extract.target, &extract.from) {
                    (Some(target), _) => target
                        .document
                        .clone()
                        .unwrap_or_else(|| annotated.to_string()),
                    (None, Some(from)) => match self.yields.get(from.as_str()) {
                        Some(Yield::Element(role)) => role.clone(),
                        _ => return false,
                    },
                    _ => return false,
                };
                role == annotated
            }
            _ => false,
        }
    }

    fn comparison(
        &mut self,
        path: &str,
        op: CompareOp,
        left: &Yield,
        right: &Yield,
        tolerance: Option<f64>,
    ) {
        let (Yield::Value(left_type, left_unit), Yield::Value(right_type, right_unit)) =
            (left, right)
        else {
            if matches!(left, Yield::Element(_) | Yield::Outcome)
                || matches!(right, Yield::Element(_) | Yield::Outcome)
            {
                self.error(
                    "type_mismatch",
                    path,
                    "compare reads values: extract them first; to test an outcome use when",
                );
            }
            return;
        };
        if left_type != right_type {
            self.error(
                "type_mismatch",
                path,
                format!(
                    "a {} is compared with a {}",
                    left_type.name(),
                    right_type.name()
                ),
            );
            return;
        }
        if op.is_ordering() && matches!(left_type, ValueType::String | ValueType::Boolean) {
            self.error(
                "type_mismatch",
                format!("{path}.op"),
                format!(
                    "{} values are only compared with eq and ne",
                    left_type.name()
                ),
            );
        }
        if let (Some(a), Some(b)) = (left_unit, right_unit)
            && a != b
        {
            self.error(
                "unit_mismatch",
                path,
                format!("{a} is compared with {b}: convert one explicitly with a convert_unit step first"),
            );
        }
        if let Some(tolerance) = tolerance
            && (!tolerance.is_finite()
                || tolerance < 0.0
                || !matches!(left_type, ValueType::Number | ValueType::Quantity))
        {
            self.error(
                "invalid_recipe",
                format!("{path}.tolerance"),
                "a tolerance is a non-negative number, for numbers and quantities",
            );
        }
    }

    fn output_spec(&mut self, path: &str, output: &OutputSpec) {
        if let Some(unit) = &output.unit {
            if output.value_type != ValueType::Quantity {
                self.warning(
                    "ignored",
                    format!("{path}.unit"),
                    "only a quantity has a unit",
                );
            } else if units::find(unit).is_none() {
                self.error(
                    "unknown_unit",
                    format!("{path}.unit"),
                    format!("unknown unit {unit:?}"),
                );
            }
        }
        if !output.choices.is_empty() && output.value_type != ValueType::String {
            self.error(
                "invalid_recipe",
                format!("{path}.enum"),
                "enum is for strings",
            );
        }
    }

    fn required_items(&mut self) {
        let recipe = self.recipe;
        for (position, item) in recipe.required_items.iter().enumerate() {
            match recipe.step(item) {
                Some(Step::Query(_) | Step::Extract(_)) => {}
                Some(_) => self.error(
                    "type_mismatch",
                    format!("$.requiredItems[{position}]"),
                    format!("{item:?} is not a query or extract step"),
                ),
                None => self.error(
                    "unknown_reference",
                    format!("$.requiredItems[{position}]"),
                    format!("no step is called {item:?}"),
                ),
            }
        }
    }

    fn outputs(&mut self) {
        let recipe = self.recipe;
        let mut names = HashSet::new();
        for (position, output) in recipe.outputs.iter().enumerate() {
            let path = format!("$.outputs[{position}]");
            self.text(&format!("{path}.name"), &output.name);
            if !names.insert(output.name.as_str()) {
                self.error(
                    "duplicate_id",
                    format!("{path}.name"),
                    format!("two outputs are called {:?}", output.name),
                );
            }
            if recipe.step(&output.from).is_none() {
                self.error(
                    "unknown_reference",
                    format!("{path}.from"),
                    format!("no step is called {:?}", output.from),
                );
            }
        }
    }

    fn condition(&mut self, path: &str, condition: &Condition, depth: usize) {
        if depth > limits::MAX_CONDITION_DEPTH {
            self.error(
                "limit_exceeded",
                path,
                format!(
                    "conditions nest at most {} deep",
                    limits::MAX_CONDITION_DEPTH
                ),
            );
            return;
        }
        match condition {
            Condition::DocumentText(text) => {
                self.text(&format!("{path}.documentText"), &text.document_text);
                if let Some(role) = &text.document
                    && !self.roles.contains(role.as_str())
                {
                    self.error(
                        "unknown_reference",
                        format!("{path}.document"),
                        format!("no document has the role {role:?}"),
                    );
                }
            }
            Condition::StepStatus(status) => {
                if self.recipe.step(&status.step).is_none() {
                    self.error(
                        "unknown_reference",
                        format!("{path}.step"),
                        format!("no step is called {:?}", status.step),
                    );
                }
                const STATUSES: [&str; 8] = [
                    "ok",
                    "missing",
                    "ambiguous",
                    "unsupported",
                    "unknown",
                    "skipped",
                    "pending_external",
                    "failed",
                ];
                if !STATUSES.contains(&status.status.as_str()) {
                    self.error(
                        "invalid_recipe",
                        format!("{path}.status"),
                        format!("a step status is one of {}", STATUSES.join(", ")),
                    );
                }
            }
            Condition::StepValue(value) => {
                if self.recipe.step(&value.step).is_none() {
                    self.error(
                        "unknown_reference",
                        format!("{path}.step"),
                        format!("no step is called {:?}", value.step),
                    );
                }
                if let Some(unit) = &value.unit
                    && units::find(unit).is_none()
                {
                    self.error(
                        "unknown_unit",
                        format!("{path}.unit"),
                        format!("unknown unit {unit:?}"),
                    );
                }
            }
            Condition::All(all) => {
                for (position, inner) in all.all.iter().enumerate() {
                    self.condition(&format!("{path}.all[{position}]"), inner, depth + 1);
                }
            }
            Condition::Any(any) => {
                for (position, inner) in any.any.iter().enumerate() {
                    self.condition(&format!("{path}.any[{position}]"), inner, depth + 1);
                }
            }
            Condition::Not(not) => self.condition(&format!("{path}.not"), &not.not, depth + 1),
        }
    }

    fn exceptions(&mut self) {
        let recipe = self.recipe;
        if recipe.exceptions.len() > limits::MAX_EXCEPTIONS {
            self.error(
                "limit_exceeded",
                "$.exceptions",
                format!("at most {} exceptions", limits::MAX_EXCEPTIONS),
            );
        }
        let mut ids = HashSet::new();
        for (position, exception) in recipe.exceptions.iter().enumerate() {
            let path = format!("$.exceptions[{position}]");
            self.text(&format!("{path}.id"), &exception.id);
            if !ids.insert(exception.id.as_str()) {
                self.error(
                    "duplicate_id",
                    format!("{path}.id"),
                    format!("two exceptions are called {:?}", exception.id),
                );
            }
            if exception.since_revision == 0 || exception.since_revision > recipe.revision {
                self.error(
                    "invalid_recipe",
                    format!("{path}.sinceRevision"),
                    format!(
                        "an exception comes in at a revision from 1 to the recipe's ({})",
                        recipe.revision
                    ),
                );
            }
            match (exception.status, exception.deprecated_in_revision) {
                (RuleStatus::Active, Some(_)) => self.error(
                    "invalid_recipe",
                    format!("{path}.deprecatedInRevision"),
                    "an active exception has not been retired",
                ),
                (RuleStatus::Deprecated, None) => self.warning(
                    "invalid_recipe",
                    format!("{path}.deprecatedInRevision"),
                    "say in which revision it was retired",
                ),
                (RuleStatus::Deprecated, Some(revision))
                    if revision <= exception.since_revision || revision > recipe.revision =>
                {
                    self.error(
                        "invalid_recipe",
                        format!("{path}.deprecatedInRevision"),
                        "it is retired after it came in and no later than the recipe's revision",
                    );
                }
                _ => {}
            }
            self.condition(&format!("{path}.when"), &exception.when, 0);
            match exception.effect {
                Effect::SkipSteps => {
                    if exception.steps.is_empty() {
                        self.error(
                            "invalid_recipe",
                            format!("{path}.steps"),
                            "skip_steps names the steps it skips",
                        );
                    }
                    for step in &exception.steps {
                        if recipe.step(step).is_none() {
                            self.error(
                                "unknown_reference",
                                format!("{path}.steps"),
                                format!("no step is called {step:?}"),
                            );
                        }
                    }
                }
                _ if !exception.steps.is_empty() => self.warning(
                    "ignored",
                    format!("{path}.steps"),
                    "steps are only read for skip_steps",
                ),
                _ => {}
            }
        }
    }

    fn limits(&mut self) {
        let Some(own) = &self.recipe.limits else {
            return;
        };
        if let Some(candidates) = own.max_candidates
            && !(1..=limits::MAX_CANDIDATES).contains(&candidates)
        {
            self.error(
                "limit_exceeded",
                "$.limits.maxCandidates",
                format!("between 1 and {}", limits::MAX_CANDIDATES),
            );
        }
        if let Some(proposals) = own.max_proposals
            && !(1..=limits::MAX_PROPOSALS).contains(&proposals)
        {
            self.error(
                "limit_exceeded",
                "$.limits.maxProposals",
                format!("between 1 and {}", limits::MAX_PROPOSALS),
            );
        }
    }
}

/// `{name}` placeholders of a template.
#[must_use]
pub fn placeholders(template: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            break;
        };
        let name = &after[..end];
        if !name.is_empty() && !name.contains(char::is_whitespace) {
            names.push(name.to_string());
        }
        rest = &after[end + 1..];
    }
    names
}

/// A value given for a variable, typed as declared.
///
/// # Errors
///
/// When it is not of the declared type, or a quantity not in the declared
/// unit.
pub fn typed_variable(
    variable: &super::definition::VariableDef,
    value: &Value,
) -> Result<TypedValue, String> {
    let name = &variable.name;
    match (variable.value_type, value) {
        (ValueType::String, Value::String(text)) => Ok(TypedValue::String {
            value: text.clone(),
        }),
        (ValueType::Number, Value::Number(number)) => Ok(TypedValue::Number {
            value: number.as_f64().unwrap_or(f64::NAN),
        }),
        (ValueType::Boolean, Value::Bool(flag)) => Ok(TypedValue::Boolean { value: *flag }),
        (ValueType::Quantity, value) => {
            let (number, unit) = match value {
                Value::Object(map) => (
                    map.get("value").and_then(Value::as_f64),
                    map.get("unit").and_then(Value::as_str).map(str::to_string),
                ),
                Value::String(text) => match units::read_number(text) {
                    Ok(read) => (Some(read.value), Some(read.rest)),
                    Err(_) => (None, None),
                },
                _ => (None, None),
            };
            let (Some(number), Some(unit)) = (number, unit) else {
                return Err(format!(
                    "{name} is a quantity: give {{\"value\": number, \"unit\": \"{}\"}}",
                    variable.unit.as_deref().unwrap_or("unit")
                ));
            };
            let declared = variable.unit.as_deref().and_then(units::find);
            match (units::find(&unit), declared) {
                (Some(given), Some(declared)) if given.symbol == declared.symbol => {
                    Ok(TypedValue::Quantity {
                        value: number,
                        unit: given.symbol.into(),
                    })
                }
                (Some(given), Some(declared)) => Err(format!(
                    "{name} is given in {} but declared in {}; convert it before passing it",
                    given.symbol, declared.symbol
                )),
                _ => Err(format!("{name}: unknown unit {unit:?}")),
            }
        }
        (value_type, _) => Err(format!("{name} is a {}", value_type.name())),
    }
}

/// The variables of a run: the values given, else the defaults, typed.
#[must_use]
pub fn bind_variables(
    recipe: &RecipeDefinition,
    given: &BTreeMap<String, Value>,
) -> (BTreeMap<String, TypedValue>, Vec<Issue>) {
    let mut bound = BTreeMap::new();
    let mut issues = Vec::new();
    for name in given.keys() {
        if !recipe
            .variables
            .iter()
            .any(|variable| &variable.name == name)
        {
            issues.push(Issue::warning(
                "unknown_variable",
                format!("variables.{name}"),
                format!("the recipe declares no variable {name:?}; it is ignored"),
            ));
        }
    }
    for variable in &recipe.variables {
        let value = given.get(&variable.name).or(variable.default.as_ref());
        match value {
            None | Some(Value::Null) => {
                if variable.required.unwrap_or(variable.default.is_none()) {
                    issues.push(Issue::error(
                        "missing_variable",
                        format!("variables.{}", variable.name),
                        format!("{} is required", variable.name),
                    ));
                }
            }
            Some(value) => match typed_variable(variable, value) {
                Ok(typed) => {
                    bound.insert(variable.name.clone(), typed);
                }
                Err(message) => issues.push(Issue::error(
                    "invalid_variable",
                    format!("variables.{}", variable.name),
                    message,
                )),
            },
        }
    }
    (bound, issues)
}
