//! The second phase: resolve every target, run the steps, and plan the
//! changes, without changing anything.
//!
//! The result is a [`RecipeRun`]: the documents and revisions read, each
//! target resolved, missing, ambiguous or unsupported, each step's typed
//! value and evidence, the findings, and the annotations proposed with an
//! operation id each. A run that cannot decide (a required item missing or
//! ambiguous, a document of another family, an external step with no
//! answer) proposes nothing and says why.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Value, json};

use super::adapter::{DocumentAdapter, DocumentIdentity, PageInfo, TextItem};
use super::definition::{
    CompareOp, CompareStep, Condition, Effect, ExtractStep, Operand, Outcome, OutputSpec,
    ProposeStep, RecipeDefinition, RuleStatus, Step, TargetSpec, ValueType,
};
use super::locate::{Located, Search, TargetStatus, normalize, text_matches};
use super::run::{
    ConflictRecord, EngineInfo, Evidence, ExceptionRecord, ExternalOutput, ExternalRecord,
    ExternalRequest, Finding, Issue, Observation, OperationRecord, OperationStatus, Progress,
    Proposal, RecipeRef, RecipeRun, RunDocument, RunStatus, RunSummary, StepRecord, StepStatus,
    TargetRecord, TypedValue,
};
use super::units;
use super::validate::{bind_variables, limits, placeholders, validate};
use crate::sdk::SCHEMA_VERSION;
use crate::sdk::annotation::{
    Annotation, AnnotationSet, Body, EvidenceRef, Origin, OriginType, Review, ReviewStatus, Target,
};
use crate::sdk::manifest::sha256_hex;
use crate::sdk::selector::{Selector, SourceSelector, TextQuoteSelector};

/// Asks something outside the engine for an external step's answer: a
/// model, a person or a service. The engine holds no credentials and
/// calls nothing itself.
pub trait ExternalExecutor {
    /// The answer to `request`. Its `inputsDigest` must be the request's.
    ///
    /// # Errors
    ///
    /// When there is no answer; the step fails and the run is blocked.
    fn execute(&mut self, request: &ExternalRequest) -> Result<ExternalOutput, String>;
}

/// What a plan is given besides the recipe and documents.
#[derive(Clone, Debug, Default)]
pub struct PlanOptions {
    /// Variable values by name, as JSON (a quantity as `{"value", "unit"}`).
    pub variables: BTreeMap<String, Value>,
    /// Answers of external steps, from an earlier request or a stored run.
    pub external: Vec<ExternalOutput>,
    /// The run id to use. Default: derived from the recipe, the documents,
    /// the variables and the external answers, so the same request is the
    /// same run.
    pub run_id: Option<String>,
    pub parent_run_id: Option<String>,
}

/// One document of a run, under its role.
pub struct RoleDocument<'a> {
    pub role: &'a str,
    pub adapter: &'a dyn DocumentAdapter,
}

struct Doc<'a> {
    role: String,
    identity: DocumentIdentity,
    adapter: &'a dyn DocumentAdapter,
    items: Vec<TextItem>,
    pages: Vec<PageInfo>,
    source_ids: bool,
}

/// What a step produced, for the steps after it.
#[derive(Clone, Debug, Default)]
struct Slot {
    value: Option<TypedValue>,
    located: Option<(String, Located)>,
    inferred: bool,
    reason: Option<String>,
}

struct Exec<'a, 'e> {
    recipe: &'a RecipeDefinition,
    docs: Vec<Doc<'a>>,
    annotated: String,
    variables: BTreeMap<String, TypedValue>,
    given: Vec<ExternalOutput>,
    /// External steps the executor answered, kept as such on a re-run.
    asked: HashSet<String>,
    executor: Option<&'e mut dyn ExternalExecutor>,
    run_id: String,
    max_candidates: usize,
    skip: HashSet<String>,
    // Per pass.
    slots: HashMap<String, Slot>,
    targets: Vec<TargetRecord>,
    steps: Vec<StepRecord>,
    external: Vec<ExternalRecord>,
    pending: Vec<ExternalRequest>,
    blocked: Vec<String>,
    proposals: Vec<(String, Proposal)>,
    models: HashMap<String, (String, Option<String>)>,
}

fn short_hash(parts: &[&str]) -> String {
    let joined = parts.join("\u{1f}");
    sha256_hex(joined.as_bytes())[..16].to_string()
}

fn typed_to_json(value: &TypedValue) -> Value {
    match value {
        TypedValue::String { value } => json!(value),
        TypedValue::Number { value } => json!(value),
        TypedValue::Quantity { value, unit } => json!({"value": value, "unit": unit}),
        TypedValue::Boolean { value } => json!(value),
        TypedValue::Outcome { value } => json!(value),
    }
}

/// The variables of a run as JSON values again, for a replay.
#[must_use]
pub fn variables_as_json(run: &RecipeRun) -> BTreeMap<String, Value> {
    run.variables
        .iter()
        .map(|(name, value)| (name.clone(), typed_to_json(value)))
        .collect()
}

/// Whether `needle` appears in `haystack` as whole words, ignoring case
/// and width.
fn contains_words(haystack: &str, needle: &str) -> bool {
    let haystack = normalize(haystack, false);
    let needle = normalize(needle, false);
    if needle.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(found) = haystack[start..].find(&needle) {
        let at = start + found;
        let end = at + needle.len();
        let before = haystack[..at].chars().next_back();
        let after = haystack[end..].chars().next();
        if before.is_none_or(|c| !c.is_alphanumeric()) && after.is_none_or(|c| !c.is_alphanumeric())
        {
            return true;
        }
        start = at + needle.chars().next().map_or(1, char::len_utf8);
    }
    false
}

fn empty_run(recipe: &RecipeDefinition, run_id: String, parent: Option<String>) -> RecipeRun {
    RecipeRun {
        schema_version: SCHEMA_VERSION.into(),
        kind: super::run::RUN_KIND.into(),
        run_id,
        parent_run_id: parent,
        status: RunStatus::Invalid,
        engine: EngineInfo::default(),
        recipe: RecipeRef {
            recipe_id: recipe.recipe_id.clone(),
            revision: recipe.revision,
            digest: recipe.digest(),
            confirmation: recipe.confirmation.status,
        },
        documents: Vec::new(),
        annotation_revision: None,
        variables: BTreeMap::new(),
        targets: Vec::new(),
        steps: Vec::new(),
        external: Vec::new(),
        pending_external: Vec::new(),
        exceptions: Vec::new(),
        outputs: BTreeMap::new(),
        findings: Vec::new(),
        proposals: Vec::new(),
        conflicts: Vec::new(),
        operations: Vec::new(),
        progress: Progress::default(),
        reasons: Vec::new(),
        issues: Vec::new(),
        summary: RunSummary::default(),
    }
}

