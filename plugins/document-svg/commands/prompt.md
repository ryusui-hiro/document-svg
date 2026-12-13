---
description: Read a document into the conversation cheaply - its text with positions, page by page, and the drawing only where it is needed - within a token budget.
argument-hint: <file|library-id|svg-dir> [--pages 1,3-5] [--mode text|both|svg] [--max-tokens N]
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh:*), Bash("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh"*), Read
---

Bring a document's pages into this conversation so you can answer questions
about it, quote it, or reuse its layout.

Arguments: `$ARGUMENTS`

The first argument is a file docsvg converts, a library entry id, a folder of
pages, or one SVG. Pass the rest through unchanged. Unless the user asked for
the drawing, start with text:

```bash
${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh prompt <input> --mode text [--pages P] [--max-tokens N]
```

- Each page is a `<page number width height>` tag with one line per text run:
  `(x, y) text`, in reading order, in page units with the origin at the top
  left. Use the positions to say where on the page something is, and to tell
  table columns, headers and footers apart.
- When the answer depends on layout, colour, charts or shapes, run it again
  for just those pages with `--mode both`; the page is added as compact SVG.
- Standard error ends with `N of M page(s), about T tokens`. If pages were
  left out to fit `--max-tokens`, say which and offer to read them next.
- A `<warnings>` tag means the conversion was approximate: say so before
  relying on exact positions or drawing. A `Page N:` line says which page is
  partial or approximate.
- Token counts are estimates (characters / 3), not a bill.
