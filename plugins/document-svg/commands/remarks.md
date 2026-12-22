---
description: Place a model's remarks from a meeting recording on the pages of a deck, as annotations a person then accepts or rejects.
argument-hint: <remarks.json> <frames.json> <deck-file> [annotations.json]
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh:*), Bash("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh"*), Read, Glob
---

Place remarks from a recorded review on the deck they are about.

Arguments: `$ARGUMENTS`

Read `${CLAUDE_PLUGIN_ROOT}/skills/document-svg/references/recordings.md`
first. docsvg does not listen to the recording: the user brings the remark
candidates (`annotate import-remarks --schema` prints their shape) and stills
of the recording. Never send a recording anywhere unless the user explicitly
says to.

1. Describe the deck in a new directory, then place the remarks:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh manifest <deck-file> --output <manifest-directory>
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh annotate import-remarks <remarks.json> --frames <frames.json> --manifest <manifest-directory>/manifest.json --output <annotations.json> --report <report.json>
   ```

   Exit status 1 can mean that some remarks were kept without a place.
2. Report each annotation with its page and the words it is on, every
   `unplaced` remark with its reason, and every `page_claim_mismatch`.
3. Every annotation is `needs_review`. The user decides on each one, in their
   review app or a `docsvg session`. Never set a status, a name or a decision
   for them.

For an approval deck, `/document-svg:revise` applies what they accepted.