/// The run id a request derives: the recipe digest, each document's role
/// and revisions, the typed variables and the external answers.
fn derive_run_id(
    recipe: &RecipeDefinition,
    docs: &[(String, DocumentIdentity)],
    variables: &BTreeMap<String, TypedValue>,
    external: &[ExternalOutput],
) -> String {
    let mut answers: Vec<&ExternalOutput> = external.iter().collect();
    answers.sort_by(|a, b| a.step_id.cmp(&b.step_id));
    let value = json!({
        "recipe": recipe.digest(),
        "documents": docs.iter().map(|(role, identity)| json!({
            "role": role,
            "sourceSha256": identity.source_sha256,
            "renditionId": identity.rendition_id,
            "documentId": identity.document_id,
        })).collect::<Vec<_>>(),
        "variables": variables,
        "external": answers,
    });
    format!(
        "run-{}",
        &sha256_hex(super::definition::canonical_json(&value).as_bytes())[..16]
    )
}

/// Plans a run: validates the recipe and variables, checks each document
/// belongs to the recipe's family, resolves every target, runs the steps
/// and proposes annotations, changing nothing. `annotations` is the
/// annotated document's sidecar, to record its revision and to report
/// proposals that clash with what a person made or decided.
#[must_use]
pub fn plan(
    recipe: &RecipeDefinition,
    documents: &[RoleDocument<'_>],
    annotations: Option<&AnnotationSet>,
    options: &PlanOptions,
    executor: Option<&mut dyn ExternalExecutor>,
) -> RecipeRun {
    let validation = validate(recipe, Some(&options.variables));
    let (variables, _) = bind_variables(recipe, &options.variables);
    let mut identities = Vec::new();
    let mut docs = Vec::new();
    let mut issues = validation.issues.clone();
    for role in &recipe.documents {
        match documents.iter().find(|document| document.role == role.role) {
            Some(document) => {
                let identity = document.adapter.identity();
                identities.push((role.role.clone(), identity.clone()));
                docs.push(Doc {
                    role: role.role.clone(),
                    identity,
                    adapter: document.adapter,
                    items: document.adapter.text_items(),
                    pages: document.adapter.pages(),
                    source_ids: document.adapter.source_ids_identify_elements(),
                });
            }
            None => issues.push(Issue::error(
                "missing_document",
                format!("documents.{}", role.role),
                format!("no document was given for the role {:?}", role.role),
            )),
        }
    }
    for document in documents {
        if !recipe
            .documents
            .iter()
            .any(|role| role.role == document.role)
        {
            issues.push(Issue::warning(
                "unknown_document",
                format!("documents.{}", document.role),
                format!(
                    "the recipe has no role {:?}; the document is not read",
                    document.role
                ),
            ));
        }
    }
    let run_id = options
        .run_id
        .clone()
        .unwrap_or_else(|| derive_run_id(recipe, &identities, &variables, &options.external));
    let mut run = empty_run(recipe, run_id.clone(), options.parent_run_id.clone());
    run.variables = variables.clone();
    let annotated = recipe.annotated_role().unwrap_or_default().to_string();
    run.documents = docs
        .iter()
        .map(|doc| applicability(recipe, doc, &annotated))
        .collect();
    if let Some(set) = annotations {
        run.annotation_revision = Some(set.revision);
        if let Some(doc) = docs.iter().find(|doc| doc.role == annotated)
            && set.document_id != doc.identity.document_id
        {
            issues.push(Issue::error(
                "wrong_sidecar",
                "annotations",
                format!(
                    "the sidecar is for {}, the annotated document is {}",
                    set.document_id, doc.identity.document_id
                ),
            ));
        }
    }
    let invalid = issues.iter().any(Issue::is_error);
    run.issues = issues;
    if invalid {
        run.status = RunStatus::Invalid;
        run.reasons = run
            .issues
            .iter()
            .filter(|issue| issue.is_error())
            .map(|issue| format!("{}: {}", issue.path, issue.message))
            .collect();
        return run;
    }
    let not_applicable: Vec<String> = run
        .documents
        .iter()
        .flat_map(|document| document.reasons.iter().cloned())
        .collect();
    if !not_applicable.is_empty() {
        run.status = RunStatus::NotApplicable;
        run.reasons = not_applicable;
        return run;
    }
    let mut exec = Exec {
        recipe,
        docs,
        annotated,
        variables,
        given: options.external.clone(),
        asked: HashSet::new(),
        executor,
        run_id,
        max_candidates: recipe
            .limits
            .as_ref()
            .and_then(|limits| limits.max_candidates)
            .unwrap_or(limits::DEFAULT_CANDIDATES),
        skip: HashSet::new(),
        slots: HashMap::new(),
        targets: Vec::new(),
        steps: Vec::new(),
        external: Vec::new(),
        pending: Vec::new(),
        blocked: Vec::new(),
        proposals: Vec::new(),
        models: HashMap::new(),
    };
    exec.pass();
    let asked: Vec<ExternalOutput> = exec
        .external
        .iter()
        .filter(|record| record.source == "executor")
        .map(|record| record.output.clone())
        .collect();
    if !asked.is_empty() {
        // A fresh answer is a new run: its id covers the answers, and the
        // run is planned again from them, as a replay will plan it.
        exec.asked = asked.iter().map(|output| output.step_id.clone()).collect();
        exec.given.extend(asked);
        exec.executor = None;
        if options.run_id.is_none() {
            exec.run_id = derive_run_id(recipe, &identities, &exec.variables, &exec.given);
            run.run_id.clone_from(&exec.run_id);
        }
        exec.pass();
    }
    let mut exceptions = exec.exceptions();
    let skipped: HashSet<String> = recipe
        .exceptions
        .iter()
        .zip(&exceptions)
        .filter(|(rule, record)| record.matched && rule.effect == Effect::SkipSteps)
        .flat_map(|(rule, _)| rule.steps.iter().cloned())
        .collect();
    if !skipped.is_empty() {
        exec.skip = skipped;
        exec.pass();
        // Exceptions are decided on the first pass; the second only skips.
        let again = exec.exceptions();
        for (record, second) in exceptions.iter_mut().zip(again) {
            record.matched |= second.matched && record.effect != Effect::SkipSteps;
        }
    }
    let needs_review = exceptions
        .iter()
        .any(|record| record.matched && record.effect == Effect::NeedsReview);
    let excluded: Vec<String> = exceptions
        .iter()
        .filter(|record| record.matched && record.effect == Effect::NotApplicable)
        .map(|record| {
            format!(
                "{} {}{}",
                match record.kind {
                    super::definition::ExceptionKind::Exception => "exception",
                    super::definition::ExceptionKind::CounterExample => "counter-example",
                },
                record.id,
                record
                    .note
                    .as_deref()
                    .map(|note| format!(": {note}"))
                    .unwrap_or_default()
            )
        })
        .collect();
    run.exceptions = exceptions;
    exec.finish(&mut run, needs_review, excluded, annotations);
    run
}

fn applicability(recipe: &RecipeDefinition, doc: &Doc<'_>, annotated: &str) -> RunDocument {
    let role = recipe
        .documents
        .iter()
        .find(|role| role.role == doc.role)
        .expect("documents are matched to roles");
    let mut reasons = Vec::new();
    let format = doc.identity.source_format.to_ascii_lowercase();
    if !role.formats.is_empty()
        && !role
            .formats
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&format))
    {
        reasons.push(format!(
            "the {} document is {format}, not {}",
            doc.role,
            role.formats.join(" or ")
        ));
    }
    let present = |marker: &str| {
        doc.items
            .iter()
            .any(|item| contains_words(&item.text, marker))
    };
    for marker in &role.markers.all {
        if !present(marker) {
            reasons.push(format!(
                "the {} document does not say {marker:?}, so it is not a {}",
                doc.role, role.family
            ));
        }
    }
    for marker in &role.markers.none {
        if present(marker) {
            reasons.push(format!(
                "the {} document says {marker:?}, so it is not a {}",
                doc.role, role.family
            ));
        }
    }
    RunDocument {
        role: doc.role.clone(),
        document_id: doc.identity.document_id.clone(),
        source_sha256: doc.identity.source_sha256.clone(),
        rendition_id: doc.identity.rendition_id.clone(),
        source_format: doc.identity.source_format.clone(),
        annotate: doc.role == annotated,
        applicable: reasons.is_empty(),
        reasons,
    }
}

