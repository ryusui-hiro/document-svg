//! The recipe and evidence tools: check an inspection recipe and plan it
//! as a dry run, check a robot work card and an action sketch, verify a
//! grounded answer and compare several models' annotations.
//!
//! None of them writes a file or calls a model; their schemas live here
//! beside them and [`super::tools`] puts each where it has always been
//! listed.

use std::path::Path;

use base64::Engine;
use serde_json::{Value, json};

use super::{MAX_LINE_BYTES, Server};

/// The recipe tools: check an inspection recipe and plan it as a dry run.
/// Nothing is written and no model is called.
impl Server {
    fn recipe_value(&self, arguments: &Value) -> Result<Value, String> {
        let value = match (&arguments["recipe"], arguments["recipe_path"].as_str()) {
            (Value::Object(_), _) => arguments["recipe"].clone(),
            (Value::String(text), _) => serde_json::from_str(text)
                .map_err(|problem| format!("recipe is not JSON: {problem}"))?,
            (_, Some(path)) => {
                let path = self.allowed(path)?;
                let bytes =
                    crate::convert::read_limited_file(&path, MAX_LINE_BYTES as u64, "recipe")
                        .map_err(|problem| problem.to_string())?;
                serde_json::from_slice(&bytes)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?
            }
            _ => return Err("give recipe (the recipe JSON) or recipe_path".into()),
        };
        Ok(
            if value["kind"].as_str() == Some(crate::sdk::recipe::definition::PACKAGE_KIND) {
                value["recipe"].clone()
            } else {
                value
            },
        )
    }

    pub(super) fn validate_recipe(&self, arguments: &Value) -> Result<Value, String> {
        let recipe = self.recipe_value(arguments)?;
        let variables = arguments.get("variables").filter(|value| value.is_object());
        let (_, report) = crate::sdk::recipe::validate_value(&recipe, variables);
        Ok(json!([{"type": "text", "text": format!(
            "{}: {} error(s), {} warning(s).\n{}",
            if report.valid { "valid" } else { "invalid" },
            report.errors,
            report.warnings,
            serde_json::to_string_pretty(&report).unwrap_or_default()
        )}]))
    }

    /// Check a robot work card and its evidence on the documents as they
    /// are now. Nothing is written and nothing is sent to a robot.
    pub(super) fn validate_action_sketch(&self, arguments: &Value) -> Result<Value, String> {
        use crate::action_sketch::{self as sketch, PolicyAdapter, PolicyProfile, ValidateOptions};
        let value = self.json_argument(arguments, "sketch", "sketch_path")?;
        let profile: Option<PolicyProfile> = match &arguments["profile"] {
            Value::Null => None,
            Value::String(name) if name == "demo" => {
                Some(sketch::ActionSketcherLiberoAdapter::demo_profile())
            }
            Value::String(text) => Some(
                serde_json::from_str(text)
                    .map_err(|problem| format!("profile is not a policy profile: {problem}"))?,
            ),
            other => Some(
                serde_json::from_value(other.clone())
                    .map_err(|problem| format!("profile is not a policy profile: {problem}"))?,
            ),
        };
        let options = ValidateOptions {
            profile: profile.as_ref(),
        };
        let (parsed, mut report) = sketch::validate_value(&value, &options);
        let mut result = json!({"validation": report});
        if let Some(path) = arguments["svg"].as_str() {
            let path = self.allowed(path)?;
            let bytes = crate::convert::read_limited_file(
                &path,
                sketch::limits::MAX_DOCUMENT_BYTES as u64,
                "svg",
            )
            .map_err(|problem| problem.to_string())?;
            let base = parsed
                .as_ref()
                .ok_or("the sketch is not valid enough to compare the SVG with")?;
            let read = sketch::import_svg(&bytes, Some(base), None)?;
            report = sketch::validate(&read.sketch, &options);
            result["validation"] = json!(report);
            result["import"] = json!({
                "sketchFrom": read.sketch_from,
                "baseRevision": read.base.plan_revision,
                "planRevision": read.sketch.plan_revision,
                "changes": read.changes,
                "patch": read.patch,
                "warnings": read.warnings,
                "sketch": read.sketch,
            });
        }
        if let (Some(profile), Some(current)) = (profile, parsed.filter(|_| report.is_valid())) {
            let adapter = sketch::ActionSketcherLiberoAdapter::new(profile);
            let current = match result["import"]["sketch"].clone() {
                Value::Null => current,
                imported => {
                    serde_json::from_value(imported).map_err(|problem| problem.to_string())?
                }
            };
            let request = sketch::PolicyRequest::for_sketch(&current, "mcp-preview");
            result["policyInput"] = match adapter.encode(&current, &request) {
                Ok(bundle) => json!(bundle),
                Err(issues) => json!({"status": "refused", "issues": issues}),
            };
        }
        let text = serde_json::to_string_pretty(&result).map_err(|problem| problem.to_string())?;
        Ok(json!([{"type": "text", "text": text}]))
    }

