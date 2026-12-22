---
description: Write approval slides whose every number is bound to data, check each page, and produce the PPTX and PDF with a report.
argument-hint: <deck.json> <data.json|data.csv> [output-directory]
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh:*), Bash("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh"*), Read, Glob
---

Write a deck of approval slides (稟議). You write the pages; docsvg checks them
and refuses a number that is not a data field.

Arguments: `$ARGUMENTS`

The deck file lists the pages and their data fields, the data file holds the
values. Without a deck file, write one with the user from
`run-docsvg.sh compose deck --schema`. Never invent a value: ask for the data.

1. For each page id, print the request and follow its `context`:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh compose deck <deck.json> --data <data.json> --page <page-id>
   ```
2. Write the page's spec to a file and check it:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh compose deck <deck.json> --data <data.json> --page <page-id> --check <answer.json> --png <page.png>
   ```

   Exit status 1 means it was sent back: fix every error and look at the PNG.
   After three attempts on a page, stop and report what is left.
3. Save the specs that passed as `{"pages": {"<page-id>": [spec]}}` and write the
   deck into a new directory:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh compose deck <deck.json> --data <data.json> --answers <answers.json> --output <output-directory>
   ```
4. Report the files, what `deck.report.json` says stayed editable or became a
   picture, and its `known_limits`. The checks do not say a statement is true.

To change a finished deck after a review, use `/document-svg:revise`.