fn status_of(target: TargetStatus) -> StepStatus {
    match target {
        TargetStatus::Resolved => StepStatus::Ok,
        TargetStatus::Missing => StepStatus::Missing,
        TargetStatus::Ambiguous => StepStatus::Ambiguous,
        TargetStatus::Unsupported => StepStatus::Unsupported,
    }
}

impl Exec<'_, '_> {
    fn doc(&self, role: &str) -> Option<&Doc<'_>> {
        self.docs.iter().find(|doc| doc.role == role)
    }

    fn role_of(&self, target: &TargetSpec) -> String {
        target
            .document
            .clone()
            .unwrap_or_else(|| self.annotated.clone())
    }

    fn pass(&mut self) {
        self.slots.clear();
        self.targets.clear();
        self.steps.clear();
        self.external.clear();
        self.pending.clear();
        self.blocked.clear();
        self.proposals.clear();
        self.models.clear();
        let recipe = self.recipe;
        for step in &recipe.steps {
            let id = step.id().to_string();
            if self.skip.contains(&id) {
                self.record(
                    step,
                    StepStatus::Skipped,
                    None,
                    "an exception skips it",
                    Vec::new(),
                    false,
                );
                continue;
            }
            match step {
                Step::Query(query) => {
                    let located = self.locate(&id, &query.target);
                    self.after_lookup(step, located, query.on_unresolved.unwrap_or_default(), None);
                }
                Step::Extract(extract) => self.extract(step, extract),
                Step::ConvertUnit(convert) => match self.operand(&convert.input) {
                    Ok((TypedValue::Quantity { value, unit }, inferred)) => {
                        match units::convert(value, &unit, &convert.to) {
                            Ok(converted) => {
                                let to = units::find(&convert.to)
                                    .map_or_else(|| convert.to.clone(), |unit| unit.symbol.into());
                                self.record(
                                    step,
                                    StepStatus::Ok,
                                    Some(TypedValue::Quantity {
                                        value: converted,
                                        unit: to,
                                    }),
                                    "",
                                    Vec::new(),
                                    inferred,
                                );
                            }
                            Err(reason) => {
                                self.record(
                                    step,
                                    StepStatus::Unknown,
                                    None,
                                    &reason,
                                    Vec::new(),
                                    inferred,
                                );
                            }
                        }
                    }
                    Ok((other, inferred)) => self.record(
                        step,
                        StepStatus::Unknown,
                        None,
                        &format!("a {} does not convert", other.type_name()),
                        Vec::new(),
                        inferred,
                    ),
                    Err(reason) => {
                        self.record(step, StepStatus::Skipped, None, &reason, Vec::new(), false);
                    }
                },
                Step::Compare(compare) | Step::Assert(compare) => self.compare(step, compare),
                Step::ProposeAnnotation(propose) => self.propose(step, propose),
                Step::External(external) => self.external(step, external),
            }
        }
    }

    /// Records a step and keeps its value for the steps after it.
    fn record(
        &mut self,
        step: &Step,
        status: StepStatus,
        value: Option<TypedValue>,
        reason: &str,
        evidence: Vec<Evidence>,
        inferred: bool,
    ) {
        let id = step.id().to_string();
        let reason = (!reason.is_empty()).then(|| reason.to_string());
        let slot = self.slots.entry(id.clone()).or_default();
        slot.value.clone_from(&value);
        slot.inferred = inferred;
        slot.reason.clone_from(&reason);
        self.steps.push(StepRecord {
            step_id: id,
            step_type: step.type_name().into(),
            status,
            value,
            reason,
            evidence,
            inferred,
        });
    }

    fn locate(&mut self, step_id: &str, target: &TargetSpec) -> Located {
        let role = self.role_of(target);
        let row_key = match &target.row {
            Some(row) => match self.operand(&row.equals) {
                Ok((value, _)) => Some(value.display()),
                Err(_) => None,
            },
            None => None,
        };
        let Some(doc) = self.doc(&role) else {
            return Located {
                status: TargetStatus::Unsupported,
                item: None,
                value_text: None,
                anchor: None,
                unit_hint: None,
                via: String::new(),
                candidates: Vec::new(),
                reason: Some(format!("no document for the role {role:?}")),
            };
        };
        let search = Search {
            items: &doc.items,
            pages: &doc.pages,
            format: &doc.identity.source_format,
            source_ids_identify_elements: doc.source_ids,
            max_candidates: self.max_candidates,
        };
        let located = search.locate(target, row_key.as_deref());
        let item = located.item.as_ref();
        self.targets.push(TargetRecord {
            step_id: step_id.into(),
            document: role.clone(),
            status: located.status,
            page_id: item.map(|item| item.page_id.clone()),
            element_id: item.map(|item| item.element_id.clone()),
            text: item.map(|item| item.text.clone()),
            bbox: item.and_then(|item| item.bbox),
            source_id: item.and_then(|item| item.source_id.clone()),
            locator: item.and_then(|item| item.locator.clone()),
            anchor_element_id: located
                .anchor
                .as_ref()
                .filter(|anchor| Some(&anchor.element_id) != item.map(|item| &item.element_id))
                .map(|anchor| anchor.element_id.clone()),
            via: located.via.clone(),
            candidates: located.candidates.clone(),
            reason: located.reason.clone(),
        });
        self.slots.entry(step_id.into()).or_default().located = Some((role, located.clone()));
        located
    }

    fn evidence(&self, role: &str, located: &Located) -> Vec<Evidence> {
        let mut evidence = Vec::new();
        if let Some(item) = &located.item {
            evidence.push(Evidence {
                document: role.into(),
                page_id: item.page_id.clone(),
                element_id: item.element_id.clone(),
                text: item.text.clone(),
                note: (!located.via.is_empty()).then(|| located.via.clone()),
            });
        }
        if let Some(anchor) = &located.anchor
            && located
                .item
                .as_ref()
                .is_none_or(|item| item.element_id != anchor.element_id)
        {
            evidence.push(Evidence {
                document: role.into(),
                page_id: anchor.page_id.clone(),
                element_id: anchor.element_id.clone(),
                text: anchor.text.clone(),
                note: Some("found by".into()),
            });
        }
        evidence
    }

    /// Records a query or the lookup of an extract step. Returns whether
    /// it resolved.
    fn after_lookup(
        &mut self,
        step: &Step,
        located: Located,
        on_unresolved: super::definition::OnUnresolved,
        value: Option<TypedValue>,
    ) -> bool {
        let id = step.id().to_string();
        let role = self
            .slots
            .get(&id)
            .and_then(|slot| slot.located.as_ref())
            .map(|(role, _)| role.clone())
            .unwrap_or_else(|| self.annotated.clone());
        if located.status == TargetStatus::Resolved {
            let evidence = self.evidence(&role, &located);
            self.record(step, StepStatus::Ok, value, "", evidence, false);
            return true;
        }
        let reason = located.reason.clone().unwrap_or_default();
        self.record(
            step,
            status_of(located.status),
            None,
            &reason,
            Vec::new(),
            false,
        );
        let required = self.recipe.required_items.contains(&id);
        if required || on_unresolved == super::definition::OnUnresolved::Block {
            self.blocked.push(format!(
                "{id} is {}{}: {reason}",
                located.status.name(),
                if required { " (a required item)" } else { "" }
            ));
        }
        false
    }

    fn extract(&mut self, step: &Step, extract: &ExtractStep) {
        let id = extract.id.clone();
        let located = match (&extract.target, &extract.from) {
            (Some(target), _) => self.locate(&id, target),
            (None, Some(from)) => {
                match self.slots.get(from).and_then(|slot| slot.located.clone()) {
                    Some((role, located)) if located.status == TargetStatus::Resolved => {
                        self.slots.entry(id.clone()).or_default().located =
                            Some((role, located.clone()));
                        located
                    }
                    _ => {
                        self.record(
                            step,
                            StepStatus::Skipped,
                            None,
                            &format!("{from} did not resolve"),
                            Vec::new(),
                            false,
                        );
                        if self.recipe.required_items.contains(&id) {
                            self.blocked.push(format!(
                                "{id} (a required item) was not read: {from} did not resolve"
                            ));
                        }
                        return;
                    }
                }
            }
            (None, None) => return,
        };
        if located.status != TargetStatus::Resolved {
            self.after_lookup(
                step,
                located,
                extract.on_unresolved.unwrap_or_default(),
                None,
            );
            return;
        }
        let text = located.value_text.clone().unwrap_or_default();
        match read_value(extract, &text, located.unit_hint.as_deref()) {
            Ok(value) => {
                self.after_lookup(
                    step,
                    located,
                    extract.on_unresolved.unwrap_or_default(),
                    Some(value),
                );
            }
            Err(reason) => {
                let role = self
                    .slots
                    .get(&id)
                    .and_then(|slot| slot.located.as_ref())
                    .map(|(role, _)| role.clone())
                    .unwrap_or_default();
                let evidence = self.evidence(&role, &located);
                self.record(step, StepStatus::Unknown, None, &reason, evidence, false);
                if self.recipe.required_items.contains(&id) {
                    self.blocked.push(format!(
                        "{id} (a required item) could not be read: {reason}"
                    ));
                }
            }
        }
    }

    /// The value of an operand and whether it rests on an inferred answer,
    /// or why there is none.
    fn operand(&self, operand: &Operand) -> Result<(TypedValue, bool), String> {
        match operand {
            Operand::Step(reference) => match self.slots.get(&reference.step) {
                Some(Slot {
                    value: Some(value),
                    inferred,
                    ..
                }) => Ok((value.clone(), *inferred)),
                Some(slot) => Err(format!(
                    "{} has no value{}",
                    reference.step,
                    slot.reason
                        .as_deref()
                        .map(|reason| format!(" ({reason})"))
                        .unwrap_or_default()
                )),
                None => Err(format!("{} has not run", reference.step)),
            },
            Operand::Variable(reference) => self
                .variables
                .get(&reference.variable)
                .cloned()
                .map(|value| (value, false))
                .ok_or_else(|| format!("the variable {} has no value", reference.variable)),
            Operand::Literal(literal) => {
                literal_value(&literal.value, literal.unit.as_deref()).map(|value| (value, false))
            }
        }
    }

    fn compare(&mut self, step: &Step, compare: &CompareStep) {
        let left = self.operand(&compare.left);
        let right = self.operand(&compare.right);
        let inferred = left.as_ref().is_ok_and(|(_, inferred)| *inferred)
            || right.as_ref().is_ok_and(|(_, inferred)| *inferred);
        let (outcome, reason) = match (left, right) {
            (Ok((left, _)), Ok((right, _))) => decide(
                &left,
                compare.op,
                &right,
                compare.tolerance,
                compare.case_sensitive,
            ),
            (Err(reason), _) | (_, Err(reason)) => (Outcome::Unknown, reason),
        };
        let status = if outcome == Outcome::Unknown {
            StepStatus::Unknown
        } else {
            StepStatus::Ok
        };
        let reason = if outcome == Outcome::Unknown {
            reason
        } else {
            String::new()
        };
        let mut evidence = Vec::new();
        for dependency in step.dependencies() {
            if let Some(record) = self
                .steps
                .iter()
                .find(|record| record.step_id == dependency)
            {
                evidence.extend(record.evidence.iter().cloned());
            }
        }
        self.record(
            step,
            status,
            Some(TypedValue::Outcome { value: outcome }),
            &reason,
            evidence,
            inferred,
        );
    }

    fn render(&self, template: &str) -> String {
        let mut text = template.to_string();
        for name in placeholders(template) {
            let value = self
                .slots
                .get(&name)
                .and_then(|slot| slot.value.as_ref())
                .or_else(|| self.variables.get(&name))
                .map(TypedValue::display);
            if let Some(value) = value {
                text = text.replace(&format!("{{{name}}}"), &value);
            }
        }
        text
    }

    /// Every step `id` rests on, itself included, in recipe order.
    fn closure(&self, id: &str) -> Vec<String> {
        let mut wanted: HashSet<String> = HashSet::from([id.to_string()]);
        for step in self.recipe.steps.iter().rev() {
            if wanted.contains(step.id()) {
                for dependency in step.dependencies() {
                    wanted.insert(dependency.to_string());
                }
            }
        }
        self.recipe
            .steps
            .iter()
            .map(|step| step.id().to_string())
            .filter(|step| wanted.contains(step))
            .collect()
    }

    fn propose(&mut self, step: &Step, propose: &ProposeStep) {
        if let Some(when) = &propose.when {
            let outcome = self
                .slots
                .get(&when.step)
                .and_then(|slot| slot.value.as_ref())
                .and_then(|value| match value {
                    TypedValue::Outcome { value } => Some(*value),
                    _ => None,
                });
            if outcome != Some(when.outcome) {
                let reason = match outcome {
                    Some(outcome) => format!("{} is {}", when.step, outcome.name()),
                    None => format!("{} was not decided", when.step),
                };
                self.record(step, StepStatus::Skipped, None, &reason, Vec::new(), false);
                return;
            }
        }
        let Some((role, located)) = self
            .slots
            .get(&propose.on)
            .and_then(|slot| slot.located.clone())
        else {
            self.record(
                step,
                StepStatus::Skipped,
                None,
                &format!("{} has no target", propose.on),
                Vec::new(),
                false,
            );
            return;
        };
        let (Some(item), true) = (
            located.item.clone(),
            located.status == TargetStatus::Resolved,
        ) else {
            self.record(
                step,
                StepStatus::Skipped,
                None,
                &format!("{} did not resolve", propose.on),
                Vec::new(),
                false,
            );
            return;
        };
        let Some(doc) = self.doc(&role) else {
            return;
        };
        let identity = doc.identity.clone();
        let mut selectors = vec![Selector::element(item.element_id.clone())];
        if let Some(text) = doc.adapter.page_text(&item.page_id)
            && let Some([start, end]) = item.text_range
        {
            let chars: Vec<char> = text.chars().collect();
            if start <= end && end <= chars.len() {
                let prefix: String = chars[start.saturating_sub(24)..start].iter().collect();
                let suffix: String = chars[end..(end + 24).min(chars.len())].iter().collect();
                selectors.push(Selector::TextQuote(TextQuoteSelector {
                    exact: chars[start..end].iter().collect(),
                    prefix: (!prefix.is_empty()).then_some(prefix),
                    suffix: (!suffix.is_empty()).then_some(suffix),
                }));
            }
        }
        if doc.source_ids
            && let Some(source_id) = &item.source_id
        {
            selectors.push(Selector::Source(SourceSelector {
                source_id: source_id.clone(),
            }));
        }
        let closure = self.closure(&propose.id);
        let mut evidence = Vec::new();
        let mut seen = HashSet::new();
        let mut models: Vec<(String, Option<String>)> = Vec::new();
        let mut inferred = false;
        for dependency in &closure {
            if let Some(record) = self
                .steps
                .iter()
                .find(|record| &record.step_id == dependency)
            {
                inferred |= record.inferred;
                for piece in &record.evidence {
                    if seen.insert((piece.document.clone(), piece.element_id.clone())) {
                        evidence.push(piece.clone());
                    }
                }
            }
            if let Some(model) = self.models.get(dependency)
                && !models.contains(model)
            {
                models.push(model.clone());
            }
        }
        let document_ids: HashMap<&str, &str> = self
            .docs
            .iter()
            .map(|doc| (doc.role.as_str(), doc.identity.document_id.as_str()))
            .collect();
        let values: serde_json::Map<String, Value> = closure
            .iter()
            .filter_map(|dependency| {
                self.slots
                    .get(dependency)
                    .and_then(|slot| slot.value.as_ref())
                    .map(|value| (dependency.clone(), typed_to_json(value)))
            })
            .collect();
        let recipe = self.recipe;
        let annotation_id = format!(
            "rcp-{}",
            short_hash(&[
                &recipe.recipe_id,
                &recipe.revision.to_string(),
                &identity.document_id,
                &propose.id,
                &item.element_id,
            ])
        );
        let operation_id = format!(
            "op-{}",
            short_hash(&[&self.run_id, &propose.id, &item.element_id])
        );
        let annotation = Annotation {
            schema_version: SCHEMA_VERSION.into(),
            id: annotation_id,
            target: Target {
                document_id: identity.document_id.clone(),
                source_sha256: Some(identity.source_sha256.clone()),
                rendition_id: Some(identity.rendition_id.clone()),
                page_id: item.page_id.clone(),
                selectors,
            },
            body: Body {
                kind: propose.body.kind.clone(),
                label: propose
                    .body
                    .label
                    .as_deref()
                    .map(|label| self.render(label)),
                comment: propose
                    .body
                    .comment
                    .as_deref()
                    .map(|comment| self.render(comment)),
                value: Some(json!({
                    "recipe": {"recipeId": recipe.recipe_id, "revision": recipe.revision, "stepId": propose.id},
                    "when": propose.when.as_ref().map(|when| json!({"step": when.step, "outcome": when.outcome})),
                    "values": values,
                })),
                taxonomy: None,
            },
            origin: Origin {
                origin_type: if models.is_empty() {
                    OriginType::Rule
                } else {
                    OriginType::Ai
                },
                author: None,
                provider: Some(
                    models
                        .iter()
                        .find_map(|(_, provider)| provider.clone())
                        .unwrap_or_else(|| "document-svg/recipe".into()),
                ),
                model: (!models.is_empty()).then(|| {
                    models
                        .iter()
                        .map(|(model, _)| model.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                }),
                run_id: Some(self.run_id.clone()),
                rerun_of: None,
                prompt_version: Some(format!("{}@{}", recipe.recipe_id, recipe.revision)),
                confidence: None,
                evidence: evidence
                    .iter()
                    .map(|piece| EvidenceRef {
                        kind: "element".into(),
                        page_id: Some(piece.page_id.clone()),
                        element_id: Some(piece.element_id.clone()),
                        text: Some(piece.text.clone()),
                        note: Some(format!(
                            "{} {}{}",
                            piece.document,
                            document_ids
                                .get(piece.document.as_str())
                                .copied()
                                .unwrap_or_default(),
                            piece
                                .note
                                .as_deref()
                                .map(|note| format!(": {note}"))
                                .unwrap_or_default()
                        )),
                        ..Default::default()
                    })
                    .collect(),
            },
            review: Review {
                status: ReviewStatus::Proposed,
                requires_review: true,
                history: Vec::new(),
            },
            revision: 1,
            created: None,
            modified: None,
            conflicts_with: Vec::new(),
            reanchored: None,
        };
        let own_evidence = self.evidence(&role, &located);
        self.record(step, StepStatus::Ok, None, "", own_evidence, inferred);
        self.proposals.push((
            propose.on.clone(),
            Proposal {
                operation_id,
                step_id: propose.id.clone(),
                target_step_id: propose.on.clone(),
                annotation,
            },
        ));
    }

    fn external(&mut self, step: &Step, external: &super::definition::ExternalStep) {
        let mut inputs = BTreeMap::new();
        let mut inferred = false;
        for (name, operand) in &external.inputs {
            match self.operand(operand) {
                Ok((value, was_inferred)) => {
                    inferred |= was_inferred;
                    inputs.insert(name.clone(), value);
                }
                Err(reason) => {
                    self.record(step, StepStatus::Skipped, None, &reason, Vec::new(), false);
                    return;
                }
            }
        }
        let digest = format!(
            "sha256:{}",
            sha256_hex(
                super::definition::canonical_json(
                    &serde_json::to_value(&inputs).unwrap_or_default()
                )
                .as_bytes()
            )
        );
        let request = ExternalRequest {
            step_id: external.id.clone(),
            capability: external.capability.clone(),
            inputs: inputs.clone(),
            inputs_digest: digest.clone(),
            output: external.output.clone(),
        };
        let given = self
            .given
            .iter()
            .find(|output| output.step_id == external.id)
            .cloned();
        let (output, source) = match given {
            Some(output) if output.inputs_digest == digest => (
                output,
                if self.asked.contains(&external.id) {
                    "executor"
                } else {
                    "given"
                },
            ),
            Some(output) => {
                let reason = format!(
                    "the answer given for {} was for other inputs ({}, not {digest}); ask again",
                    external.id, output.inputs_digest
                );
                self.record(step, StepStatus::Failed, None, &reason, Vec::new(), false);
                self.blocked.push(reason);
                return;
            }
            None => match self
                .executor
                .as_deref_mut()
                .map(|executor| executor.execute(&request))
            {
                Some(Ok(output)) => (output, "executor"),
                Some(Err(reason)) => {
                    let reason = format!(
                        "the external executor gave no answer for {}: {reason}",
                        external.id
                    );
                    self.record(step, StepStatus::Failed, None, &reason, Vec::new(), false);
                    self.blocked.push(reason);
                    return;
                }
                None => {
                    let reason = format!(
                        "{} waits for an answer to {} from outside the engine",
                        external.id, external.capability
                    );
                    self.record(
                        step,
                        StepStatus::PendingExternal,
                        None,
                        &reason,
                        Vec::new(),
                        false,
                    );
                    self.pending.push(request);
                    self.blocked.push(reason);
                    return;
                }
            },
        };
        let checked = check_output(external, &output, &digest);
        self.external.push(ExternalRecord {
            output: output.clone(),
            inputs,
            source: source.into(),
        });
        match checked {
            Err(reason) => {
                self.record(step, StepStatus::Failed, None, &reason, Vec::new(), false);
                self.blocked.push(reason);
            }
            Ok(value) => {
                self.models.insert(
                    external.id.clone(),
                    (output.model_id.clone(), output.provider.clone()),
                );
                let was_inferred = output.observation == Observation::Inferred;
                if was_inferred && !external.allow_inferred {
                    self.record(
                        step,
                        StepStatus::Unknown,
                        None,
                        &format!(
                            "{} inferred the answer rather than reading it, and the step accepts observed answers only",
                            output.model_id
                        ),
                        Vec::new(),
                        true,
                    );
                } else {
                    self.record(
                        step,
                        StepStatus::Ok,
                        Some(value),
                        "",
                        Vec::new(),
                        inferred || was_inferred,
                    );
                }
            }
        }
    }

    /// Exceptions and counter-examples of this revision, tested.
    fn exceptions(&self) -> Vec<ExceptionRecord> {
        let recipe = self.recipe;
        recipe
            .exceptions
            .iter()
            .map(|rule| {
                let evaluated = rule.status == RuleStatus::Active
                    && rule.since_revision <= recipe.revision
                    && rule
                        .deprecated_in_revision
                        .is_none_or(|retired| retired > recipe.revision);
                ExceptionRecord {
                    id: rule.id.clone(),
                    kind: rule.kind,
                    effect: rule.effect,
                    evaluated,
                    matched: evaluated && self.condition(&rule.when),
                    note: rule.note.clone(),
                }
            })
            .collect()
    }

    fn condition(&self, condition: &Condition) -> bool {
        match condition {
            Condition::DocumentText(text) => {
                let role = text
                    .document
                    .clone()
                    .unwrap_or_else(|| self.annotated.clone());
                self.doc(&role).is_some_and(|doc| {
                    doc.items
                        .iter()
                        .any(|item| contains_words(&item.text, &text.document_text))
                })
            }
            Condition::StepStatus(status) => self
                .steps
                .iter()
                .find(|record| record.step_id == status.step)
                .is_some_and(|record| record.status.name() == status.status),
            Condition::StepValue(test) => {
                let Some(value) = self
                    .slots
                    .get(&test.step)
                    .and_then(|slot| slot.value.as_ref())
                else {
                    return false;
                };
                let Ok(literal) = literal_value(&test.value, test.unit.as_deref()) else {
                    return false;
                };
                decide(value, test.op, &literal, None, false).0 == Outcome::Pass
            }
            Condition::All(all) => all.all.iter().all(|inner| self.condition(inner)),
            Condition::Any(any) => any.any.iter().any(|inner| self.condition(inner)),
            Condition::Not(not) => !self.condition(&not.not),
        }
    }

    fn finish(
        mut self,
        run: &mut RecipeRun,
        needs_review: bool,
        excluded: Vec<String>,
        annotations: Option<&AnnotationSet>,
    ) {
        let recipe = self.recipe;
        let max_proposals = recipe
            .limits
            .as_ref()
            .and_then(|limits| limits.max_proposals)
            .unwrap_or(limits::DEFAULT_PROPOSALS);
        if self.proposals.len() > max_proposals {
            self.blocked.push(format!(
                "{} proposals, more than the {max_proposals} a run may make",
                self.proposals.len()
            ));
        }
        run.targets = std::mem::take(&mut self.targets);
        run.steps = std::mem::take(&mut self.steps);
        run.external = std::mem::take(&mut self.external);
        run.pending_external = std::mem::take(&mut self.pending);
        for output in &recipe.outputs {
            run.outputs.insert(
                output.name.clone(),
                self.slots
                    .get(&output.from)
                    .and_then(|slot| slot.value.clone()),
            );
        }
        let mut undecided = 0;
        let mut assertions = 0;
        for step in &recipe.steps {
            let Step::Assert(_) = step else { continue };
            assertions += 1;
            let record = run.step(step.id()).cloned();
            let outcome = record.as_ref().and_then(|record| match &record.value {
                Some(TypedValue::Outcome { value }) => Some(*value),
                _ => None,
            });
            match outcome {
                Some(Outcome::Pass) => {}
                Some(outcome) => {
                    if outcome == Outcome::Unknown {
                        undecided += 1;
                    }
                    run.findings.push(Finding {
                        step_id: step.id().into(),
                        outcome,
                        message: record.and_then(|record| record.reason).unwrap_or_else(|| {
                            match step {
                                Step::Assert(compare) => format!(
                                    "{} {} {} does not hold",
                                    operand_name(&compare.left),
                                    compare.op.symbol(),
                                    operand_name(&compare.right)
                                ),
                                _ => String::new(),
                            }
                        }),
                    });
                }
                None => {
                    // Skipped by an exception: neither passed nor failed.
                }
            }
        }
        let summary = RunSummary {
            targets: run.targets.len(),
            resolved: count(&run.targets, TargetStatus::Resolved),
            missing: count(&run.targets, TargetStatus::Missing),
            ambiguous: count(&run.targets, TargetStatus::Ambiguous),
            unsupported: count(&run.targets, TargetStatus::Unsupported),
            assertions,
            undecided,
            findings: run.findings.len(),
            proposals: 0,
        };
        run.summary = summary;
        if !excluded.is_empty() {
            run.status = RunStatus::NotApplicable;
            run.reasons = excluded;
            return;
        }
        if !self.blocked.is_empty() {
            run.status = RunStatus::Blocked;
            run.reasons = std::mem::take(&mut self.blocked);
            return;
        }
        let mut proposals: Vec<(String, Proposal)> = std::mem::take(&mut self.proposals);
        if needs_review {
            for (_, proposal) in &mut proposals {
                proposal.annotation.review.status = ReviewStatus::NeedsReview;
            }
            run.reasons
                .push("an exception asks for every proposal to be reviewed".into());
        }
        for (_, proposal) in &proposals {
            let existing = annotations.and_then(|set| set.get(&proposal.annotation.id));
            let change = match existing {
                Some(existing) if existing.is_human_owned() => "conflict",
                Some(_) => "update",
                None => "add",
            };
            run.operations.push(OperationRecord {
                operation_id: proposal.operation_id.clone(),
                kind: "propose_annotation".into(),
                change: change.into(),
                annotation_id: proposal.annotation.id.clone(),
                status: OperationStatus::Pending,
                applied_revision: None,
                stored_as: None,
                reason: None,
            });
            if let Some(set) = annotations {
                run.conflicts.extend(conflicts_of(proposal, set));
            }
        }
        run.summary.proposals = proposals.len();
        run.proposals = proposals
            .into_iter()
            .map(|(_, proposal)| proposal)
            .collect();
        run.recount();
        if undecided > 0 {
            run.status = RunStatus::Undecided;
            run.reasons.push(format!(
                "{undecided} assertion(s) could not be decided; the run is not a success"
            ));
        } else {
            run.status = RunStatus::Planned;
        }
    }
}