    /// Check a model's grounded answer claim by claim on a document as it
    /// is now. Nothing is written and no model is called.
    pub(super) fn verify_answer(&self, arguments: &Value) -> Result<Value, String> {
        use crate::sdk::grounding;
        let value = self.json_argument(arguments, "answer", "answer_path")?;
        let (manifest, indexes) = match arguments["manifest"].as_str() {
            Some(path) => {
                let path = self.allowed(path)?;
                crate::sdk::manifest::read_indexed(&path)
                    .map_err(|problem| format!("could not read {}: {problem}", path.display()))?
            }
            None => {
                let id = value["document"]["documentId"]
                    .as_str()
                    .map(|id| json!({"documentId": id}));
                let indexed = self.indexed(arguments, "input", id.as_ref(), false)?;
                let indexes = indexed.indexes();
                (indexed.manifest, indexes)
            }
        };
        let mut options = grounding::VerifyOptions::default();
        if let Some(legend) = arguments.get("legend").filter(|legend| !legend.is_null()) {
            options.legend = serde_json::from_value(legend.clone()).map_err(|problem| {
                format!("legend is not an object of strings (symbol: meaning): {problem}")
            })?;
        }
        let report = grounding::verify_value_with(&value, &manifest, &indexes, &options);
        let mut result = json!({"report": report});
        if arguments["kept"].as_bool() == Some(true)
            && let Ok(answer) = serde_json::from_value::<grounding::GroundedAnswer>(value)
        {
            result["kept"] = json!(grounding::kept_answer(&answer, &report));
            result["annotations"] =
                json!(grounding::evidence_annotations(&answer, &report, &manifest));
        }
        Ok(json!([{"type": "text", "text": format!(
            "{} of {} claim(s) supported, {} inferred only, {} not; {} citation(s) dropped. Supported means the cited text exists where cited in this revision, not that the claim is true.\n{}",
            report.summary.supported,
            report.summary.claims,
            report.summary.inferred_only,
            report.summary.unsupported,
            report.summary.citations_dropped,
            serde_json::to_string_pretty(&result).unwrap_or_default()
        )}]))
    }

    /// Compare several models' sidecars or grounded answers on one revision
    /// of a document. Nothing is written, decided or sent to a model.
    pub(super) fn compare_annotations(&self, arguments: &Value) -> Result<Value, String> {
        use crate::sdk::compare;
        let mut inputs = Vec::new();
        for (position, value) in arguments["sidecars"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let value = match value {
                Value::String(text) => serde_json::from_str(text)
                    .map_err(|problem| format!("sidecars[{position}] is not JSON: {problem}"))?,
                other => other.clone(),
            };
            let bytes = serde_json::to_vec(&value).unwrap_or_default();
            let name = format!("inline-{}", &crate::sdk::manifest::sha256_hex(&bytes)[..12]);
            inputs.push(compare::CompareInput { name, value });
        }
        for path in arguments["sidecar_paths"].as_array().into_iter().flatten() {
            let path = path
                .as_str()
                .ok_or("sidecar_paths holds paths as strings")?;
            let full = self.allowed(path)?;
            let bytes = crate::convert::read_limited_file(&full, MAX_LINE_BYTES as u64, "sidecar")
                .map_err(|problem| problem.to_string())?;
            let value = serde_json::from_slice(&bytes)
                .map_err(|problem| format!("{}: {problem}", full.display()))?;
            inputs.push(compare::CompareInput {
                name: path.to_string(),
                value,
            });
        }
        if inputs.len() < 2 {
            return Err(
                "give two or more sidecars or grounded answers in sidecars or sidecar_paths".into(),
            );
        }
        let options = compare::CompareOptions {
            iou: arguments["iou"].as_f64().unwrap_or(compare::DEFAULT_IOU),
            text_overlap: arguments["text_overlap"]
                .as_f64()
                .unwrap_or(compare::DEFAULT_TEXT_OVERLAP),
        };
        let page = arguments["page"].as_str();
        let (manifest, indexes, page_svg) = match arguments["manifest"].as_str() {
            Some(path) => {
                let path = self.allowed(path)?;
                let (manifest, indexes) = crate::sdk::manifest::read_indexed(&path)
                    .map_err(|problem| format!("could not read {}: {problem}", path.display()))?;
                let svg = page
                    .and_then(|page| manifest.page(page))
                    .filter(|page| !page.svg.contains(['/', '\\']) && !page.svg.starts_with('.'))
                    .and_then(|page| {
                        std::fs::read(path.parent().unwrap_or(Path::new(".")).join(&page.svg)).ok()
                    });
                (manifest, indexes, svg)
            }
            None => {
                let mut ids: Vec<&str> = inputs
                    .iter()
                    .filter_map(|input| {
                        input.value["documentId"]
                            .as_str()
                            .or_else(|| input.value["document"]["documentId"].as_str())
                    })
                    .collect();
                ids.sort_unstable();
                ids.dedup();
                if ids.len() > 1 && arguments["document_id"].is_null() {
                    return Err(format!(
                        "the inputs name different documents ({}); give document_id",
                        ids.join(", ")
                    ));
                }
                let id = ids.first().map(|id| json!({"documentId": id}));
                let indexed = self.indexed(arguments, "input", id.as_ref(), page.is_some())?;
                let indexes = indexed.indexes();
                let svg = page.and_then(|page| {
                    indexed
                        .pages
                        .iter()
                        .find(|indexed| indexed.elements.page_id == page)
                        .and_then(|indexed| indexed.svg.clone())
                        .map(String::into_bytes)
                });
                (indexed.manifest, indexes, svg)
            }
        };
        let report = compare::compare(&inputs, &manifest, &indexes, &options)?;
        let mut result = json!({"report": report});
        if arguments["review"].as_bool() == Some(true) {
            result["review"] = json!(compare::review_set(&report));
        }
        if !arguments["session"].is_null() || arguments["session_path"].is_string() {
            let value = self.json_argument(arguments, "session", "session_path")?;
            let session: crate::sdk::DocumentSession = serde_json::from_value(value)
                .map_err(|problem| format!("not a session: {problem}"))?;
            result["commands"] = json!(compare::review_commands(&report, &session)?);
        }
        let summary = &report.summary;
        let text = format!(
            "{} agree, {} disagree, {} only in some inputs, {} unresolved, {} set apart; {} of {} input(s) compared; {} item(s) for a person to review. {}\n{}",
            summary.agree,
            summary.disagree,
            summary.only_in,
            summary.unresolved,
            summary.set_apart,
            summary.compared,
            summary.inputs,
            summary.review,
            compare::MEANING,
            serde_json::to_string_pretty(&result).unwrap_or_default()
        );
        let Some(page) = page else {
            return Ok(json!([{"type": "text", "text": text}]));
        };
        let composed = compare::overlay(&report, &manifest, &indexes, page, page_svg.as_deref())?;
        let folder = tempfile::tempdir().map_err(|problem| problem.to_string())?;
        let svg = folder.path().join("overlay.svg");
        let png = folder.path().join("overlay.png");
        std::fs::write(&svg, &composed).map_err(|problem| problem.to_string())?;
        crate::svg_to_document(&svg, &png, &crate::ReverseOptions::default())
            .map_err(|problem| format!("could not draw the overlay: {problem}"))?;
        let image = std::fs::read(&png).map_err(|problem| problem.to_string())?;
        Ok(json!([
            {"type": "image", "mimeType": "image/png",
             "data": base64::engine::general_purpose::STANDARD.encode(image)},
            {"type": "text", "text": format!(
                "{page} with the findings over it: agree in green, disagree in red, only in some inputs in dark yellow, all dashed (none is decided).\n{text}"
            )}
        ]))
    }

