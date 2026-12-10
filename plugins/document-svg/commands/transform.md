---
description: Minify, clean, recolor, make responsive, round or compress an SVG file or a whole directory of SVG pages.
argument-hint: <svg-file-or-directory> [output] [--minify] [--clean-paths] [--strip-empty-groups] [--responsive] [--monochrome '#hex'] [--precision N] [--remove-metadata]
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/*), Bash("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/*), Read, Glob
---

Transform SVG with docsvg.

Arguments: `$ARGUMENTS`

The first argument is an `.svg`/`.svgz` file or a directory of SVG pages. A
second argument that does not start with `-` is the output; everything else is
passed to `docsvg transform`. If no input was given, ask for one. If no option
was given, ask what the user wants (smaller file, responsive, single colour).

Options:

- `--minify`: remove comments and whitespace.
- `--clean-paths`: drop zero-length segments and duplicate closes.
- `--strip-empty-groups`: remove `<g>` elements that draw nothing.
- `--responsive`: remove fixed width/height; needs a viewBox or absolute size.
- `--monochrome '#000000'`: one colour for every fill and stroke.
- `--precision N`: round numbers to N decimals (0–12).
- `--remove-metadata`: strip `<metadata>`, `<desc>` and `data-*` attributes.
- An output ending in `.svgz` is written gzip-compressed; an `.svgz` input with
  an `.svg` output is decompressed.

Default outputs:

- A file becomes `<stem>.transformed.svg` beside it. A file inside a converted
  page directory (one with `conversion.json`) goes to
  `<directory>-transformed/<page name>` instead, so it never becomes an extra
  page of a later `/document-svg:reverse`.
- A directory becomes a new `<directory>-transformed` directory with the same
  page names.

Run:

```bash
${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/transform-document.sh <input> [<output>] [options]
```

Report each file's size before and after (docsvg prints both), the total
saving in bytes and percent, and the options applied.