fn count(targets: &[TargetRecord], status: TargetStatus) -> usize {
    targets
        .iter()
        .filter(|target| target.status == status)
        .count()
}

fn operand_name(operand: &Operand) -> String {
    match operand {
        Operand::Step(reference) => reference.step.clone(),
        Operand::Variable(reference) => reference.variable.clone(),
        Operand::Literal(literal) => literal_value(&literal.value, literal.unit.as_deref())
            .map(|value| value.display())
            .unwrap_or_default(),
    }
}

/// Annotations a person made or decided that a proposal clashes with: the
/// same id, or the same element.
#[must_use]
pub fn conflicts_of(proposal: &Proposal, set: &AnnotationSet) -> Vec<ConflictRecord> {
    let annotation = &proposal.annotation;
    let element = annotation
        .target
        .selectors
        .iter()
        .find_map(|selector| match selector {
            Selector::Element(element) => Some(element.id.as_str()),
            _ => None,
        });
    let source = annotation
        .target
        .selectors
        .iter()
        .find_map(|selector| match selector {
            Selector::Source(source) => Some(source.source_id.as_str()),
            _ => None,
        });
    let mut conflicts = Vec::new();
    for existing in &set.annotations {
        if !existing.is_human_owned() {
            continue;
        }
        let kind = if existing.id == annotation.id {
            "same_id"
        } else if existing.target.page_id == annotation.target.page_id
            && existing
                .target
                .selectors
                .iter()
                .any(|selector| match selector {
                    Selector::Element(other) => Some(other.id.as_str()) == element,
                    Selector::Source(other) => Some(other.source_id.as_str()) == source,
                    _ => false,
                })
        {
            "same_target"
        } else {
            continue;
        };
        conflicts.push(ConflictRecord {
            operation_id: proposal.operation_id.clone(),
            annotation_id: annotation.id.clone(),
            existing_id: existing.id.clone(),
            kind: kind.into(),
        });
    }
    conflicts
}

