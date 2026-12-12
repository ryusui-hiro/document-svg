//! The recipe as JSON: [`RecipeDefinition`], the generalized procedure, and
//! [`RecipePackage`], the procedure together with the demonstrations it
//! was learned from.
//!
//! Every object refuses keys it does not know, so a recipe never silently
//! loses a condition an older engine cannot read; an application keeps its
//! own data under `extensions`, which the engine carries and ignores.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `kind` of a recipe.
pub const RECIPE_KIND: &str = "document-svg/recipe";
/// `kind` of a recipe with its demonstrations.
pub const PACKAGE_KIND: &str = "document-svg/recipe-package";

fn recipe_kind() -> String {
    RECIPE_KIND.into()
}

fn package_kind() -> String {
    PACKAGE_KIND.into()
}

/// A reusable inspection procedure: typed steps over documents of one
/// family, with no coordinates, element ids or values of the document it
/// was demonstrated on, unless a step names an element id on purpose.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecipeDefinition {
    /// `1.0`. Recipes of another major version are refused.
    pub schema_version: String,
    #[serde(default = "recipe_kind")]
    pub kind: String,
    pub recipe_id: String,
    /// Starts at 1 and grows with every change to the procedure.
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub confirmation: Confirmation,
    /// The documents a run reads, by role. The first one, or the one marked
    /// `annotate`, receives the proposed annotations.
    pub documents: Vec<DocumentRole>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<VariableDef>,
    /// Steps that must resolve to exactly one target, or the run is
    /// blocked and proposes nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_items: Vec<String>,
    pub steps: Vec<Step>,
    /// Exceptions, counter-examples and the conditions retired from them,
    /// each with the revision it came in and, when retired, went out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exceptions: Vec<ExceptionRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<OutputDef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<RecipeLimits>,
    /// What each revision changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<ChangeNote>,
    /// The application's own data; carried, never read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Value>,
}

impl RecipeDefinition {
    /// The role whose document receives the proposals.
    #[must_use]
    pub fn annotated_role(&self) -> Option<&str> {
        self.documents
            .iter()
            .find(|role| role.annotate)
            .or_else(|| self.documents.first())
            .map(|role| role.role.as_str())
    }

    /// The step with this id.
    #[must_use]
    pub fn step(&self, id: &str) -> Option<&Step> {
        self.steps.iter().find(|step| step.id() == id)
    }

    /// `sha256:` and the hash of the recipe as compact JSON with sorted
    /// keys: the identity a run records, independent of formatting.
    #[must_use]
    pub fn digest(&self) -> String {
        let value = serde_json::to_value(self).unwrap_or(Value::Null);
        format!(
            "sha256:{}",
            super::super::manifest::sha256_hex(canonical_json(&value).as_bytes())
        )
    }
}

/// `value` as compact JSON with sorted keys.
#[must_use]
pub fn canonical_json(value: &Value) -> String {
    // serde_json's map keeps keys sorted, so writing it is canonical.
    serde_json::to_string(value).unwrap_or_default()
}

/// Whether a person has confirmed the procedure.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Confirmation {
    pub status: ConfirmationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmationStatus {
    /// Proposed, not yet confirmed: plans and dry runs only, unless the
    /// caller allows drafts to apply.
    Draft,
    Confirmed,
    /// Retired: refused.
    Deprecated,
}

/// One document a recipe reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocumentRole {
    pub role: String,
    /// The family of forms, as the application names it.
    pub family: String,
    /// Source formats (`pdf`, `xlsx`, ...) accepted; empty for any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formats: Vec<String>,
    /// Words that tell this family from others. Matching a hash of the
    /// demonstrated document is never the test.
    #[serde(default)]
    pub markers: Markers,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub annotate: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Markers {
    /// Every one must appear in the document's text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub all: Vec<String>,
    /// None may appear.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub none: Vec<String>,
}

/// The type of a variable, an extracted value or an external output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueType {
    String,
    Number,
    /// A number with a unit.
    Quantity,
    Boolean,
}

impl ValueType {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ValueType::String => "string",
            ValueType::Number => "number",
            ValueType::Quantity => "quantity",
            ValueType::Boolean => "boolean",
        }
    }
}

