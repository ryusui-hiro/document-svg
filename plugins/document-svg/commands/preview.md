---
description: Render SVG pages to deterministic PNG previews for viewing inline.
argument-hint: <svg-file-or-directory> [preview-directory] [width]
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/*), Bash("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/*), Read, Glob
---

Render SVG pages to PNG previews.

Arguments: `$ARGUMENTS`

The first argument is an SVG file or a directory of SVG pages, the optional
second is a new preview directory, and the optional third a width in pixels.
If no input was given, ask for one.

Markdown viewers, Quick Look and embedded browsers disagree about SVG support,
so a PNG companion is the reliable way to show a page inline.

1. Without a preview directory, use a new `<input-name>-preview` directory
   beside the input. The renderer refuses a non-empty directory.
2. Run:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/render-preview.sh <input> <preview-directory> [width]
   ```

   It needs Python 3 and `rsvg-convert` (librsvg). If `rsvg-convert` is
   missing, say so and name the package (`brew install librsvg`,
   `apt install librsvg2-bin`) instead of installing it.
3. Read `preview.json` for page order, show the generated `.png` files by
   absolute path, and link the original `.svg` files separately.

The renderer rejects SVG with scripts, external references or other active
content. If it refuses an input, report that rather than working around it.