/// A literal operand as a typed value.
fn literal_value(value: &Value, unit: Option<&str>) -> Result<TypedValue, String> {
    match (value, unit) {
        (Value::Number(number), Some(unit)) => {
            let found = units::find(unit).ok_or_else(|| format!("unknown unit {unit:?}"))?;
            Ok(TypedValue::Quantity {
                value: number.as_f64().unwrap_or(f64::NAN),
                unit: found.symbol.into(),
            })
        }
        (Value::Number(number), None) => Ok(TypedValue::Number {
            value: number.as_f64().unwrap_or(f64::NAN),
        }),
        (Value::String(text), None) => Ok(TypedValue::String {
            value: text.clone(),
        }),
        (Value::Bool(flag), None) => Ok(TypedValue::Boolean { value: *flag }),
        _ => Err("a literal is a string, a number with an optional unit, or a boolean".into()),
    }
}

/// Reads an extract step's value from the words found.
fn read_value(
    extract: &ExtractStep,
    text: &str,
    unit_hint: Option<&str>,
) -> Result<TypedValue, String> {
    let text = text.trim();
    match extract.value_type {
        ValueType::String => {
            if text.is_empty() {
                Err("the text is empty".into())
            } else {
                Ok(TypedValue::String { value: text.into() })
            }
        }
        ValueType::Number => {
            let read = units::read_number(text)?;
            if read.rest.is_empty() && read.before.is_empty() {
                Ok(TypedValue::Number { value: read.value })
            } else {
                Err(format!(
                    "{text:?} has words beside the number; read it as a quantity or a string"
                ))
            }
        }
        ValueType::Boolean => {
            let word = normalize(text, false);
            match word.as_str() {
                "true" | "yes" | "ok" | "pass" | "passed" | "✓" | "✔" | "○" | "y" => {
                    Ok(TypedValue::Boolean { value: true })
                }
                "false" | "no" | "ng" | "fail" | "failed" | "✗" | "✘" | "×" | "n" => {
                    Ok(TypedValue::Boolean { value: false })
                }
                _ => Err(format!("{text:?} is not a yes or a no")),
            }
        }
        ValueType::Quantity => {
            let read = units::read_number(text)?;
            if !read.before.is_empty() {
                return Err(format!("{text:?} has words before the number"));
            }
            let written = if read.rest.is_empty() {
                None
            } else {
                match units::leading_unit(&read.rest) {
                    Some((unit, tail)) if tail.is_empty() => Some(unit),
                    _ => {
                        return Err(format!(
                            "{:?} after the number is not a unit this engine knows",
                            read.rest
                        ));
                    }
                }
            };
            let hinted = unit_hint.and_then(units::find);
            let unit = match (written, hinted) {
                (Some(written), Some(hinted)) if written.symbol != hinted.symbol => {
                    return Err(format!(
                        "the value says {} but its heading says {}; which is meant is not guessed",
                        written.symbol, hinted.symbol
                    ));
                }
                (Some(unit), _) | (None, Some(unit)) => unit,
                (None, None) => match extract.default_unit.as_deref().and_then(units::find) {
                    Some(unit) => unit,
                    None => {
                        return Err(format!(
                            "{text:?} names no unit, nor does its label or heading, and the step gives no defaultUnit"
                        ));
                    }
                },
            };
            if let Some(dimension) = &extract.dimension
                && unit.dimension != dimension
            {
                return Err(format!(
                    "{} is a {}, not a {dimension}",
                    unit.symbol, unit.dimension
                ));
            }
            Ok(TypedValue::Quantity {
                value: read.value,
                unit: unit.symbol.into(),
            })
        }
    }
}

