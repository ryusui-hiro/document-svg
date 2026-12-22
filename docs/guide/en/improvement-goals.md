# Improvement goals and scorecards

`docsvg goal score` judges one change against a goal file a person wrote: it converts the goal's corpus with the default options, counts warnings by kind, compares pages with reference pictures, runs kernel-eval comparisons and reads docsvg's own safety limits, then marks every value `improved`, `unchanged` or `worse` against a baseline scorecard. Anything worse, in any item, rejects the whole change. A long-running agent (for example one working for hours in Persistent mode) can call it after every change and keep only what it accepts.

The scorecard holds no time, absolute path, host name or other value of the machine: the same goal file, files, build and options give the same bytes. docsvg runs no command a goal names and calls no model. The results of your tests and the tokens a change took are recorded as you report them, never measured or estimated by docsvg.

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- A goal file next to its corpus: every path in it is relative to the goal file and must stay inside its folder. `docsvg goal schema` prints the JSON Schema, also [`schemas/improvement-goal-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/improvement-goal-1.0.schema.json) in the repository.
- Only public samples or files you made yourself in the corpus. Whatever the agent reads may be sent to its model; keep confidential documents out.

## Score a change {#quick}

The repository's synthetic goal, `tests/fixtures/goal/goal.json`, asks for the two library shapes of a small draw.io flow to be drawn (they are placeholders without their stencils), while a CSV table's output, a flattening kernel and the safety limits must not get worse.

```bash
mkdir -p cards
# 1. The first scorecard is the baseline: everything is recorded as new
docsvg goal score tests/fixtures/goal/goal.json --label base --output cards/0000.json

# 2. After a change: rebuild, run the required checks yourself, then score
cargo test --workspace && result=passed || result=failed
# Add --tokens N with the tokens the API reported for this change, if you have them
docsvg goal score tests/fixtures/goal/goal.json --baseline cards/0000.json \
  --label "$(git rev-parse --short HEAD)" --check unit-tests=$result \
  --output cards/0001.json

# 3. The moved values as Markdown, for the pull request draft
docsvg goal table cards/0001.json

# 4. The trend and whether to stop
docsvg goal history tests/fixtures/goal/goal.json cards/*.json
```

The first command prints the scorecard and, on standard error:

```text
baseline: 0 improved, 0 unchanged, 0 worse, 4 new
  no baseline: every value is recorded as the first measurement
```

`--tokens` takes the number you counted for the change (see [Measure and record cost](#cost)); leave it out when you do not know it. Exit status: 0 for `baseline`, `accepted` or `no_change`; 1 for `rejected` or `incomplete`; 3 when the goal, a file or the baseline is refused, in which case nothing is measured.

## The goal file {#goal}

```json
{
  "format": "document-svg/improvement-goal",
  "version": "1.0",
  "id": "drawio-library-shapes",
  "items": [
    {"id": "flow-drawio", "kind": "conversion", "role": "target",
     "input": "corpus/flow.drawio",
     "references": [{"page": 1, "png": "refs/flow-1.png"}],
     "warning_kinds": [{"id": "library_shape", "contains": "comes from a shape library"}],
     "done_when": {"max_warnings": 0, "min_structure": 0.99}},
    {"id": "parts-csv", "kind": "conversion", "role": "guard",
     "input": "corpus/parts.csv", "unchanged_output": true},
    {"id": "flatten", "kind": "kernel_eval", "role": "guard", "plan": "kernel/plan.json",
     "base_kernel": "flatten.adaptive@1", "candidate_kernel": "flatten.adaptive@1"},
    {"id": "limits", "kind": "safety_limits", "role": "guard"}
  ],
  "required_checks": [{"id": "unit-tests", "description": "cargo test --workspace, run by the caller"}],
  "stop": {"max_changes": 20, "max_consecutive_rejections": 3, "max_tokens": 2000000}
}
```

| Item kind | What it takes | What it measures |
|---|---|---|
| `conversion` | `input`; optional `sha256` (the input must be this revision), `references` (a PNG or JPEG per page), `warning_kinds`, `unchanged_output`, `similarity_tolerance`, `done_when` | The conversion with the default options: status, source format, page count, warnings in total and by kind, the SHA-256 of the pages, and pixels, structure (SSIM), edges and opacity against each reference |
| `kernel_eval` | `plan`; `base_kernel` and `candidate_kernel` as `ID@VERSION`; optional `sha256` and `base_report` (a report from `docsvg kernel-eval run` at the baseline commit) | The plan run with this build and `kernel-eval compare` of the candidate with the base, quality first |
| `safety_limits` | nothing else; always a guard | Every limit of every runtime (default and hard maximum) and the defaults that keep font outlines and draw.io sources out of the output |

`role` is `target` (meant to improve) or `guard` (must not get worse). Both reject a change that makes them worse; the difference is that only targets have to be done for the goal to be done. A warning counts as the first kind whose `contains` text it contains, and as `other` when none matches.

## What is measured and how it is judged {#metrics}

| Rule | Metrics | Worse when |
|---|---|---|
| `lower_is_better` | `warnings.total`, `warnings.<kind>`, `warnings.other` | The count rises |
| `higher_is_better` | `page.N.pixels`, `page.N.structure`, `page.N.edges`, `page.N.alpha` | The score falls by more than `similarity_tolerance`; a missing page is `null`, the worst value |
| `must_not_change` | `source_format`, `pages`, `output.sha256` with `unchanged_output`, the privacy defaults | It changes at all |
| `must_not_increase` | Every limit | It is raised, or a bounded limit becomes unbounded; a lowered limit is `changed`, not an improvement |
| `conversion_status` | `conversion.status` | `ok` becomes `failed` |
| `kernel_eval_status` | `kernel_eval.status` | It is `rejected` or `refused` (with or without a baseline), or it drops from `accepted` to `no_change` |
| `recorded` | `output.sha256` without `unchanged_output`, kernel-eval pair verdicts, the report digest | Never: shown only |

Numbers are rounded to six decimals. An item is `worse` when any of its metrics is worse, `improved` when at least one improved and none got worse, `unchanged` otherwise, and `new` when the baseline has no such item. The scorecard's `status`:

- `rejected`: an item is worse or a required check failed. One format better and another worse is rejected; so is a kernel candidate that `kernel-eval compare` rejects, such as one cheaper only by losing quality.
- `baseline`: no baseline was given and nothing failed.
- `incomplete`: nothing is worse, but a required check was not reported.
- `accepted`: at least one item improved and nothing is worse.
- `no_change`: nothing moved.

`done` is true when every target with `done_when` (and every `kernel_eval` target, done when `accepted`) is done. Conversion targets are done when the warnings are at most `max_warnings` and every referenced page reaches `min_pixels`, `min_structure` and `min_edges`.

## Required checks {#checks}

A goal lists checks by id (`required_checks`), with a description for people. docsvg never runs them: a goal file is data, and a field that named a command would let whoever edits the goal run anything on the machine that scores it. Run the checks yourself (or let the agent run them), then pass each result as `--check ID=passed` or `--check ID=failed`. A check not passed is `not_reported` and the change is at best `incomplete`; an unknown id or another status is refused. Every check in the scorecard says `"reported_by": "caller"`.

## Working agreement for long runs {#agreement}

Give the agent these rules with the goal, in the prompt or in `AGENTS.md`:

1. Work on a dedicated branch. Never push to `main`, never merge, never force-push. The person reviews and merges.
2. Never edit the goal file, the corpus, the reference pictures or the kernel plans. A changed goal file is refused as a baseline (`goal_mismatch`) and a changed corpus file is refused (`input_changed`); pin files with `sha256` as well when you want the goal itself to hold them.
3. Score every change against the last kept scorecard (the baseline, then the last `accepted` one), commit the scorecard with the change (for example `cards/NNNN.json`) and keep rejected changes out of the branch. A rejected scorecard is still kept, so the history shows what was tried.
4. Stop when `docsvg goal history` says `"stop": true`, or when your own deadline passes (docsvg reads no clock).
5. Finish with a pull request draft whose description holds `docsvg goal table` of the last scorecard against the first, plus the history totals.
6. Before any action with an effect outside the working copy (a push, a pull request, a message, a write through a tool), record the call's `call_id` and its result first, as the [Responses API guide](responses-api.md#call-log) does with `--call-log`, so a request sent again does not act twice.

## Measure and record cost {#cost}

`cost.tokens` is the number you pass with `--tokens`; docsvg neither counts nor estimates tokens. Take it from what the model's API reports for the requests that worked on this change, rejected attempts included: with the OpenAI Responses API, the `usage` object of each response (`input_tokens` and `output_tokens`, which include reasoning tokens). Add the responses of one change up yourself and pass the total. When you do not have the number, leave `--tokens` out: the history then counts the step in `steps_without_tokens` instead of guessing.

`cost.tokens_per_improvement` is the reported tokens divided by the items an accepted change improved. `docsvg goal history` adds the tokens of every step, rejected ones included, and divides by the improvements of accepted changes, which is the figure to weigh against what an improvement is worth to you. Prices change and differ between plans and effort settings, so keep the price per token you paid next to the history rather than as a number in the goal, and do not quote a cost you did not measure.

## History and stopping {#history}

`docsvg goal history GOAL CARD...` reads scorecards in the order they were scored and writes:

- `steps`: status, improved and worse items, `done`, the reported tokens, and `chained`, true when the step was compared with the last scorecard kept before it.
- `trends`: each item's verdict per step.
- `totals`: changes, accepted, rejected, no-change and incomplete counts, improvements, tokens, steps without tokens and tokens per improvement.
- `stop`: true with its reasons when the last kept scorecard is `done` (unless `when_done` is false), or `max_changes`, `max_consecutive_rejections` or `max_tokens` is reached.

A scorecard of another goal file is refused.

## What is not verified {#unverified}

- Which parts of the corpus a hosted agent sends to its model. Start with public samples and synthetic fixtures.
- How a long-running mode stops halfway and whether it enforces a token budget: use `max_tokens` and `max_consecutive_rejections` as your own brakes, and cancel the run from the provider's side when they trigger.
- Queue time before a background run starts, and how it counts against a deadline.
- Whether a similarity score agrees with what a person sees: it compares drawings rendered by this build with the reference pictures.

## Pitfalls {#pitfalls}

> [!WARNING]
> A guard with `unchanged_output` rejects every change to that output, including intended ones. When a change is meant to alter it, a person updates the goal and scores a new baseline; the agent must not.

> [!WARNING]
> Check results and tokens are taken as reported. A scorecard proves what docsvg measured, not that the tests really ran; run them in CI too before you merge.

> [!WARNING]
> Similarity is measured on drawings rendered by the build at hand. Text drawn with system fonts can render differently on another machine; keep reference pages free of text, or score baseline and changes on the same machine.

> [!WARNING]
> Kernel costs are abstract counts from `docsvg kernel-eval`, not time on a CPU. See [Kernel quality and cost](kernel-eval.md).

## Related pages {#related}

- [Look for defects in public files](scout.md): finding what a goal should fix.
- [Kernel quality and cost](kernel-eval.md): the plans and the quality-first comparison a `kernel_eval` item reuses.
- [The docsvg tools from the OpenAI Responses API](responses-api.md): running docsvg from your own app, and the call log.
- [Reading conversion reports](reports.md): what `conversion.json` and its warnings mean.
- [CI and GitHub Actions](ci.md): running the same checks in a workflow.
