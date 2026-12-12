# Inspection recipes

An inspection recipe keeps a check someone demonstrated once — find a value, read it with its unit, compare it with a limit, annotate what fails — as typed JSON, and `docsvg recipe` repeats it on other documents of the same family without any model.

Use it when the same form, report or sheet is checked again and again: a pump inspection report against its specification sheet, a delivery note against an order. Every value it reads comes with the element it was read from; every annotation it proposes waits for a person to accept or reject it. The same contract is in Rust (`document_svg::sdk::recipe`), Node.js, WebAssembly and the MCP server.

## Before you begin {#before}

- A `docsvg` newer than 2.3.0 is on your `PATH`. See [Installation](installation.md#cli).
- Documents docsvg converts, and the [anchors and annotations](annotations.md) they get: a recipe's proposals are ordinary annotations in a sidecar.
- A recipe. `tests/fixtures/recipe/recipes/pump-inspection.recipe.json` is a complete one, with self-made fixtures to try it on.

## Run a recipe {#run}

```bash
docsvg recipe validate pump.recipe.json
docsvg recipe plan pump.recipe.json --doc report=report-b.pdf --doc spec=spec.xlsx --output run.json
docsvg recipe dry-run pump.recipe.json --doc report=report-b.pdf --doc spec=spec.xlsx --annotations notes.json
docsvg recipe apply run.json --annotations notes.json --doc report=report-b.pdf --doc spec=spec.xlsx
```

```text
acme-pump-inspection revision 2: 0 error(s), 0 warning(s)
run-86626b6496664197 planned: 5 target(s), 5 resolved, 1 finding(s), 1 proposal(s)
completed: 1 applied, 0 already there, 0 unchanged, 0 as conflicting candidates, 0 refused, 0 pending; sidecar revision 1
```

The three phases can be used separately:

1. **Validate** checks the recipe before anything runs: its schema, step types, references between steps, value types, units, limits and the variables given.
2. **Plan** (or **dry-run**) reads the documents and changes nothing. It returns a run record (`schemas/1.0/recipe-run.schema.json`): the document and display revisions read, every target `resolved`, `missing`, `ambiguous` (with candidates) or `unsupported`, each step's typed value and evidence, the findings, and the annotations it would propose with an operation id each. `dry-run` adds what applying would add, update or put beside a person's annotation.
3. **Apply** writes the proposals into the sidecar after checking the documents and the sidecar are still at the revisions the plan read, within what the caller allows (`--allow add,update,conflict`, `--max-operations`).

Exit status 0 means valid, planned, applied or reproduced; 1 means invalid, blocked, not applicable, undecided, refused or different.

## Write a recipe {#write}

```json
{
  "schemaVersion": "1.0",
  "recipeId": "acme-pump-inspection",
  "revision": 2,
  "confirmation": {"status": "confirmed", "by": "inspection-lead"},
  "documents": [
    {"role": "report", "family": "acme-pump-inspection-report", "formats": ["pdf"],
     "markers": {"all": ["ACME Pump Inspection Report", "Form IR-7"]}, "annotate": true},
    {"role": "spec", "family": "acme-pump-specification", "formats": ["xlsx"]}
  ],
  "requiredItems": ["model", "pressure"],
  "steps": [
    {"id": "model", "type": "extract", "as": "string",
     "target": {"by": "label", "label": "Model No.", "value": "auto"}},
    {"id": "pressure", "type": "extract", "as": "quantity", "dimension": "pressure",
     "target": {"by": "label", "label": "Discharge pressure", "under": "Measurements"}},
    {"id": "spec-pressure", "type": "extract", "as": "quantity", "dimension": "pressure",
     "target": {"by": "column", "document": "spec", "column": "Max pressure",
                "row": {"column": "Model", "equals": {"step": "model"}}}},
    {"id": "pressure-kpa", "type": "convert_unit", "input": {"step": "pressure"}, "to": "kPa"},
    {"id": "limit-kpa", "type": "convert_unit", "input": {"step": "spec-pressure"}, "to": "kPa"},
    {"id": "pressure-ok", "type": "assert", "left": {"step": "pressure-kpa"}, "op": "le", "right": {"step": "limit-kpa"}},
    {"id": "flag-pressure", "type": "propose_annotation", "when": {"step": "pressure-ok", "outcome": "fail"},
     "on": "pressure", "body": {"label": "over-limit", "comment": "{pressure-kpa} is above {limit-kpa}"}}
  ]
}
```

| Step | What it does |
| --- | --- |
| `query` | Finds an element. |
| `extract` | Reads a `string`, `number`, `quantity` or `boolean` from a target, or from the element a query found (`from`). |
| `convert_unit` | Converts a quantity to another unit of the same dimension (pressure, temperature, length, mass, time, voltage, current, power, frequency, rotational speed, flow, ratio). |
| `compare`, `assert` | `eq`, `ne`, `lt`, `le`, `gt`, `ge`, with an optional `tolerance`. An `assert` that fails is a finding. |
| `propose_annotation` | Proposes an annotation on a query's or extract's element, with the values in `{step}` placeholders and the elements read as evidence. |
| `external` | A judgement made outside the engine (a model, a person, a service): see [Model judgements](#external). |

Targets name what the document says, never where a demonstration clicked: `by: "label"` (the value after a colon, right of the label, or below it; `under` a heading, on a `page`, or `within` a region in fractions of the page), `by: "column"` (the cell under a heading in the row whose key column holds a value), `by: "text"`, `by: "source"` (a cell or shape reference, only for formats whose references identify one element) and `by: "element"` (an element id, valid only for the document it came from; validation warns).

A quantity's unit is read from the value (`0.38 MPa`), else from its label or column heading in brackets (`Max pressure (MPa)`), else from `defaultUnit`. When the value and the heading disagree the step stays `unknown`: which one is meant is not guessed. A comparison never converts: `450 kPa` against `0.42 MPa` is refused by validation when the units are known and stays `unknown` when they are read, until a `convert_unit` step says which unit to compare in.

## Exceptions and counter-examples {#exceptions}

```json
"exceptions": [
  {"id": "void-form", "kind": "exception", "status": "active", "sinceRevision": 1,
   "when": {"documentText": "VOID"}, "effect": "not_applicable", "note": "Voided forms are not inspected."},
  {"id": "draft-stamp", "kind": "counter_example", "status": "deprecated", "sinceRevision": 1, "deprecatedInRevision": 2,
   "when": {"documentText": "DRAFT"}, "effect": "not_applicable", "note": "Drafts are inspected since revision 2."}
]
```

Conditions are `documentText`, a step's `status`, a step's value (`{"step", "op", "value", "unit"}`), and `all`, `any`, `not`. Effects are `not_applicable` (the run proposes nothing and says why), `skip_steps` and `needs_review` (every proposal waits for review). A rule that is deprecated is kept with the revision that retired it and is no longer tested, so the recipe's history says when a case stopped counting.

A document of another family — another format, or without the `markers` its role names — is `not_applicable` before any step runs.

## Model judgements {#external}

A step of `type: "external"` asks for something the engine does not decide, such as whether a remark is routine. The engine never calls a model. It writes the question into the run (`pendingExternal`, with the inputs and their `inputsDigest`) and the run is `blocked` until an answer comes back:

```bash
docsvg recipe plan remarks.recipe.json --doc report.pdf --external answers.json --output run.json
```

```json
[{"stepId": "severity", "capability": "classify-remark", "modelId": "classifier-2026-11", "provider": "your-service",
  "inputsDigest": "sha256:49bb…", "observation": "inferred", "output": "attention"}]
```

An answer is used only for the inputs it was given (the digest must match), must have the declared type, and records the model, whether the answer was `observed` in the document or `inferred`, and the output. A step accepts inferred answers only with `allowInferred`. The run keeps the answers, so `docsvg recipe replay run.json remarks.recipe.json --doc report.pdf` reproduces it without asking again. From Rust, an `ExternalExecutor` can answer during the plan; a fresh answer makes a new run id, kept apart from runs that reused a stored one.

## Runs, resends and conflicts {#runs}

- The run id is derived from the recipe digest, the documents' revisions, the variables and the external answers: the same request is the same run, with the same operation ids. Pass `--run-id` to name it.
- Applying the same run again, or resuming after a crash, finds what is already in the sidecar and writes nothing twice. `--max-operations` stops after N; running `apply` again carries on from the recorded progress.
- Apply refuses the whole plan (`stale_document`, `stale_annotations`) when a document or its rendition changed, or the sidecar was changed by anyone else since the plan. Plan again.
- Proposals never overwrite what a person made or decided. A proposal on the same id or the same element is added beside it as a candidate that `conflictsWith` it and needs review.
- A dry run changes neither the source nor the sidecar. A plan made without `--annotations` cannot see later changes to the sidecar; give it when others edit the same sidecar.

## Share a recipe {#share}

```bash
docsvg recipe export pump.package.json --output shared.json
```

A package (`kind: "document-svg/recipe-package"`) keeps the recipe and the demonstrations it was learned from, apart. Exported without `--with-demonstrations`, a demonstration keeps only its id, how many operations it had and the roles and source hashes of its documents: no document id, file name, element id, pointer coordinate or value leaves.

**Compatibility.** Recipes carry `schemaVersion` 1.x. A reader refuses a recipe with a field or step type it does not know (`unsupported_step`, `invalid_recipe`) instead of ignoring it, because skipping a condition would change what is applied; producer data goes in `extensions`. A newer minor version is read with a warning, another major version is refused. Run records are read the other way: readers of 1.x ignore fields they do not know. The capability table lists the operation as `recipes`; the MCP server validates and plans only, so applying is left to the command line or a binding.

## Measure it {#measure}

```bash
docsvg recipe metrics runs/*.json --expectations expected.json --annotations notes.json
```

Completion rate (applicable runs that resolved every required target and decided every assertion), the unresolved rate of targets, wrong targets and wrong-target applications against expected targets, and the review steps in which a person corrected or rejected a proposal. `tests/fixtures/recipe` holds self-made forms for every case: success, a missing item, two candidates with the same label, other units, another form family and a document the recipe was not demonstrated on.

## From code and agents {#api}

```js
const { indexDocument, planRecipe, applyRecipe } = require('document-svg')
const documents = { report: await indexDocument('report.pdf'), spec: await indexDocument('spec.xlsx') }
const run = planRecipe(recipe, documents, { annotations: notes })
const { annotations, report } = applyRecipe(run, notes, documents)
```

- **Rust:** `document_svg::sdk::recipe::{validate_value, plan, dry_run, apply, replay, export_package, measure}`, with the `DocumentAdapter` trait for other document models and `ExternalExecutor` for model steps.
- **Node.js:** `validateRecipe`, `planRecipe`, `dryRunRecipe`, `applyRecipe`, `replayRecipe`, `exportRecipe`, `recipeMetrics`.
- **WebAssembly:** the same, in snake case.
- **MCP:** `validate_recipe` and `plan_recipe` (a dry run), inside the server's `--root` folders.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Ambiguous blocks the run.** Two `Discharge pressure` labels under different headings make the target `ambiguous`, with both candidates; a required item that is ambiguous or missing blocks the run and nothing is proposed. Narrow the target with `under`, `page` or `within`.

> [!WARNING]
> **Plan and apply with the same convert options.** Element ids belong to one rendition. A different docsvg version or option gives another `renditionId`, and apply refuses the plan as stale.

> [!WARNING]
> **The engine validates the procedure, not the conclusion.** A planned run says what the documents say and how it compares; whether the limit is the right one is for the person who confirms the recipe.

> [!WARNING]
> **External answers are evidence of a model, not of the document.** An answer marked `inferred` was not read from the page. Keep `allowInferred` off where the answer must be observed.

## Related pages {#related}

- [Anchors and annotations](annotations.md): The sidecars, selectors and review states recipes write.
- [Command line](cli.md): Every `docsvg` subcommand.
- [SVG for AI prompts](ai.md): The MCP server and the other agent tools.
- [Node.js](node.md): The Node.js package these functions are in.