/// Compares two values: the outcome and, when unknown, why.
fn decide(
    left: &TypedValue,
    op: CompareOp,
    right: &TypedValue,
    tolerance: Option<f64>,
    case_sensitive: bool,
) -> (Outcome, String) {
    let ordering = |a: f64, b: f64| -> Outcome {
        let tolerance = tolerance.unwrap_or(0.0);
        let equal = (a - b).abs() <= tolerance;
        let holds = match op {
            CompareOp::Eq => equal,
            CompareOp::Ne => !equal,
            CompareOp::Lt => a < b && !equal,
            CompareOp::Le => a <= b || equal,
            CompareOp::Gt => a > b && !equal,
            CompareOp::Ge => a >= b || equal,
        };
        if a.is_nan() || b.is_nan() {
            Outcome::Unknown
        } else if holds {
            Outcome::Pass
        } else {
            Outcome::Fail
        }
    };
    match (left, right) {
        (TypedValue::Number { value: a }, TypedValue::Number { value: b }) => {
            (ordering(*a, *b), String::new())
        }
        (
            TypedValue::Quantity { value: a, unit: ua },
            TypedValue::Quantity { value: b, unit: ub },
        ) => {
            if ua == ub {
                (ordering(*a, *b), String::new())
            } else {
                (
                    Outcome::Unknown,
                    format!(
                        "{ua} is compared with {ub}: convert one explicitly with a convert_unit step"
                    ),
                )
            }
        }
        (TypedValue::String { value: a }, TypedValue::String { value: b }) if !op.is_ordering() => {
            let equal = if case_sensitive {
                a.trim() == b.trim()
            } else {
                text_matches(a, b, super::definition::MatchMode::Exact, false)
                    && text_matches(b, a, super::definition::MatchMode::Exact, false)
            };
            let holds = (op == CompareOp::Eq) == equal;
            (
                if holds { Outcome::Pass } else { Outcome::Fail },
                String::new(),
            )
        }
        (TypedValue::Boolean { value: a }, TypedValue::Boolean { value: b })
            if !op.is_ordering() =>
        {
            let holds = (op == CompareOp::Eq) == (a == b);
            (
                if holds { Outcome::Pass } else { Outcome::Fail },
                String::new(),
            )
        }
        _ => (
            Outcome::Unknown,
            format!(
                "a {} cannot be compared with a {} by {}",
                left.type_name(),
                right.type_name(),
                op.symbol()
            ),
        ),
    }
}

