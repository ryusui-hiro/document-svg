# Improving fidelity or kernels against a goal

Details for the `document-svg` skill. The guide with the full goal format is
`docs/guide/en/improvement-goals.md` in the repository
(https://ryusui-hiro.github.io/document-svg/guide-improvement-goals.html).

## What docsvg does and does not do

- `docsvg goal score GOAL [--baseline CARD] [--label TEXT] [--check ID=passed|failed]... [--tokens N] [--output CARD]`
  converts the goal's corpus with the default options, compares warnings by
  kind, page count, output and similarity with reference pictures, runs the
  goal's kernel-eval comparisons and reads docsvg's safety limits, then marks
  each value improved, unchanged or worse against the baseline scorecard.
- Status `accepted`: something improved and nothing got worse. `rejected`:
  any item got worse (one format better and another worse is rejected), a
  required check failed, or a kernel candidate was rejected by kernel-eval's
  quality-first rule. `incomplete`: a required check was not reported.
  `no_change`, and `baseline` for the first scorecard. Exit status 1 for
  rejected or incomplete, 3 when something was refused.
- It runs no command and calls no model. Check results and tokens are
  recorded as you report them.
- The same goal, files, build and options give the same scorecard bytes.

## Working agreement

1. Work on a dedicated branch. Never push to `main`, merge or force-push.
2. Never edit the goal file, the corpus, the reference pictures or the
   kernel plans; docsvg refuses a changed goal (`goal_mismatch`) or corpus
   (`input_changed`). If the goal itself looks wrong, stop and ask.
3. Score the first scorecard without `--baseline`. After each change, rebuild,
   run every check in `required_checks` yourself and pass the results with
   `--check`, then score against the last kept scorecard (the first one, or
   the last `accepted`). Commit the change with its scorecard when it is
   `accepted`; otherwise revert the change but keep the scorecard file.
4. Run `docsvg goal history GOAL cards/*.json` after each step and stop when
   `stop.stop` is true, or when the user's deadline passes.
5. Finish with a pull request draft (never ready for review or merged) whose
   description holds `docsvg goal table` of the last kept scorecard and the
   history totals. Report every reason a change was rejected.
6. Before any action with an effect outside the working copy (push, pull
   request, message, a writing tool call), record its `call_id` and then its
   result, so a resent request is not acted on twice.

## Measuring cost

Pass `--tokens` only with a number the API reported for this change (for the
Responses API, the sum of `usage.input_tokens` and `usage.output_tokens` of
the responses that worked on it, rejected attempts included). Never estimate
it; leave it out when unknown. The history divides the reported tokens by the
improvements of accepted changes. Do not state a money cost you did not
measure.

## Corpus

Use only public samples or synthetic files made for the goal. Do not add
confidential documents: what you read may be sent to the model.