    pub(super) fn validate_work_card(&self, arguments: &Value) -> Result<Value, String> {
        use crate::workcard;
        let card = self.json_argument(arguments, "card", "card_path")?;
        let ids: std::collections::BTreeMap<String, String> = card["documents"]
            .as_array()
            .map(|documents| {
                documents
                    .iter()
                    .filter_map(|document| {
                        Some((
                            document["role"].as_str()?.to_string(),
                            document["documentId"].as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut documents = Vec::new();
        if let Some(map) = arguments["documents"].as_object() {
            for (role, path) in map {
                let path = path.as_str().ok_or("documents are paths by role")?;
                let id = ids
                    .get(role)
                    .ok_or_else(|| format!("the card has no document with role {role:?}"))?;
                let document = self.indexed(
                    &json!({"input": path}),
                    "input",
                    Some(&json!({"documentId": id})),
                    false,
                )?;
                let indexes = document.indexes();
                documents.push((role.clone(), document.manifest, indexes));
            }
        }
        let optional = |key: &str, path_key: &str| {
            if arguments[key].is_null() && arguments[path_key].is_null() {
                Ok(None)
            } else {
                self.json_argument(arguments, key, path_key).map(Some)
            }
        };
        let recipe = match optional("recipe", "recipe_path")? {
            Some(value) => {
                let value = if value["kind"].as_str()
                    == Some(crate::sdk::recipe::definition::PACKAGE_KIND)
                {
                    value["recipe"].clone()
                } else {
                    value
                };
                let (definition, report) = crate::sdk::recipe::validate_value(&value, None);
                Some(definition.ok_or_else(|| {
                    format!(
                        "the recipe is invalid; validate_recipe says why.\n{}",
                        serde_json::to_string_pretty(&report).unwrap_or_default()
                    )
                })?)
            }
            None => None,
        };
        let adapter = match optional("adapter", "adapter_path")? {
            Some(value) => {
                let value = if value.get("initial").is_some() {
                    value["capabilities"].clone()
                } else {
                    value
                };
                Some(
                    serde_json::from_value::<workcard::AdapterCapabilities>(value)
                        .map_err(|problem| format!("adapter: {problem}"))?,
                )
            }
            None => None,
        };
        let current: Vec<workcard::CurrentDocument<'_>> = documents
            .iter()
            .map(|(role, manifest, indexes)| workcard::CurrentDocument {
                role,
                manifest,
                indexes,
            })
            .collect();
        let (_, report) = workcard::validate_value(
            &card,
            &workcard::ValidateOptions {
                documents: &current,
                recipe: recipe.as_ref(),
                adapter: adapter.as_ref(),
            },
        );
        Ok(json!([{"type": "text", "text": format!(
            "{}; executable: {}.\n{}",
            report.status.name(),
            report.executable,
            serde_json::to_string_pretty(&report).unwrap_or_default()
        )}]))
    }

    pub(super) fn plan_recipe(&self, arguments: &Value) -> Result<Value, String> {
        let recipe_value = self.recipe_value(arguments)?;
        let (definition, report) = crate::sdk::recipe::validate_value(&recipe_value, None);
        let Some(definition) = definition else {
            return Err(format!(
                "the recipe is invalid; validate_recipe says why.\n{}",
                serde_json::to_string_pretty(&report).unwrap_or_default()
            ));
        };
        let mut paths: Vec<(String, String)> = Vec::new();
        if let Some(map) = arguments["documents"].as_object() {
            for (role, path) in map {
                let path = path.as_str().ok_or("documents are paths by role")?;
                paths.push((role.clone(), path.to_string()));
            }
        }
        if let Some(path) = arguments["input"].as_str() {
            let role = definition
                .annotated_role()
                .unwrap_or("document")
                .to_string();
            paths.push((role, path.to_string()));
        }
        if paths.is_empty() {
            return Err("give documents (paths by role) or input".into());
        }
        let sidecar = match self.sidecar(arguments) {
            Ok(value) => Some(Self::annotation_set(value)?),
            Err(_)
                if arguments["annotations"].is_null()
                    && arguments["annotations_path"].is_null() =>
            {
                None
            }
            Err(problem) => return Err(problem),
        };
        let mut documents = Vec::new();
        for (role, path) in &paths {
            let document = self.indexed(
                &json!({"input": path}),
                "input",
                sidecar
                    .as_ref()
                    .filter(|_| Some(role.as_str()) == definition.annotated_role())
                    .map(|set| json!({"documentId": set.document_id}))
                    .as_ref(),
                false,
            )?;
            let indexes = document.indexes();
            documents.push((role.clone(), document.manifest, indexes));
        }
        let adapters: Vec<(String, crate::sdk::recipe::IndexedAdapter<'_>)> = documents
            .iter()
            .map(|(role, manifest, indexes)| {
                (
                    role.clone(),
                    crate::sdk::recipe::IndexedAdapter::new(manifest, indexes),
                )
            })
            .collect();
        let roles: Vec<crate::sdk::recipe::RoleDocument<'_>> = adapters
            .iter()
            .map(|(role, adapter)| crate::sdk::recipe::RoleDocument {
                role,
                adapter: adapter as &dyn crate::sdk::recipe::DocumentAdapter,
            })
            .collect();
        let options = crate::sdk::recipe::PlanOptions {
            variables: match arguments.get("variables") {
                Some(Value::Object(map)) => map.clone().into_iter().collect(),
                _ => std::collections::BTreeMap::new(),
            },
            external: match arguments.get("external") {
                Some(value @ Value::Array(_)) => serde_json::from_value(value.clone())
                    .map_err(|problem| format!("external: {problem}"))?,
                _ => Vec::new(),
            },
            run_id: None,
            parent_run_id: None,
        };
        let run = crate::sdk::recipe::plan(&definition, &roles, sidecar.as_ref(), &options, None);
        let set = sidecar.or_else(|| {
            documents
                .iter()
                .find(|(role, _, _)| Some(role.as_str()) == definition.annotated_role())
                .map(|(_, manifest, _)| crate::sdk::AnnotationSet::new(manifest))
        });
        let dry_run = set.map(|set| crate::sdk::recipe::dry_run(&run, &set));
        let mut text = format!(
            "{} {}: {} of {} target(s) resolved, {} finding(s), {} proposal(s); nothing was written.\n",
            run.run_id,
            run.status.name(),
            run.summary.resolved,
            run.summary.targets,
            run.summary.findings,
            run.summary.proposals
        );
        for reason in &run.reasons {
            text.push_str(&format!("- {reason}\n"));
        }
        text.push_str(
            &serde_json::to_string_pretty(&json!({"run": run, "dryRun": dry_run}))
                .unwrap_or_default(),
        );
        Ok(json!([{"type": "text", "text": text}]))
    }
}

/// The recipe tool schemas, listed after validate_session.
pub(super) fn tools(read_only: &Value) -> Vec<Value> {
    let tools = json!([
    {
        "name": "validate_recipe",
        "title": "Check an inspection recipe",
        "description": "Check an inspection recipe (schemas/1.0/recipe.schema.json): its shape, step types, references, value types, units and limits, and with variables the values given. A step type this version does not run makes the recipe invalid rather than being skipped. No model is used.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "recipe": {"type": ["object", "string"], "description": "The recipe JSON, or a package holding it."},
                "recipe_path": {"type": "string", "description": "Or a path to it."},
                "variables": {"type": "object", "description": "Variable values; a quantity as {value, unit}."}
            }
        },
        "annotations": read_only
    },
    {
        "name": "plan_recipe",
        "title": "Plan an inspection recipe as a dry run",
        "description": "Run an inspection recipe on documents of its family without changing anything: each target found by label, column heading, text or source reference (resolved, missing, ambiguous or unsupported, with candidates), the values read with their units, the comparisons, and the annotations it would propose with evidence. Returns the run record and what applying it to the sidecar would add, update or put beside a person's annotation. External (model) steps take the answers given in external; without them the run waits and lists the questions. Nothing is written; apply with docsvg recipe apply.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "recipe": {"type": ["object", "string"]},
                "recipe_path": {"type": "string"},
                "documents": {"type": "object", "additionalProperties": {"type": "string"}, "description": "Path of each document by role, e.g. {\"report\": \"report.pdf\", \"spec\": \"spec.xlsx\"}."},
                "input": {"type": "string", "description": "Or the path of the one annotated document."},
                "annotations": {"type": ["object", "string"], "description": "The annotated document's sidecar, to report clashes and what would change."},
                "annotations_path": {"type": "string"},
                "variables": {"type": "object"},
                "external": {"type": "array", "items": {"type": "object"}, "description": "Answers of external steps: {stepId, modelId, inputsDigest, observation, output}."}
            }
        },
        "annotations": read_only
    },
    ]);
    match tools {
        Value::Array(tools) => tools,
        _ => unreachable!("the recipe tools are a list"),
    }
}

/// The work card tool, listed after layered_asset.
pub(super) fn work_card_tool(read_only: &Value) -> Value {
    json!({
    "name": "validate_work_card",
    "title": "Check a robot work card against its documents",
    "description": "Check a robot work card (schemas/1.0/work-card.schema.json: steps, objects, locations, preconditions, safety holds and expected results, each resting on evidence with document id, source SHA-256, display revision, page, SDK selectors and the quoted value with its unit). Without documents it checks the card alone: undefined or duplicate objects, conflicting goals, dependency cycles, parameters that disagree with their evidence. With documents (paths by role) it resolves every piece of evidence on the current revision: resolved, orphaned, ambiguous, changed or stale. A revised document makes the card stale and blocked; with recipe, where the evidence would now be and whether its value changed is reported, but the card is never re-pointed. executable is true only when the card is current, approved for this content and adapter offers every capability it needs. Nothing is written and nothing is sent to a robot; generating, reviewing, drawing and running are docsvg workcard.",
    "inputSchema": {
        "type": "object",
        "properties": {
            "card": {"type": ["object", "string"], "description": "The work card JSON."},
            "card_path": {"type": "string", "description": "Or a path to it."},
            "documents": {"type": "object", "additionalProperties": {"type": "string"}, "description": "Path of each document as it is now, by the card's role, e.g. {\"drawing\": \"tray.svg\"}."},
            "recipe": {"type": ["object", "string"], "description": "The card's inspection recipe, to say where recipe evidence is on a new revision."},
            "recipe_path": {"type": "string"},
            "adapter": {"type": ["object", "string"], "description": "Adapter capabilities {adapterId, kind, capabilities}, or a fake adapter script."},
            "adapter_path": {"type": "string"}
        }
    },
    "annotations": read_only
    })
}

/// The grounded answer tool, listed after reanchor_annotations.
pub(super) fn verify_answer_tool(read_only: &Value) -> Value {
    json!({
        "name": "verify_answer",
        "title": "Check a grounded answer against its document",
        "description": "Check a model's answer about a document claim by claim (schemas/1.0/grounded-answer.schema.json or its strict form for Structured Outputs; `docsvg annotate answer-schema` prints them). Each claim is quoted, computed or inferred and cites the document id, revision (source SHA-256), page (page-0001 or the physical number from 1, as read_pages numbers pages) and a quote, element ids, a box in page points or SDK selectors. Every citation is resolved on the document as it is now: wrong_document, stale_revision, page_not_found, quote_not_found, wrong_page (with where the quote is), ambiguous, element_not_found or location_mismatch; quotes are compared exactly, then after whitespace, NFKC and hyphenation rules, and the document's own words are returned, never a corrected quote. A claim's numbers and units must be in its cited text (number_mismatch, unit_mismatch), not only where it is struck through (struck_value), and not be a table symbol such as X or - (symbol_not_number) or a blank cell (blank_cell); a computed claim's formula must give its result (computation_mismatch); quoted claims without citations are uncited and inferred claims at best inferred_only. supported means the cited text exists where cited, not that the claim is true. With kept, also returns the answer with only the kept claims and their evidence as an annotation sidecar for draw_annotations. No model is called and nothing is written.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "answer": {"type": ["object", "string"], "description": "The grounded answer JSON."},
                "answer_path": {"type": "string", "description": "Or a path to it."},
                "input": {"type": "string", "description": "The document, indexed under the answer's document id."},
                "manifest": {"type": "string", "description": "Or the manifest.json docsvg manifest --output wrote, with the element indexes beside it."},
                "document_id": {"type": "string"},
                "kept": {"type": "boolean", "description": "Also return the kept answer and the evidence annotations."},
                "legend": {"type": "object", "additionalProperties": {"type": "string"}, "description": "What the document's table symbols mean, from its own legend, such as {\"X\": \"withheld\", \"\": \"not surveyed\"} (the key \"\" for a blank cell): added to symbol_not_number and blank_cell reasons as meaning. Never guessed."}
            }
        },
        "annotations": read_only
    })
}

/// The comparison tool, listed after verify_answer.
pub(super) fn compare_annotations_tool(read_only: &Value) -> Value {
    json!({
        "name": "compare_annotations",
        "title": "Compare several models' annotations at the same places",
        "description": "Compare two or more annotation sidecars or grounded answers (from different models, runs or people) about one document. Each is resolved on the document as it is now; grounded answers are verified first and their found evidence compared. Items of different inputs are matched by place: overlapping text ranges (text_overlap), otherwise the same elements, otherwise overlapping boxes (iou). What they say (label and value, or comment; a claim's values or text) is compared exactly, then normalised. Findings are agree (every input says the same there), disagree, or only_in (some inputs have nothing there); annotations that do not resolve are unresolved, and inputs or annotations made on another document, revision or rendition are set apart with the reason (reanchor_annotations first). Every item keeps its origin (provider, model, runId). Nothing is adopted or rejected and no majority is taken: with review, the disagree and only_in items come back as undecided proposals (an annotation sidecar); with a session, as propose commands for the session's review queue, which a host applies and a person decides. With page, the page is drawn with agree in green, disagree in red and only_in in dark yellow. The order of the inputs does not change the result. No model is called and nothing is written.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "sidecars": {"type": "array", "items": {"type": ["object", "string"]}, "description": "Annotation sidecars or grounded answers as JSON."},
                "sidecar_paths": {"type": "array", "items": {"type": "string"}, "description": "Or paths to them."},
                "input": {"type": "string", "description": "The document, indexed under the inputs' document id."},
                "manifest": {"type": "string", "description": "Or the manifest.json docsvg manifest --output wrote, with the element indexes beside it."},
                "document_id": {"type": "string"},
                "iou": {"type": "number", "minimum": 0, "maximum": 1, "description": "Least box intersection over union for a region match. Default 0.5."},
                "text_overlap": {"type": "number", "minimum": 0, "maximum": 1, "description": "Least text range intersection over union for a text match. Default 0.5."},
                "review": {"type": "boolean", "description": "Also return the review queue as an annotation sidecar of undecided proposals."},
                "session": {"type": ["object", "string"], "description": "A session: also return propose commands that queue the disagree and only_in items in it."},
                "session_path": {"type": "string"},
                "page": {"type": "string", "description": "Also draw this page with the findings over it, as a PNG."}
            }
        },
        "annotations": read_only
    })
}

