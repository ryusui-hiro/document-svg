---
description: Check statements about a document claim by claim against the cited pages, words and numbers, and drop evidence that is not there.
argument-hint: <answer.json|question> <document>
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh:*), Bash("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh"*), Read, Glob
---

Check that what is said about a document is in it, where it is said to be.

Arguments: `$ARGUMENTS`

1. Describe the document in a new directory:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh manifest <document> --output <manifest-directory>
   ```
2. With an answer file, go on to step 3. With a question, or slides to check
   against the document, read it with `/document-svg:prompt` and write the claims
   in the shape of `run-docsvg.sh annotate answer-schema`: copy the exact words
   into `quote.exact`, name the page, and take `documentId` and `revision` from
   the manifest (`documentId`, `sourceSha256`). When the document does not say,
   answer `not_in_document`.
3. Check it:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh annotate verify-answer <answer.json> --manifest <manifest-directory>/manifest.json --json
   ```

   Exit status 1 means a claim is not supported.
4. Report every claim with its status, and the reason for each that failed.
   Correct a citation only by reading the page again; never change a quote just
   to make it pass. `supported` means the words and numbers are there, not that
   the claim is true.
