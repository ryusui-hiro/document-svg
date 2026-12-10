---
description: Convert a document, diagram, CAD/3D, mesh, chart, data, math or raster image file into per-page SVG files and report every conversion warning.
argument-hint: <input-file> [output-directory] [--stencils library.xml] [--embed-drawio-source] [--raster-tones N] [--svgz]
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/*), Bash("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/*), Read, Glob
---

Convert a file into per-page SVG files with docsvg.

Arguments: `$ARGUMENTS`

The first argument is the input file. A second argument that does not start
with `-` is the output directory. Everything else is passed to docsvg as
options. If no input was given, ask for one.

1. Resolve the input to one local file. If the user wants to keep the result
   to find or link later, or the file may have been converted before, use
   `/document-svg:library add` instead, which reuses an earlier conversion.
   Otherwise go on here. If you are not sure docsvg reads that
   format, check first:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/run-docsvg.sh formats <extension> --details
   ```

2. Without an output directory the wrapper uses `<input-stem>-svg` beside the
   input. It refuses a directory that already has content (exit 73); never
   clear one unless the user asked.
3. Pick options from the request:
   - draw.io or Visio library shapes (AWS, Azure, GCP, Cisco and so on) should
     be drawn: `--stencils <library.xml or directory>`, repeatable. Only
     libraries the user supplies; none are bundled.
   - The SVG should open again as an editable draw.io diagram:
     `--embed-drawio-source`.
   - A picture should be traced into vector outlines: `--raster-tones N`
     (1–16, default 8; 1 is black and white) and `--raster-fidelity high`.
     The trace is grayscale.
   - Large traced pages: `--svgz`.
4. Run:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/convert-document.sh <input> [<output>] [options]
   ```

   Exit code 69 means docsvg is not installed: show the printed options and
   suggest `/document-svg:setup`. Do not install anything on your own.
5. Read `<output>/conversion.json` and report `page_count`, `source_format`,
   the output directory, every top-level `warnings` entry and each page's
   `warning_count`.

Any warning means the result is not a guaranteed visual reproduction; say so
plainly. A warning that a draw.io shape "comes from a shape library" means that
shape is a labelled placeholder rectangle: name those shapes and offer to
convert again with `--stencils`. No warnings does not prove the pages look
right: offer `/document-svg:preview` so the user can check them.