/// The action sketch tool, listed after plan_work.
pub(super) fn action_sketch_tool(read_only: &Value) -> Value {
    json!({
        "name": "validate_action_sketch",
        "title": "Check an action sketch for a robot policy",
        "description": "Check an action sketch (document-svg/robot-sketch 0.1, RFC #325: boxes, points, translation arrows, paths and rotation cues drawn on one camera frame or document page, with the observation's id and SHA-256, display and viewport revisions, plan revision, relations such as part-of and move-to, intent, provenance and whether a person confirmed it; `docsvg sketch schema` prints the schema). Reports errors and warnings with codes and the primitive they concern: dangling or wrong-kind references, inverted boxes, NaN or Infinity, coordinates off the image, a part-of point outside its box, unit or space mismatches, a display transform that disagrees with its steps, unknown kinds, limits. With profile (an object, or \"demo\" for the built-in Action-Sketcher demo profile) it also checks what that policy accepts and returns the answer the policy would be given. With svg (an overlay from docsvg sketch render, possibly edited by hand) it reads the edits back as a typed patch and checks the sketch after them. Coordinates stay in image pixels or page points: nothing is resolved in a robot frame, no model is run and nothing is sent to a robot.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "sketch": {"type": ["object", "string"], "description": "The sketch JSON."},
                "sketch_path": {"type": "string", "description": "Or a path to it."},
                "profile": {"type": ["object", "string"], "description": "A policy profile, or \"demo\"."},
                "svg": {"type": "string", "description": "Path to an overlay SVG to read back as edits of the sketch."}
            }
        },
        "annotations": read_only
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::super::tests::{call, session};

    #[test]
    fn plans_a_recipe_as_a_dry_run_without_writing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/recipe");
        for (from, to) in [
            ("documents/report-b.pdf", "report.pdf"),
            ("documents/spec.xlsx", "spec.xlsx"),
            ("recipes/pump-inspection.recipe.json", "pump.recipe.json"),
        ] {
            std::fs::copy(fixtures.join(from), folder.path().join(to)).unwrap();
        }
        let before = std::fs::read_dir(folder.path()).unwrap().count();
        let broken = json!({"schemaVersion": "1.0", "recipeId": "x", "revision": 1,
            "confirmation": {"status": "draft"}, "documents": [{"role": "r", "family": "f"}],
            "steps": [{"id": "s", "type": "script"}]});
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "validate_recipe",
                    json!({"recipe_path": "pump.recipe.json"}),
                ),
                call(2, "validate_recipe", json!({"recipe": broken})),
                call(
                    3,
                    "plan_recipe",
                    json!({"recipe_path": "pump.recipe.json",
                           "documents": {"report": "report.pdf", "spec": "spec.xlsx"}}),
                ),
                call(
                    4,
                    "plan_recipe",
                    json!({"recipe_path": "pump.recipe.json", "input": "report.pdf"}),
                ),
            ],
        );
        let text = |reply: &Value| {
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string()
        };
        assert!(
            text(&replies[0]).starts_with("valid"),
            "{}",
            text(&replies[0])
        );
        assert!(text(&replies[1]).contains("unsupported_step"));
        let planned = text(&replies[2]);
        assert!(
            planned.contains(" planned: 5 of 5 target(s) resolved"),
            "{planned}"
        );
        assert!(planned.contains("\"0.38 MPa\""));
        assert!(planned.contains("\"wouldAdd\""));
        // Without the specification sheet the run is invalid, and says so.
        assert!(
            text(&replies[3]).contains("invalid"),
            "{}",
            text(&replies[3])
        );
        let after = std::fs::read_dir(folder.path()).unwrap().count();
        assert_eq!(before, after);
    }

    #[test]
    fn validates_a_work_card_without_writing_or_running_anything() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workcard");
        for (from, to) in [
            ("documents/tray-asbuilt.svg", "tray.svg"),
            ("documents/tray-asbuilt-rev-c.svg", "tray-rev-c.svg"),
            ("documents/procedure.pdf", "procedure.pdf"),
            ("tray-kitting.recipe.json", "tray.recipe.json"),
            ("fake-adapter.json", "adapter.json"),
        ] {
            std::fs::copy(fixtures.join(from), folder.path().join(to)).unwrap();
        }
        let read = |name: &str| -> Value {
            serde_json::from_slice(&std::fs::read(fixtures.join(name)).unwrap()).unwrap()
        };
        let index = |name: &str, id: &str| {
            crate::sdk::index_path(
                &fixtures.join("documents").join(name),
                &crate::ConvertOptions::default(),
                crate::sdk::IndexOptions {
                    document_id: Some(id.into()),
                    ..crate::sdk::IndexOptions::default()
                },
            )
            .unwrap()
        };
        let drawing = index("tray-asbuilt.svg", "DWG-T1");
        let procedure = index("procedure.pdf", "WS-12");
        let (drawing_indexes, procedure_indexes) = (drawing.indexes(), procedure.indexes());
        let set: crate::sdk::AnnotationSet =
            serde_json::from_value(read("procedure.annotations.json")).unwrap();
        let (recipe, _) =
            crate::sdk::recipe::validate_value(&read("tray-kitting.recipe.json"), None);
        let spec: crate::workcard::CardSpec =
            serde_json::from_value(read("tray-kitting.spec.json")).unwrap();
        let report = crate::workcard::generate(
            &spec,
            recipe.as_ref(),
            &[
                crate::workcard::SourceDocument {
                    role: "drawing",
                    manifest: &drawing.manifest,
                    indexes: &drawing_indexes,
                    annotations: None,
                },
                crate::workcard::SourceDocument {
                    role: "procedure",
                    manifest: &procedure.manifest,
                    indexes: &procedure_indexes,
                    annotations: Some(&set),
                },
            ],
        );
        let card = serde_json::to_value(report.card.unwrap()).unwrap();
        let before = std::fs::read_dir(folder.path()).unwrap().count();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "validate_work_card", json!({"card": card})),
                call(
                    2,
                    "validate_work_card",
                    json!({"card": card, "adapter_path": "adapter.json",
                           "documents": {"drawing": "tray.svg", "procedure": "procedure.pdf"}}),
                ),
                call(
                    3,
                    "validate_work_card",
                    json!({"card": card, "recipe_path": "tray.recipe.json",
                           "documents": {"drawing": "tray-rev-c.svg", "procedure": "procedure.pdf"}}),
                ),
                call(
                    4,
                    "validate_work_card",
                    json!({"card": {"kind": "nothing"}}),
                ),
            ],
        );
        let text = |reply: &Value| {
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string()
        };
        assert!(
            text(&replies[0]).starts_with("unchecked"),
            "{}",
            text(&replies[0])
        );
        let current = text(&replies[1]);
        assert!(
            current.starts_with("current; executable: false"),
            "{current}"
        );
        assert!(current.contains("not approved"), "{current}");
        let stale = text(&replies[2]);
        assert!(stale.starts_with("stale; executable: false"), "{stale}");
        assert!(stale.contains("\"valueChanged\": true"), "{stale}");
        assert!(
            text(&replies[3]).starts_with("invalid"),
            "{}",
            text(&replies[3])
        );
        let after = std::fs::read_dir(folder.path()).unwrap().count();
        assert_eq!(before, after);
    }

    #[test]
    fn verify_answer_checks_claims_on_the_document_and_writes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/grounding");
        std::fs::copy(
            fixtures.join("documents/estimate-v1.md"),
            folder.path().join("estimate.md"),
        )
        .unwrap();
        std::fs::copy(
            fixtures.join("answers/estimate-mixed.json"),
            folder.path().join("answer.json"),
        )
        .unwrap();
        let strict: Value = serde_json::from_slice(
            &std::fs::read(fixtures.join("answers/estimate-strict.json")).unwrap(),
        )
        .unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "verify_answer",
                    json!({"answer_path": "answer.json", "input": "estimate.md"}),
                ),
                call(
                    2,
                    "verify_answer",
                    json!({"answer": strict, "input": "estimate.md", "kept": true}),
                ),
                call(3, "verify_answer", json!({"input": "estimate.md"})),
            ],
        );
        let body = |index: usize| -> Value {
            let text = replies[index]["result"]["content"][0]["text"]
                .as_str()
                .unwrap();
            serde_json::from_str(&text[text.find('\n').unwrap() + 1..]).unwrap()
        };
        let first = body(0);
        assert_eq!(first["report"]["status"], "unsupported");
        assert_eq!(first["report"]["summary"]["supported"], 9);
        let wrong_page = first["report"]["claims"]
            .as_array()
            .unwrap()
            .iter()
            .find(|claim| claim["id"] == "wrong-page")
            .unwrap();
        assert_eq!(wrong_page["status"], "wrong_page");
        assert_eq!(
            wrong_page["dropped"][0]["foundOn"][0]["pageId"],
            "page-0002"
        );
        let second = body(1);
        assert_eq!(second["report"]["status"], "supported");
        assert_eq!(second["kept"]["claims"].as_array().unwrap().len(), 2);
        assert_eq!(
            second["annotations"]["annotations"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(replies[2]["result"]["isError"], true);
        let mut names: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "library")
            .collect();
        names.sort();
        assert_eq!(names, ["answer.json", "estimate.md"]);
    }

    #[test]
    fn compare_annotations_sorts_findings_queues_disagreements_and_writes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let fixtures = root.join("tests/fixtures/annotation-compare");
        std::fs::copy(
            root.join("tests/fixtures/grounding/documents/estimate-v1.md"),
            folder.path().join("estimate.md"),
        )
        .unwrap();
        for name in ["model-a.json", "model-b.json"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let inline: Value =
            serde_json::from_slice(&std::fs::read(fixtures.join("model-c.json")).unwrap()).unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "compare_annotations",
                    json!({"sidecar_paths": ["model-a.json", "model-b.json"], "input": "estimate.md", "review": true}),
                ),
                call(
                    2,
                    "compare_annotations",
                    json!({"sidecar_paths": ["model-b.json", "model-a.json"], "sidecars": [inline], "input": "estimate.md", "page": "page-0001"}),
                ),
                call(
                    3,
                    "compare_annotations",
                    json!({"sidecar_paths": ["model-a.json"], "input": "estimate.md"}),
                ),
            ],
        );
        let body = |index: usize, part: usize| -> Value {
            let text = replies[index]["result"]["content"][part]["text"]
                .as_str()
                .unwrap();
            serde_json::from_str(&text[text.find("\n{").unwrap() + 1..]).unwrap()
        };
        let first = body(0, 0);
        assert_eq!(first["report"]["summary"]["disagree"], 1);
        assert_eq!(first["report"]["summary"]["agree"], 2);
        assert_eq!(first["review"]["annotations"].as_array().unwrap().len(), 6);
        assert!(
            first["review"]["annotations"]
                .as_array()
                .unwrap()
                .iter()
                .all(|annotation| annotation["review"]["status"] == "needs_review")
        );
        assert_eq!(replies[1]["result"]["content"][0]["type"], "image");
        let second = body(1, 1);
        assert_eq!(second["report"]["summary"]["compared"], 3);
        assert_eq!(
            second["report"]["disagree"][0]["items"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(replies[2]["result"]["isError"], true);
        let mut names: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "library")
            .collect();
        names.sort();
        assert_eq!(names, ["estimate.md", "model-a.json", "model-b.json"]);
    }

    #[test]
    fn validate_action_sketch_checks_reads_edits_back_and_writes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/action-sketch");
        std::fs::copy(
            fixtures.join("place-cup.sketch.json"),
            folder.path().join("sketch.json"),
        )
        .unwrap();
        std::fs::copy(
            fixtures.join("failures/inverted-box.json"),
            folder.path().join("bad.json"),
        )
        .unwrap();
        let sketch: crate::action_sketch::RobotSketch = serde_json::from_str(
            &std::fs::read_to_string(fixtures.join("place-cup.sketch.json")).unwrap(),
        )
        .unwrap();
        let overlay = crate::action_sketch::render(&sketch, &Default::default())
            .unwrap()
            .svg;
        let edited = overlay.replace(
            "data-sketch-id=\"goal-point\" data-sketch-kind=\"point\" cx=\"430\"",
            "data-sketch-id=\"goal-point\" data-sketch-kind=\"point\" cx=\"450\"",
        );
        assert_ne!(edited, overlay);
        std::fs::write(folder.path().join("edited.svg"), edited).unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "validate_action_sketch",
                    json!({"sketch_path": "sketch.json", "profile": "demo"}),
                ),
                call(
                    2,
                    "validate_action_sketch",
                    json!({"sketch_path": "bad.json"}),
                ),
                call(
                    3,
                    "validate_action_sketch",
                    json!({"sketch_path": "sketch.json", "svg": "edited.svg"}),
                ),
                call(4, "validate_action_sketch", json!({})),
            ],
        );
        let body = |index: usize| -> Value {
            serde_json::from_str(
                replies[index]["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap()
        };
        let first = body(0);
        assert_eq!(first["validation"]["status"], "valid");
        assert_eq!(
            first["policyInput"]["answer"]["bbox"][0],
            json!([48.0, 96.0, 88.0, 154.67])
        );
        let second = body(1);
        assert_eq!(second["validation"]["status"], "invalid");
        assert_eq!(second["validation"]["issues"][0]["code"], "inverted_box");
        assert_eq!(
            second["validation"]["issues"][0]["primitiveId"],
            "cup-region"
        );
        let third = body(2);
        assert_eq!(third["import"]["planRevision"], 5);
        assert_eq!(third["import"]["patch"]["ops"][0]["op"], "set-geometry");
        assert_eq!(
            third["import"]["patch"]["ops"][0]["primitive"]["xy"],
            json!([450.0, 260.0])
        );
        assert_eq!(replies[3]["result"]["isError"], true);
        let mut names: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "library")
            .collect();
        names.sort();
        assert_eq!(names, ["bad.json", "edited.svg", "sketch.json"]);
    }
}
