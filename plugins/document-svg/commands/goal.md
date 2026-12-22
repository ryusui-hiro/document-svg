---
description: Score a change to conversion fidelity or a kernel against a goal file a person wrote, and keep it only when nothing got worse.
argument-hint: <goal.json> [baseline-scorecard.json]
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh:*), Bash("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh"*), Read, Glob
---

Work towards an improvement goal, one scored change at a time.

Arguments: `$ARGUMENTS`

Read `${CLAUDE_PLUGIN_ROOT}/skills/document-svg/references/improvement-goals.md`
first and keep its working agreement: a dedicated branch, never the goal, the
corpus or the references, never a push to `main` or a merge.

1. Without a baseline, score the state before any change:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh goal score <goal.json> --label base --output <baseline.json>
   ```
2. After a change, run every check in `required_checks` yourself, then score.
   Report a check as passed only when you saw it pass, and `--tokens` only with
   a number the API reported.

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh goal score <goal.json> --baseline <baseline.json> --label <step> --check <check-id>=passed --output <scorecard.json>
   ```

   Exit status 1 means rejected or incomplete, 3 that something was refused.
3. Keep the change only when the status is `accepted`; that scorecard is the
   next baseline. Otherwise revert your change and keep the scorecard.
4. After each step see whether to stop, and show the last kept scorecard:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh goal history <goal.json> <baseline.json> <scorecard.json>
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh goal table <scorecard.json>
   ```
5. Report what improved, what was rejected and why.