/// Checks an external answer against the step and the inputs it was asked.
fn check_output(
    step: &super::definition::ExternalStep,
    output: &ExternalOutput,
    digest: &str,
) -> Result<TypedValue, String> {
    if output.inputs_digest != digest {
        return Err(format!("the answer for {} was for other inputs", step.id));
    }
    if let Some(capability) = &output.capability
        && capability != &step.capability
    {
        return Err(format!(
            "the answer for {} is for {capability}, not {}",
            step.id, step.capability
        ));
    }
    if output.model_id.trim().is_empty() {
        return Err(format!("the answer for {} names no model", step.id));
    }
    typed_output(&step.output, &output.output)
        .map_err(|reason| format!("the answer for {}: {reason}", step.id))
}

fn typed_output(spec: &OutputSpec, value: &Value) -> Result<TypedValue, String> {
    match (spec.value_type, value) {
        (ValueType::String, Value::String(text)) => {
            if spec.choices.is_empty() || spec.choices.contains(text) {
                Ok(TypedValue::String {
                    value: text.clone(),
                })
            } else {
                Err(format!(
                    "{text:?} is not one of {}",
                    spec.choices.join(", ")
                ))
            }
        }
        (ValueType::Number, Value::Number(number)) => Ok(TypedValue::Number {
            value: number.as_f64().unwrap_or(f64::NAN),
        }),
        (ValueType::Boolean, Value::Bool(flag)) => Ok(TypedValue::Boolean { value: *flag }),
        (ValueType::Quantity, Value::Object(map)) => {
            let number = map
                .get("value")
                .and_then(Value::as_f64)
                .ok_or("a quantity is {\"value\": number, \"unit\": text}")?;
            let unit = map
                .get("unit")
                .and_then(Value::as_str)
                .and_then(units::find)
                .ok_or("the quantity's unit is not one this engine knows")?;
            if let Some(expected) = spec.unit.as_deref().and_then(units::find)
                && expected.dimension != unit.dimension
            {
                return Err(format!("{} is not a {}", unit.symbol, expected.dimension));
            }
            Ok(TypedValue::Quantity {
                value: number,
                unit: unit.symbol.into(),
            })
        }
        (value_type, _) => Err(format!("the answer is not a {}", value_type.name())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_words_are_found_regardless_of_case() {
        assert!(contains_words("VOID", "void"));
        assert!(contains_words("Form IR-7", "form ir-7"));
        assert!(!contains_words("Avoid", "void"));
        assert!(contains_words("Max pressure (MPa)", "Max pressure"));
    }
}