/// An input the caller gives a run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VariableDef {
    pub name: String,
    #[serde(rename = "type")]
    pub value_type: ValueType,
    /// For a quantity: the unit its value must be given in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Default true, or false when a default is given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// What a step does when its target is not found exactly once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnUnresolved {
    /// The run is blocked and proposes nothing.
    #[default]
    Block,
    /// This step and the steps that use it are skipped.
    Skip,
}

/// One typed step. Steps run in the order written and may only use the
/// steps before them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Step {
    /// Find one element.
    Query(QueryStep),
    /// Read a typed value from an element.
    Extract(ExtractStep),
    /// Convert a quantity to a named unit.
    ConvertUnit(ConvertStep),
    /// Compare two values: pass, fail or unknown.
    Compare(CompareStep),
    /// Compare, and report a failure as a finding.
    Assert(CompareStep),
    /// Propose an annotation (RFC #120) on a target.
    ProposeAnnotation(ProposeStep),
    /// A judgement made outside the engine (a model, a person, a service),
    /// passed in as a typed output and recorded.
    External(ExternalStep),
}

impl Step {
    /// Every `type` this version runs.
    pub const TYPES: [&'static str; 7] = [
        "query",
        "extract",
        "convert_unit",
        "compare",
        "assert",
        "propose_annotation",
        "external",
    ];

    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Step::Query(step) => &step.id,
            Step::Extract(step) => &step.id,
            Step::ConvertUnit(step) => &step.id,
            Step::Compare(step) | Step::Assert(step) => &step.id,
            Step::ProposeAnnotation(step) => &step.id,
            Step::External(step) => &step.id,
        }
    }

    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Step::Query(_) => "query",
            Step::Extract(_) => "extract",
            Step::ConvertUnit(_) => "convert_unit",
            Step::Compare(_) => "compare",
            Step::Assert(_) => "assert",
            Step::ProposeAnnotation(_) => "propose_annotation",
            Step::External(_) => "external",
        }
    }

    /// The steps and variables this step reads.
    #[must_use]
    pub fn operands(&self) -> Vec<&Operand> {
        match self {
            Step::Query(step) => step.target.operands(),
            Step::Extract(step) => step
                .target
                .as_ref()
                .map(TargetSpec::operands)
                .unwrap_or_default(),
            Step::ConvertUnit(step) => vec![&step.input],
            Step::Compare(step) | Step::Assert(step) => vec![&step.left, &step.right],
            Step::ProposeAnnotation(_) => Vec::new(),
            Step::External(step) => step.inputs.values().collect(),
        }
    }

    /// Ids of the earlier steps this step depends on.
    #[must_use]
    pub fn dependencies(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self
            .operands()
            .into_iter()
            .filter_map(|operand| match operand {
                Operand::Step(step) => Some(step.step.as_str()),
                _ => None,
            })
            .collect();
        match self {
            Step::Extract(step) => ids.extend(step.from.as_deref()),
            Step::ProposeAnnotation(step) => {
                ids.push(&step.on);
                if let Some(when) = &step.when {
                    ids.push(&when.step);
                }
            }
            _ => {}
        }
        ids
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueryStep {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub target: TargetSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_unresolved: Option<OnUnresolved>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExtractStep {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Where the value is. Give this or `from`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetSpec>,
    /// A query step whose element holds the value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(rename = "as")]
    pub value_type: ValueType,
    /// For a quantity: what it must measure (`pressure`, `temperature`,
    /// ...). A value of another dimension is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimension: Option<String>,
    /// For a quantity whose text and heading name no unit: the unit to
    /// read it in. Never used when the text names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_unresolved: Option<OnUnresolved>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConvertStep {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub input: Operand,
    /// The unit to convert to, of the same dimension.
    pub to: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl CompareOp {
    #[must_use]
    pub fn symbol(self) -> &'static str {
        match self {
            CompareOp::Eq => "=",
            CompareOp::Ne => "≠",
            CompareOp::Lt => "<",
            CompareOp::Le => "≤",
            CompareOp::Gt => ">",
            CompareOp::Ge => "≥",
        }
    }

    #[must_use]
    pub fn is_ordering(self) -> bool {
        !matches!(self, CompareOp::Eq | CompareOp::Ne)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompareStep {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub left: Operand,
    pub op: CompareOp,
    pub right: Operand,
    /// For numbers and quantities with `eq` and `ne`: the largest
    /// difference still equal, in the values' unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<f64>,
    /// Strings compare ignoring case and width unless this is true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub case_sensitive: bool,
}

/// The outcome of a comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pass,
    Fail,
    /// Not decidable: a value is missing, ambiguous, of another type or in
    /// another unit. Never counted as a pass.
    Unknown,
}

impl Outcome {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Pass => "pass",
            Outcome::Fail => "fail",
            Outcome::Unknown => "unknown",
        }
    }
}

/// A condition on an earlier comparison.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct When {
    pub step: String,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BodyTemplate {
    #[serde(default = "comment_kind")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// `{step-id}` and `{variable}` are replaced by their values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

fn comment_kind() -> String {
    "comment".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProposeStep {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Propose only when an earlier comparison has this outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<When>,
    /// The query or extract step whose element the annotation is on.
    pub on: String,
    pub body: BodyTemplate,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutputSpec {
    #[serde(rename = "type")]
    pub value_type: ValueType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// For a string: the values allowed.
    #[serde(default, rename = "enum", skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExternalStep {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// What the external executor is asked to do, as the application names
    /// it (`classify-remark`). The engine has no model, key or prompt.
    pub capability: String,
    #[serde(default)]
    pub inputs: BTreeMap<String, Operand>,
    pub output: OutputSpec,
    /// Accept an output the executor says it inferred rather than read
    /// from the document. Default false: an inferred value is unknown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_inferred: bool,
}

/// A value a step reads: an earlier step's, a variable's or a literal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Operand {
    Step(StepRef),
    Variable(VariableRef),
    Literal(Literal),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepRef {
    pub step: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariableRef {
    pub variable: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Literal {
    pub value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// How a target is found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetBy {
    /// The value written beside or below a label.
    Label,
    /// The cell under a column heading, in the row whose key column holds
    /// a value.
    Column,
    /// Text itself.
    Text,
    /// A source reference the reader recorded, such as a worksheet cell.
    Source,
    /// An element id of the element index. Element ids belong to one
    /// rendition of one document: use them for that document only.
    Element,
}

/// Where the value is beside its label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueRelation {
    /// In the label's own text (`Model No.: PX-100`), else to its right,
    /// else below it.
    #[default]
    Auto,
    Same,
    Right,
    Below,
}

/// How a label, heading or text is matched. Matching ignores case, width,
/// repeated spaces and a trailing colon unless `caseSensitive`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchMode {
    /// The whole text, or the whole text before a bracketed unit.
    #[default]
    Exact,
    Prefix,
    Contains,
}

/// The row of a column lookup: the row whose cell in `column` equals
/// `equals`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RowKey {
    pub column: String,
    pub equals: Operand,
}

/// A region of the page in normalized coordinates (0..1 of the page's
/// width and height, top-left origin), to narrow a search. Never a page
/// position copied from another document: it only filters candidates a
/// label, column, text or source reference already found.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalizedRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// How to find one element.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TargetSpec {
    pub by: TargetBy,
    /// The document role. Default: the annotated document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<String>,
    /// `by: label`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// `by: label`: where the value is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<ValueRelation>,
    /// `by: column`: the heading of the column holding the value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    /// `by: column`: which row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<RowKey>,
    /// `by: text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// `by: source`: the id the reader recorded, such as `Pumps!B3`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    /// `by: element`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    /// Page number, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
    /// Only below this heading, up to the next heading at least as large.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<NormalizedRect>,
    #[serde(default, rename = "match", skip_serializing_if = "Option::is_none")]
    pub match_mode: Option<MatchMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_sensitive: Option<bool>,
}

impl TargetSpec {
    #[must_use]
    pub fn operands(&self) -> Vec<&Operand> {
        self.row.iter().map(|row| &row.equals).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExceptionKind {
    /// A known case the procedure does not apply to.
    Exception,
    /// A document the procedure was wrong on, kept as a guard.
    CounterExample,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleStatus {
    Active,
    /// Kept for history; not evaluated.
    Deprecated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// The recipe does not apply: nothing is proposed.
    NotApplicable,
    /// The steps listed (and what uses them) are skipped.
    SkipSteps,
    /// Proposals are made as needing review.
    NeedsReview,
}

/// A condition an exception tests.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Condition {
    /// Some text element of the document contains these words.
    DocumentText(DocumentTextCondition),
    /// A step resolved, or did not, in this way.
    StepStatus(StepStatusCondition),
    /// A step's value compares so with a literal.
    StepValue(StepValueCondition),
    All(AllCondition),
    Any(AnyCondition),
    Not(NotCondition),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocumentTextCondition {
    pub document_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StepStatusCondition {
    pub step: String,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StepValueCondition {
    pub step: String,
    pub op: CompareOp,
    pub value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllCondition {
    pub all: Vec<Condition>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnyCondition {
    pub any: Vec<Condition>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotCondition {
    pub not: Box<Condition>,
}

impl Condition {
    /// Step ids the condition reads.
    #[must_use]
    pub fn steps(&self) -> Vec<&str> {
        match self {
            Condition::DocumentText(_) => Vec::new(),
            Condition::StepStatus(condition) => vec![&condition.step],
            Condition::StepValue(condition) => vec![&condition.step],
            Condition::All(all) => all.all.iter().flat_map(Condition::steps).collect(),
            Condition::Any(any) => any.any.iter().flat_map(Condition::steps).collect(),
            Condition::Not(not) => not.not.steps(),
        }
    }

    /// Document roles the condition reads.
    #[must_use]
    pub fn documents(&self) -> Vec<Option<&str>> {
        match self {
            Condition::DocumentText(condition) => vec![condition.document.as_deref()],
            Condition::StepStatus(_) | Condition::StepValue(_) => Vec::new(),
            Condition::All(all) => all.all.iter().flat_map(Condition::documents).collect(),
            Condition::Any(any) => any.any.iter().flat_map(Condition::documents).collect(),
            Condition::Not(not) => not.not.documents(),
        }
    }
}

/// An exception, counter-example or retired condition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExceptionRule {
    pub id: String,
    pub kind: ExceptionKind,
    pub status: RuleStatus,
    /// The recipe revision it was added in.
    pub since_revision: u64,
    /// The revision it was retired in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deprecated_in_revision: Option<u64>,
    pub when: Condition,
    pub effect: Effect,
    /// For `skip_steps`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The document that taught it, by identity only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<ExampleRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExampleRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutputDef {
    pub name: String,
    /// The step whose value it is.
    pub from: String,
}

/// Bounds a recipe sets for itself, within the engine's own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecipeLimits {
    /// More candidates than this for one target is ambiguous outright.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_candidates: Option<usize>,
    /// Most annotations one run proposes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_proposals: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeNote {
    pub revision: u64,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

/// A recipe with the demonstrations it was learned from. The
/// demonstrations hold real document ids, hashes, element ids, page
/// coordinates and values; [`super::export_package`] writes the package
/// without them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecipePackage {
    pub schema_version: String,
    #[serde(default = "package_kind")]
    pub kind: String,
    pub recipe: RecipeDefinition,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub demonstrations: Vec<Demonstration>,
    /// What an export without demonstrations keeps of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub demonstration_summaries: Vec<DemonstrationSummary>,
}

/// One demonstration: the documents it was made on and the application's
/// operation log, as recorded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Demonstration {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
    pub documents: Vec<DemonstrationDocument>,
    /// The application's structured events, kept as given.
    pub operations: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DemonstrationDocument {
    pub role: String,
    pub document_id: String,
    pub source_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_name: Option<String>,
}

/// A demonstration without its log, values or names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DemonstrationSummary {
    pub id: String,
    pub operation_count: usize,
    /// Roles and source hashes only.
    pub documents: Vec<DemonstrationSummaryDocument>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DemonstrationSummaryDocument {
    pub role: String,
    pub source_sha256: String,
}
